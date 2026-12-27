//! Private snapshots for files referenced by prompts. A draft can share a file
//! with a submitted message, so dropping a draft must never unlink the snapshot.
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};

/// A label from a picker or a paired device must stay on one Markdown link line
/// and must never select a directory on the host.
fn file_name(label: &str) -> String {
    let mut name = label
        .trim()
        .trim_end_matches(['.', ' '])
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect::<String>();
    if name.len() > 240 {
        let extension = name
            .rfind('.')
            .filter(|&i| name.len() - i <= 32)
            .unwrap_or(name.len());
        let end = name.floor_char_boundary(240 - (name.len() - extension));
        name.replace_range(end..extension, "");
        name.truncate(name.trim_end_matches(['.', ' ']).len());
    }
    if name.is_empty() || name.eq_ignore_ascii_case(".content") {
        "file".into()
    } else {
        name
    }
}

fn private_directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    if let Err(error) = builder.create(path)
        && (error.kind() != io::ErrorKind::AlreadyExists || !path.symlink_metadata()?.is_dir())
    {
        return Err(error);
    }
    Ok(())
}

pub(super) fn valid_attachment_hash(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub(super) enum CopyError {
    Read(io::Error),
    Write(io::Error),
}

impl From<CopyError> for io::Error {
    fn from(error: CopyError) -> Self {
        match error {
            CopyError::Read(error) | CopyError::Write(error) => error,
        }
    }
}

pub(super) fn copy_and_hash(
    mut source: impl Read,
    mut destination: impl Write,
) -> Result<(String, u64), CopyError> {
    let mut digest = Sha256::new();
    let mut length = 0;
    let mut buffer = [0; 32 * 1024];
    loop {
        let count = match source.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(CopyError::Read(error)),
        };
        digest.update(&buffer[..count]);
        destination
            .write_all(&buffer[..count])
            .map_err(CopyError::Write)?;
        length += count as u64;
    }
    use std::fmt::Write as _;
    let mut hash = String::with_capacity(64);
    for byte in digest.finalize() {
        write!(&mut hash, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok((hash, length))
}

/// Stream even large binary files. Publish only complete files and use hard
/// links so differently named copies retain their extensions without re-copying.
pub fn store(root: &Path, label: &str, source: impl Read) -> io::Result<PathBuf> {
    private_directory(root)?;
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    let (hash, _) = copy_and_hash(source, &mut temporary)?;
    let directory = root.join(&hash);
    private_directory(&directory)?;
    let blob = directory.join(".content");
    let file = temporary.as_file();
    let mut permissions = file.metadata()?.permissions();
    permissions.set_readonly(true);
    file.set_permissions(permissions)?;
    file.sync_all()?;
    if let Err(error) = temporary.persist_noclobber(&blob) {
        if error.error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error.error);
        }
        verify(&blob, &hash)?;
    }
    let path = directory.join(file_name(label));
    if let Err(error) = fs::hard_link(&blob, &path) {
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
        if snapshot_len(root, &path).is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "saved attachment was replaced",
            ));
        }
        #[cfg(not(unix))]
        verify(&path, &hash)?;
    }
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    Ok(path)
}

fn verify(path: &Path, hash: &str) -> io::Result<()> {
    if path.symlink_metadata()?.is_file() && copy_and_hash(File::open(path)?, io::sink())?.0 == hash
    {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "saved attachment is corrupt",
    ))
}

/// Only load a preview from the managed directory and reject replaced aliases.
/// A prompt can also contain links written by hand or restored from a peer.
pub fn snapshot_len(root: &Path, path: &Path) -> Option<u64> {
    let directory = path.parent()?;
    let hash = directory.file_name()?.to_str()?;
    let name = path.file_name()?.to_str()?;
    if directory.parent() != Some(root)
        || !valid_attachment_hash(hash)
        || name != file_name(name)
        || !root.symlink_metadata().ok()?.is_dir()
        || !directory.symlink_metadata().ok()?.is_dir()
    {
        return None;
    }
    let alias = path.symlink_metadata().ok()?;
    let blob = directory.join(".content").symlink_metadata().ok()?;
    if !alias.is_file()
        || !blob.is_file()
        || !alias.permissions().readonly()
        || alias.len() != blob.len()
    {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        if alias.dev() != blob.dev() || alias.ino() != blob.ino() {
            return None;
        }
    }
    Some(alias.len())
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
