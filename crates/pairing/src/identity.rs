use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};

use tempfile::NamedTempFile;
use zeroize::Zeroizing;

use crate::DeviceKey;

/// Load a stable identity or atomically create it. Place the file in an existing
/// app-private directory with backup and sync disabled.
pub fn load_or_create_identity(path: &Path) -> io::Result<DeviceKey> {
    match load(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        result => return result,
    }
    let directory = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Identity needs a private directory",
            )
        })?;
    let mut bytes = Zeroizing::new([0; 32]);
    getrandom::fill(bytes.as_mut())
        .map_err(|_| io::Error::other("Could not generate device key"))?;
    let mut temporary = NamedTempFile::new_in(directory)?;
    temporary.write_all(bytes.as_ref())?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(path) {
        Ok(_) => Ok(DeviceKey::from_bytes(&bytes)),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => load(path),
        Err(error) => Err(error.error),
    }
}

fn load(path: &Path) -> io::Result<DeviceKey> {
    if !fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Identity must be a regular file",
        ));
    }
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Identity permissions expose the key",
            ));
        }
    }
    if !metadata.is_file() || metadata.len() != 32 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid device identity file",
        ));
    }
    let mut bytes = Zeroizing::new([0; 32]);
    (&file).read_exact(bytes.as_mut())?;
    Ok(DeviceKey::from_bytes(&bytes))
}
