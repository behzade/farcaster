use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use farcaster_pairing::{DeviceId, Error, sessions::parse_relay_url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt as _;

use super::{directory, paired, read_saved_peers, relay::read_relay_url, saved_relay_url};

#[derive(Deserialize, Serialize)]
struct Management {
    url: String,
    alias: String,
}

#[derive(Deserialize, Serialize)]
pub(in crate::app) struct PendingRevocation {
    pub url: String,
    pub device: DeviceId,
}

impl PendingRevocation {
    fn path(&self, base: &Path) -> PathBuf {
        use std::fmt::Write as _;
        let url_hash =
            Sha256::digest(self.url.as_bytes())
                .iter()
                .fold(String::new(), |mut hash, byte| {
                    write!(hash, "{byte:02x}").expect("writing to a String is infallible");
                    hash
                });
        base.join(format!("relay-revoke-{url_hash}-{}", self.device))
    }
}

fn write_json(base: &Path, path: &Path, value: &impl Serialize) -> Result<(), Error> {
    let mut file = tempfile::NamedTempFile::new_in(base)?;
    serde_json::to_writer(&mut file, value).map_err(io::Error::other)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.len() <= 253
        && alias.as_bytes()[0].is_ascii_alphanumeric()
        && alias
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_'))
}

fn management(base: &Path) -> Option<Management> {
    let mut config: Management =
        serde_json::from_slice(&fs::read(base.join("relay-management")).ok()?).ok()?;
    config.url = parse_relay_url(&config.url).ok()??.to_string();
    valid_alias(&config.alias).then_some(config)
}

pub(in crate::app) fn saved_alias() -> Option<String> {
    let url = saved_relay_url().ok()??;
    let config = management(&directory().ok()?)?;
    (config.url == url.as_str()).then_some(config.alias)
}

pub(in crate::app) fn save_alias(alias: &str) -> Result<(), Error> {
    let alias = alias.trim();
    let base = directory()?;
    let path = base.join("relay-management");
    let config = if alias.is_empty() {
        None
    } else {
        if !valid_alias(alias) {
            return Err(io::Error::other("Enter an OpenSSH host alias.").into());
        }
        let url = read_relay_url(&base.join("relay-url"))?.ok_or(Error::InvalidRelayUrl)?;
        Some(Management {
            url: url.to_string(),
            alias: alias.into(),
        })
    };
    if let Some(previous) = management(&base)
        && config
            .as_ref()
            .is_none_or(|current| current.url != previous.url)
    {
        preserve_relay_for_peers(&base, &previous.url)?;
    }
    match config {
        Some(config) => write_json(&base, &path, &config),
        None => match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => Ok(result?),
        },
    }
}

fn write_revocation(base: &Path, url: String, device: DeviceId) -> Result<(), Error> {
    let pending = PendingRevocation { url, device };
    write_json(base, &pending.path(base), &pending)
}

pub(super) fn preserve_relay_for_peers(base: &Path, url: &str) -> Result<(), Error> {
    // Keep the old URL for these peers. Records stay hidden from retry while paired.
    for peer in read_saved_peers(base)? {
        write_revocation(base, url.to_owned(), peer.id())?;
    }
    Ok(())
}

pub(super) fn record_revocation(device: DeviceId) -> Result<(), Error> {
    // A settings read failure must never prevent local revocation.
    let base = directory()?;
    let mut urls = management(&base)
        .map(|config| config.url)
        .into_iter()
        .collect::<Vec<_>>();
    for path in [
        base.join("relay-url"),
        base.join(format!("relay-offer-{device}")),
    ] {
        if let Ok(Some(url)) = read_relay_url(&path) {
            urls.push(url.to_string());
        }
    }
    urls.sort_unstable();
    urls.dedup();
    let mut result = Ok(());
    for url in urls {
        let write = write_revocation(&base, url, device);
        result = result.and(write);
    }
    result
}

pub(in crate::app) fn pending_revocations() -> Vec<PendingRevocation> {
    let Ok(base) = directory() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&base) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            if !entry.file_name().to_str()?.starts_with("relay-revoke-")
                || !entry.file_type().ok()?.is_file()
            {
                return None;
            }
            let pending: PendingRevocation =
                serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
            (pending.path(&base) == entry.path()
                && parse_relay_url(&pending.url).is_ok_and(|url| url.is_some())
                && !paired(&base, pending.device))
            .then_some(pending)
        })
        .collect()
}

pub(in crate::app) fn can_retry_revocations(pending: &[PendingRevocation]) -> bool {
    directory()
        .ok()
        .and_then(|base| management(&base))
        .is_some_and(|config| pending.iter().any(|entry| entry.url == config.url))
}

pub(in crate::app) async fn retry_revocations() -> Result<(), Error> {
    let base = directory()?;
    let config = management(&base)
        .ok_or_else(|| io::Error::other("Set the relay’s restricted SSH host alias first."))?;
    for pending in pending_revocations()
        .into_iter()
        .filter(|entry| entry.url == config.url)
    {
        revoke(&config.alias, &pending).await?;
        match fs::remove_file(pending.path(&base)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    Ok(())
}

async fn revoke(alias: &str, pending: &PendingRevocation) -> Result<(), Error> {
    let expected = format!("FARCASTER-REVOKED-v1 {} {}\n", pending.url, pending.device);
    let attempt = async {
        let mut command = tokio::process::Command::new("/usr/bin/ssh");
        if let Some(home) = std::env::var_os("HOME") {
            let config = PathBuf::from(home)
                .join(".ssh/farcaster-relays")
                .join(format!("{alias}.conf"));
            if config.is_file() {
                command.arg("-F").arg(config);
            }
        }
        let mut ssh = command
            .args([
                "-T",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oClearAllForwardings=yes",
                "-oForwardAgent=no",
                "-oForwardX11=no",
                "-oControlPath=none",
                "-oPermitLocalCommand=no",
                "-oConnectTimeout=8",
                "-oServerAliveInterval=5",
                "-oServerAliveCountMax=2",
                "--",
                alias,
                "FARCASTER-REVOKE-v1",
            ])
            .arg(pending.device.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut response = Vec::new();
        ssh.stdout
            .take()
            .expect("SSH stdout is piped")
            .take(expected.len() as u64 + 1)
            .read_to_end(&mut response)
            .await?;
        if response == expected.as_bytes() && ssh.wait().await?.success() {
            Ok(())
        } else {
            Err(io::Error::other(
                "The VPS did not confirm relay access removal.",
            ))
        }
    };
    tokio::time::timeout(Duration::from_secs(120), attempt)
        .await
        .map_err(|_| io::Error::other("The request to remove relay access timed out."))??;
    Ok(())
}

#[cfg(test)]
#[path = "relay_management_tests.rs"]
mod tests;
