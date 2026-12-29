use std::{
    io::Read as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use farcaster_sessions::{SessionSummary, SessionTransfer};

use super::super::{acp, backend::RequestError};
use crate::{AgentLaunchConfig, Backend};

const CLEAN_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) fn delete_session(
    launch_config: &AgentLaunchConfig,
    id: &str,
) -> Result<(), RequestError> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    delete_session_in(launch_config, &cwd, id)
}

fn delete_session_in(
    launch_config: &AgentLaunchConfig,
    cwd: &Path,
    id: &str,
) -> Result<(), RequestError> {
    validate_session_id(id)?;
    let command = launch_config.command(cwd)?;
    if !super::integrated_cli(&command) {
        return Err(RequestError::Refused(
            "Antigravity session deletion requires the agy CLI".into(),
        ));
    }
    let deleted_via_acp =
        acp::catalog::try_delete_session(&super::PROFILE, launch_config, cwd, id)?;
    if !deleted_via_acp {
        delete_via_cli(command, id)?;
    }
    acp::catalog::invalidate_processes(Backend::Antigravity);
    Ok(())
}

pub(super) fn move_family(
    launch_config: &AgentLaunchConfig,
    family: &[SessionSummary],
    destination: &Path,
) -> Result<SessionTransfer, crate::SessionChangeError> {
    let mut transfer = SessionTransfer::unchanged(family)?;
    let destination = destination
        .canonicalize()
        .map_err(|error| format!("Antigravity move destination: {error}"))?;
    if !destination.is_dir() {
        return Err("Antigravity move destination must be a directory".into());
    }
    if destination.to_str().is_none() {
        return Err("Antigravity move destination must be UTF-8".into());
    }
    let command = launch_config.command(&destination)?;
    if !super::integrated_cli(&command) {
        return Err("Moving Antigravity sessions requires the agy CLI".into());
    }

    let to_move: Vec<&SessionSummary> = family
        .iter()
        .filter(|session| {
            session.project.canonicalize().ok().as_deref() != Some(destination.as_path())
        })
        .collect();
    for session in &to_move {
        validate_session_id(&session.id)?;
    }

    let mut forked: Vec<(&SessionSummary, String, PathBuf)> = Vec::with_capacity(to_move.len());
    for session in &to_move {
        match acp::catalog::fork_session(&super::PROFILE, launch_config, &session.id, &destination)
        {
            Ok(new_id) => {
                let new_path = relocated_external_path(&session.path, &new_id);
                forked.push((session, new_id, new_path));
            }
            Err(error) => {
                let rollback_errors = rollback_forks(launch_config, &destination, &forked);
                return Err(if rollback_errors.is_empty() {
                    format!("Antigravity move failed before changing originals: {error}")
                } else {
                    format!(
                        "Antigravity move failed: {error}. Cleanup of temporary forks also failed: {}",
                        rollback_errors.join("; ")
                    )
                }.into());
            }
        }
    }

    for (index, (session, _, _)) in forked.iter().enumerate() {
        if let Err(error) = delete_session_in(launch_config, &destination, &session.id) {
            // A lost reply can mean the source is gone. Keep its new copy.
            let affected = index + usize::from(matches!(error, RequestError::Unconfirmed(_)));
            let (attempted, untouched) = forked.split_at(affected);
            let cleanup = rollback_forks(launch_config, &destination, untouched);
            let retained = attempted
                .iter()
                .map(|(_, id, _)| id.as_str())
                .collect::<Vec<_>>();
            let mut message = format!(
                "Could not delete Antigravity source {}: {}",
                session.id,
                error.into_message()
            );
            if !retained.is_empty() {
                message.push_str(&format!(
                    ". Kept destination sessions: {}",
                    retained.join(", ")
                ));
            }
            if !cleanup.is_empty() {
                message.push_str(&format!(
                    ". Temporary fork cleanup failed: {}",
                    cleanup.join("; ")
                ));
            }
            return Err(crate::SessionChangeError {
                message,
                unconfirmed: attempted.iter().map(|(row, _, _)| row.target()).collect(),
            });
        }
    }
    for (session, new_id, new_path) in forked {
        if session.path == transfer.root {
            transfer.root = new_path.clone();
        }
        transfer.paths.insert(session.path.clone(), new_path);
        transfer.ids.insert(session.id.clone(), new_id);
    }
    acp::catalog::invalidate_processes(Backend::Antigravity);
    Ok(transfer)
}

fn rollback_forks(
    launch_config: &AgentLaunchConfig,
    cwd: &Path,
    forked: &[(&SessionSummary, String, PathBuf)],
) -> Vec<String> {
    let mut errors = Vec::new();
    for (_, new_id, _) in forked.iter().rev() {
        if let Err(error) = delete_session_in(launch_config, cwd, new_id) {
            errors.push(format!("{new_id}: {}", error.into_message()));
        }
    }
    errors
}

fn relocated_external_path(source_path: &Path, new_id: &str) -> PathBuf {
    let encoded = url::form_urlencoded::byte_serialize(new_id.as_bytes()).collect::<String>();
    source_path.with_file_name(encoded)
}

pub(super) fn validate_session_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || id.starts_with('-')
        || id.starts_with('.')
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(format!("invalid Antigravity session id: {id}"));
    }
    Ok(())
}

fn delete_via_cli(mut command: Command, id: &str) -> Result<(), RequestError> {
    command
        .args(["conversations", "clean", "--yes", id])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command
        .spawn()
        .map_err(|error| format!("start Antigravity session delete: {error}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let read_out = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut out) = stdout {
            let _ = out.read_to_end(&mut buf);
        }
        buf
    });
    let read_err = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_end(&mut buf);
        }
        buf
    });
    let deadline = Instant::now() + CLEAN_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = read_out.join();
                let _ = read_err.join();
                return Err(RequestError::Unconfirmed(format!(
                    "Timed out deleting Antigravity session {id}"
                )));
            }
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = read_out.join();
                let _ = read_err.join();
                return Err(RequestError::Unconfirmed(format!(
                    "wait for Antigravity session delete: {error}"
                )));
            }
        }
    };
    let stdout = read_out.join().unwrap_or_default();
    let stderr = read_err.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    let err_text = String::from_utf8_lossy(&stderr);
    let out_text = String::from_utf8_lossy(&stdout);
    let combined = format!("{err_text}\n{out_text}");
    if combined.to_ascii_lowercase().contains("not found") {
        return Ok(());
    }
    let detail = err_text.trim();
    Err(RequestError::Unconfirmed(if detail.is_empty() {
        format!("Antigravity session delete exited with {status}")
    } else {
        format!("Antigravity session delete failed: {detail}")
    }))
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
