use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufRead as _, BufReader, Write as _},
    path::{Path, PathBuf},
};

use super::deletion;
use crate::SessionChangeError;
use serde_json::Value;

use farcaster_sessions::{SessionTransfer, TransferMember};

pub fn move_to_project(
    members: &[TransferMember],
    root_id: &str,
    project: &Path,
    source: &Path,
) -> Result<SessionTransfer, SessionChangeError> {
    let root = super::session_files::configured_session_root()?;
    let destination = destination_directory(&root, project, source);
    move_family(members, root_id, project, &destination)
}

pub fn destination_directory(
    session_root: &Path,
    project: &Path,
    source_session: &Path,
) -> PathBuf {
    if std::env::var_os("PI_CODING_AGENT_SESSION_DIR").is_some() {
        return source_session
            .parent()
            .unwrap_or(session_root)
            .to_path_buf();
    }
    let resolved = project
        .canonicalize()
        .unwrap_or_else(|_| project.to_path_buf());
    let encoded = resolved
        .to_string_lossy()
        .trim_start_matches(['/', '\\'])
        .replace(['/', '\\', ':'], "-");
    session_root.join(format!("--{encoded}--"))
}

pub fn move_family(
    members: &[TransferMember],
    root_id: &str,
    target_project: &Path,
    destination: &Path,
) -> Result<SessionTransfer, SessionChangeError> {
    let target_project = target_project.canonicalize().map_err(|error| {
        format!(
            "resolve target project {}: {error}",
            target_project.display()
        )
    })?;
    let by_id = validate_family(members, root_id)?;
    let root = by_id[root_id];
    fs::create_dir_all(destination).map_err(|error| {
        format!(
            "create target session directory {}: {error}",
            destination.display()
        )
    })?;

    let mut destinations = HashMap::new();
    let mut file_names = HashSet::new();
    for member in members {
        let file_name = member
            .path
            .file_name()
            .ok_or_else(|| format!("session path has no file name: {}", member.path.display()))?;
        let target = destination.join(file_name);
        if !file_names.insert(file_name) || (target.exists() && target != member.path) {
            return Err(format!("target session already exists: {}", target.display()).into());
        }
        destinations.insert(member.path.clone(), target);
    }
    let mut staged = Vec::with_capacity(members.len());
    for member in members {
        let parent = member
            .parent_id
            .as_deref()
            .map(|id| destinations[&by_id[id].path].to_string_lossy());
        staged.push(stage_session(
            &member.path,
            destination,
            &member.id,
            &target_project,
            parent.as_deref(),
        )?);
    }

    let quarantines = deletion::quarantine(
        members
            .iter()
            .map(|member| (member.path.as_path(), member.id.as_str())),
    )?;
    for (index, stage) in staged.into_iter().enumerate() {
        let target = &destinations[&members[index].path];
        if let Err(error) = stage.persist_noclobber(target) {
            let mut reason = format!("commit moved session {}: {error}", target.display());
            for member in &members[..index] {
                let path = &destinations[&member.path];
                if let Err(error) = super::session_files::check_session_id(path, &member.id)
                    .and_then(|_| fs::remove_file(path).map_err(|error| error.to_string()))
                {
                    reason.push_str(&format!(". Could not remove {}: {error}", path.display()));
                }
            }
            return Err(deletion::restore(&quarantines, reason));
        }
    }

    for (path, error) in deletion::discard(quarantines) {
        zlog::warn!(
            "Could not remove quarantined session {}: {error}",
            path.display()
        );
    }
    Ok(SessionTransfer {
        root: destinations
            .get(&root.path)
            .expect("root has a destination")
            .clone(),
        paths: destinations,
        ids: HashMap::new(),
    })
}

fn validate_family<'a>(
    members: &'a [TransferMember],
    root_id: &str,
) -> Result<HashMap<&'a str, &'a TransferMember>, String> {
    let mut by_id = HashMap::new();
    let mut paths = HashSet::new();
    for member in members {
        if by_id.insert(member.id.as_str(), member).is_some() {
            return Err(format!("duplicate session id in move: {}", member.id));
        }
        if !paths.insert(member.path.as_path()) {
            return Err(format!(
                "duplicate session path in move: {}",
                member.path.display()
            ));
        }
    }
    let root = by_id
        .get(root_id)
        .ok_or_else(|| format!("session family does not contain root {root_id}"))?;
    if root.parent_id.is_some() {
        return Err("only a root session family can be moved".to_owned());
    }
    for member in members {
        if let Some(parent) = member.parent_id.as_deref()
            && !by_id.contains_key(parent)
        {
            return Err(format!(
                "descendant session {} has a parent outside the moved family",
                member.path.display()
            ));
        }
    }
    Ok(by_id)
}

fn stage_session(
    source: &Path,
    destination: &Path,
    expected_id: &str,
    target_project: &Path,
    parent: Option<&str>,
) -> Result<tempfile::TempPath, String> {
    let source_file = File::open(source)
        .map_err(|error| format!("open session {}: {error}", source.display()))?;
    let mut reader = BufReader::new(source_file);
    let mut header_line = Vec::new();
    if reader
        .read_until(b'\n', &mut header_line)
        .map_err(|error| format!("read session header {}: {error}", source.display()))?
        == 0
    {
        return Err(format!("session is empty: {}", source.display()));
    }
    let mut header: Value = serde_json::from_slice(&header_line)
        .map_err(|error| format!("decode session header {}: {error}", source.display()))?;
    let object = header
        .as_object_mut()
        .filter(|header| header.get("type").and_then(Value::as_str) == Some("session"))
        .ok_or_else(|| format!("invalid session header: {}", source.display()))?;
    if object.get("id").and_then(Value::as_str) != Some(expected_id) {
        return Err(format!(
            "session id changed before move: {}",
            source.display()
        ));
    }
    object.insert(
        "cwd".to_owned(),
        Value::String(target_project.to_string_lossy().into_owned()),
    );
    match parent {
        Some(parent) => {
            object.insert("parentSession".to_owned(), Value::String(parent.to_owned()));
            object.insert(
                "farcasterParentSession".to_owned(),
                Value::String(parent.to_owned()),
            );
        }
        None => {
            object.remove("farcasterParentSession");
            if object.get("parentSession").is_some_and(Value::is_null) {
                object.remove("parentSession");
            }
        }
    }

    let mut output = tempfile::NamedTempFile::new_in(destination)
        .map_err(|error| format!("stage session {}: {error}", source.display()))?;
    serde_json::to_writer(&mut output, &header)
        .map_err(|error| format!("encode session header {}: {error}", source.display()))?;
    output
        .write_all(b"\n")
        .and_then(|()| std::io::copy(&mut reader, &mut output).map(|_| ()))
        .and_then(|()| output.as_file().sync_all())
        .map_err(|error| format!("stage session {}: {error}", source.display()))?;
    Ok(output.into_temp_path())
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
