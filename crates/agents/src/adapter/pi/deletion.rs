use crate::{Backend, SessionChangeError};
use farcaster_sessions::SessionTarget;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn delete_family(
    targets: &[SessionTarget],
) -> Result<Vec<(PathBuf, String)>, SessionChangeError> {
    let files = quarantine(targets.iter().map(|t| (t.path.as_path(), t.id.as_str())))?;
    Ok(discard(files))
}

pub(super) struct Quarantined<'a> {
    source: &'a Path,
    id: &'a str,
    path: PathBuf,
}

/// Moves and deletions must check the actual files taken from the source directory.
pub(super) fn quarantine<'a>(
    sources: impl Iterator<Item = (&'a Path, &'a str)>,
) -> Result<Vec<Quarantined<'a>>, SessionChangeError> {
    let mut files = Vec::new();
    let nonce = uuid::Uuid::new_v4();
    for (index, (source, id)) in sources.enumerate() {
        let Some(name) = source.file_name() else {
            return Err(restore(
                &files,
                format!("Invalid session path: {}", source.display()),
            ));
        };
        let path = source.with_file_name(format!(
            ".{}.pi-{nonce}-{index}.quarantine",
            name.to_string_lossy()
        ));
        if let Err(error) = fs::rename(source, &path) {
            return Err(restore(
                &files,
                format!("Quarantine session {}: {error}", source.display()),
            ));
        }
        let file = files.push_mut(Quarantined { source, id, path });
        if let Err(error) = super::session_files::check_session_id(&file.path, id) {
            return Err(restore(&files, error));
        }
    }
    if files.is_empty() {
        return Err("session family is empty".into());
    }
    Ok(files)
}

pub(super) fn restore(files: &[Quarantined<'_>], reason: String) -> SessionChangeError {
    let mut error = SessionChangeError::from(reason);
    for file in files.iter().rev() {
        // Restore without replacing a new session created at the old locator.
        if let Err(failure) = fs::hard_link(&file.path, file.source) {
            error.message.push_str(&format!(
                ". Could not restore {} from {}: {failure}",
                file.source.display(),
                file.path.display()
            ));
            error.unconfirmed.push(SessionTarget {
                harness: Backend::Pi,
                id: file.id.to_owned(),
                path: file.source.to_owned(),
            });
        } else if let Err(failure) = fs::remove_file(&file.path) {
            error.message.push_str(&format!(
                ". Could not remove {}: {failure}",
                file.path.display()
            ));
        }
    }
    error
}

pub(super) fn discard(files: Vec<Quarantined<'_>>) -> Vec<(PathBuf, String)> {
    files
        .into_iter()
        .filter_map(|file| {
            fs::remove_file(&file.path)
                .err()
                .map(|error| (file.path, error.to_string()))
        })
        .collect()
}

#[cfg(test)]
#[path = "deletion_tests.rs"]
mod tests;
