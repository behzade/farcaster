use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use farcaster_pairing::{DeviceId, Error, RelayUrl, sessions::parse_relay_url};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt as _;

use super::{directory, machines::read_machine, paired, relay::read_relay_url, saved_relay_url};

#[derive(Deserialize, Serialize)]
struct Management {
    url: String,
    alias: String,
}

#[derive(Clone, Deserialize, Serialize)]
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
    match config {
        Some(config) => write_json(&base, &path, &config),
        None => match fs::remove_file(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => Ok(result?),
        },
    }
}

// Older releases saved relay URLs while a device was still paired. Drop those
// local records before unlinking can make them eligible for an SSH retry.
pub(super) fn clear_legacy_removals(base: &Path, device: DeviceId) -> io::Result<()> {
    let suffix = format!("-{device}");
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("relay-revoke-") && name.ends_with(&suffix))
            && entry.file_type()?.is_file()
        {
            match fs::remove_file(entry.path()) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                result => result?,
            }
        }
    }
    Ok(())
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
                && can_revoke(&base, pending.device))
            .then_some(pending)
        })
        .collect()
}

fn can_revoke(base: &Path, device: DeviceId) -> bool {
    !paired(base, device)
        && matches!(
            read_machine(base, device),
            Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound
        )
}

pub(in crate::app) fn dismiss_revocation(pending: &PendingRevocation) -> Result<(), Error> {
    let base = directory()?;
    if !can_revoke(&base, pending.device) {
        return Err(io::Error::other("This device is paired or linked again.").into());
    }
    remove_revocation(&base, pending)
}

fn remove_revocation(base: &Path, pending: &PendingRevocation) -> Result<(), Error> {
    match fs::remove_file(pending.path(base)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => Ok(result?),
    }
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
        if pending.path(&base).is_file() && can_revoke(&base, pending.device) {
            revoke(&config.alias, &pending).await?;
            remove_revocation(&base, &pending)?;
        }
    }
    Ok(())
}

fn start_ssh(alias: &str, words: &[&str]) -> io::Result<tokio::process::Child> {
    let spawn = |executable| {
        tokio::process::Command::new(executable)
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
            ])
            .args(words)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
    };
    match spawn("ssh") {
        Err(error) if error.kind() == io::ErrorKind::NotFound => spawn("/usr/bin/ssh"),
        result => result,
    }
}

#[derive(Deserialize)]
pub(in crate::app) struct Deployment {
    pub installed: String,
    pub available: Option<String>,
    pub upgrade: bool,
    pub automatic: bool,
    hostname: String,
}

pub(super) async fn pending_update_notice() -> Option<String> {
    let alias = saved_alias()?;
    let url = saved_relay_url().ok()??;
    let status = farcaster_pairing::run(deployment(alias.clone(), url.clone(), "status"))
        .await
        .ok()?;
    let tag = status.available?;
    if status.automatic
        || !status.upgrade
        || saved_alias()? != alias
        || saved_relay_url().ok()?? != url
    {
        return None;
    }
    new_update_notice(&directory().ok()?, &url, &tag).then_some(tag)
}

fn new_update_notice(base: &Path, url: &RelayUrl, tag: &str) -> bool {
    let path = base.join("relay-update-notice");
    let notice = (url.as_str(), tag);
    if fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<(String, String)>(&bytes).ok())
        .is_some_and(|(url, tag)| (url.as_str(), tag.as_str()) == notice)
    {
        return false;
    }
    write_json(base, &path, &notice).is_ok()
}

pub(in crate::app) async fn deployment(
    alias: String,
    url: RelayUrl,
    action: &'static str,
) -> Result<Deployment, Error> {
    let host = url.host_str().ok_or(Error::InvalidRelayUrl)?;
    if !valid_alias(&alias)
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
        || !matches!(
            action,
            "check" | "upgrade" | "auto-on" | "auto-off" | "status"
        )
    {
        return Err(Error::Protocol);
    }
    let mut child = start_ssh(&alias, &["FARCASTER-RELAY-v1", action, host])?;
    let mut stdout = child.stdout.take().expect("piped stdout").take(4097);
    let mut bytes = Vec::new();
    let mut errors = Vec::new();
    let stderr = child.stderr.take().expect("piped stderr");
    let operation = async {
        let (n, (), status) = tokio::try_join!(
            stdout.read_to_end(&mut bytes),
            capture_stderr(stderr, &mut errors),
            child.wait()
        )?;
        if !status.success() || n > 4096 {
            return Err(io::Error::other(
                "Relay management failed. Check the operator SSH alias and the server update log.",
            ));
        }
        let state: Deployment = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
        if state.hostname != host {
            return Err(io::Error::other("The SSH host manages a different relay."));
        }
        Ok(state)
    };
    Ok(tokio::time::timeout(Duration::from_secs(900), operation)
        .await
        .map_err(|_| {
            io::Error::other("Relay management timed out. Check the installed version.")
        })??)
}

async fn revoke(alias: &str, pending: &PendingRevocation) -> Result<(), Error> {
    let expected = format!("FARCASTER-REVOKED-v1 {} {}\n", pending.url, pending.device);
    let mut stderr = Vec::new();
    let attempt = async {
        let mut ssh = start_ssh(alias, &["FARCASTER-REVOKE-v1", &pending.device.to_string()])?;
        let mut response = Vec::new();
        let mut stdout = ssh
            .stdout
            .take()
            .expect("SSH stdout is piped")
            .take(expected.len() as u64 + 1);
        let ssh_stderr = ssh.stderr.take().expect("SSH stderr is piped");
        let ((), (), status) = tokio::try_join!(
            async {
                if stdout.read_to_end(&mut response).await? > expected.len() {
                    return Err(io::Error::other(
                        "The VPS sent an invalid relay removal confirmation.",
                    ));
                }
                Ok(())
            },
            capture_stderr(ssh_stderr, &mut stderr),
            ssh.wait(),
        )?;
        if response == expected.as_bytes() && status.success() {
            Ok(())
        } else {
            Err(io::Error::other(
                "The VPS did not confirm relay access removal.",
            ))
        }
    };
    let result = tokio::time::timeout(Duration::from_secs(120), attempt)
        .await
        .unwrap_or_else(|_| {
            Err(io::Error::other(
                "The request to remove relay access timed out.",
            ))
        });
    if let Err(error) = &result {
        let stderr = String::from_utf8_lossy(&stderr);
        zlog::warn!("Relay removal via SSH host {alias}: {error}. SSH stderr: {stderr:?}");
    }
    Ok(result?)
}

async fn capture_stderr(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    captured: &mut Vec<u8>,
) -> io::Result<()> {
    const LIMIT: usize = 4096;
    let mut buffer = [0; LIMIT];
    loop {
        let read = reader.read(&mut buffer).await?;
        if read == 0 {
            return Ok(());
        }
        // Drain the pipe even after reaching the log limit so SSH can finish.
        captured.extend_from_slice(&buffer[..read.min(LIMIT - captured.len())]);
    }
}

#[cfg(test)]
#[path = "relay_management_tests.rs"]
pub(in crate::app) mod tests;
