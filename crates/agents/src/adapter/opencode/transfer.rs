use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};

use farcaster_sessions::{SessionSummary, SessionTransfer};

use super::super::backend::RequestError;
use super::{
    catalog::change_with_profile_server,
    client::OpenCodeClient,
    contract::{OpenCodeHttpTransport, OpenCodeLocation},
};

pub fn move_family(
    config: &crate::AgentLaunchConfig,
    family: &[SessionSummary],
    destination: &Path,
) -> Result<SessionTransfer, crate::SessionChangeError> {
    let destination = destination
        .canonicalize()
        .map_err(|error| format!("OpenCode move destination: {error}"))?;
    if !destination.is_dir() {
        return Err("OpenCode move destination must be a directory".into());
    }
    let directory = destination
        .to_str()
        .ok_or("OpenCode move destination must be UTF-8")?;
    change_with_profile_server(config, |server| {
        move_with_client(
            &mut server.client(),
            family,
            directory,
            Duration::from_secs(10),
        )
    })
}

fn move_with_client<T: OpenCodeHttpTransport>(
    client: &mut OpenCodeClient<T>,
    family: &[SessionSummary],
    destination: &str,
    timeout: Duration,
) -> Result<SessionTransfer, crate::SessionChangeError> {
    let transfer = SessionTransfer::unchanged(family)?;
    let destination = OpenCodeLocation {
        directory: destination.into(),
        workspace_id: None,
    };
    let mut originals = family
        .iter()
        .map(|session| {
            let stored = client.get_session(&session.id)?;
            if stored.id != session.id {
                return Err("OpenCode returned a different session identity".into());
            }
            if !client.session_inbox(&session.id)?.is_empty() {
                return Err(format!(
                    "Send or remove queued OpenCode work before moving {}",
                    session.id
                ));
            }
            Ok((session, stored.location))
        })
        .collect::<Result<Vec<_>, String>>()?;
    originals.retain(|(_, location)| *location != destination);
    for (index, (original, _)) in originals.iter().enumerate() {
        if let Err(error) = move_and_wait(client, &original.id, &destination, timeout) {
            let mut failures = Vec::new();
            let mut unconfirmed = Vec::new();
            let attempted = index + usize::from(matches!(error, RequestError::Unconfirmed(_)));
            let error = error.into_message();
            for (session, location) in originals[..attempted].iter().rev() {
                if let Err(rollback) = move_and_wait(client, &session.id, location, timeout) {
                    failures.push(format!("{}: {}", session.id, rollback.into_message()));
                    unconfirmed.push(session.target());
                }
            }
            let message = if failures.is_empty() {
                format!("OpenCode move failed; original folders restored: {error}")
            } else {
                format!(
                    "OpenCode move failed: {error}. Could not confirm restored folders for {}. Refresh sessions before retrying.",
                    failures.join("; ")
                )
            };
            return Err(crate::SessionChangeError {
                message,
                unconfirmed,
            });
        }
    }
    Ok(transfer)
}

fn move_and_wait<T: OpenCodeHttpTransport>(
    client: &mut OpenCodeClient<T>,
    id: &str,
    destination: &OpenCodeLocation,
    timeout: Duration,
) -> Result<(), RequestError> {
    client.move_session(id, destination)?;
    wait_for_move(client, id, destination, timeout).map_err(RequestError::Unconfirmed)
}

fn wait_for_move<T: OpenCodeHttpTransport>(
    client: &mut OpenCodeClient<T>,
    id: &str,
    destination: &OpenCodeLocation,
    timeout: Duration,
) -> Result<(), String> {
    let deadline = Instant::now() + timeout;
    loop {
        let pending_move = client
            .session_inbox(id)?
            .iter()
            .any(|item| item.get("type").and_then(serde_json::Value::as_str) == Some("move"));
        let session = client.get_session(id)?;
        if session.id != id {
            return Err("OpenCode returned a different session identity".into());
        }
        if !pending_move && session.location == *destination {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "Timed out waiting for OpenCode session {id} to move"
            ));
        }
        thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
