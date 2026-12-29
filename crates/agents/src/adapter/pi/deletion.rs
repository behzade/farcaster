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

#[cfg(unix)]
impl Quarantined<'_> {
    fn still_linked_at_source(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        let Ok(file) = fs::File::open(&self.path) else {
            return false;
        };
        let Ok(saved) = file.metadata() else {
            return false;
        };
        let mut reader = std::io::BufReader::new(&file);
        saved.is_file()
            && super::session_files::read_session_header(&mut reader)
                .is_some_and(|header| header.get("id").and_then(|id| id.as_str()) == Some(self.id))
            && [self.source, self.path.as_path()].into_iter().all(|path| {
                path.symlink_metadata()
                    .is_ok_and(|entry| entry.dev() == saved.dev() && entry.ino() == saved.ino())
            })
    }
}

// Use the same no-replace operation in both directions. If the filesystem
// cannot do it, leave the original in place before taking the next file.
fn rename_exclusive(source: &Path, destination: &Path) -> std::io::Result<()> {
    let mut path = tempfile::TempPath::try_from_path(source)?;
    // A failed rename must never remove the user's file on drop.
    path.disable_cleanup(true);
    path.persist_noclobber(destination)
        .map_err(|error| error.error)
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
        if let Err(error) = rename_exclusive(source, &path) {
            return Err(restore(
                &files,
                format!("Quarantine session {}: {error}", source.display()),
            ));
        }
        let file = files.push_mut(Quarantined { source, id, path });
        // On systems without exclusive rename, tempfile may link successfully
        // but fail to unlink the old name. Never confirm a deletion in that case.
        if !source
            .symlink_metadata()
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            return Err(restore(
                &files,
                format!("Could not confirm removal of {}", source.display()),
            ));
        }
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
        if let Err(failure) = rename_exclusive(&file.path, file.source) {
            #[cfg(unix)]
            if file.still_linked_at_source() {
                if let Err(cleanup) = fs::remove_file(&file.path) {
                    error.message.push_str(&format!(
                        ". Could not remove extra link {}: {cleanup}",
                        file.path.display()
                    ));
                }
                continue;
            }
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
