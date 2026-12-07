use std::{
    fs,
    io::{self, Write as _},
    path::{Path, PathBuf},
    time::Duration,
};

use farcaster_pairing::{DeviceId, RelayUrl};

const CONTROL_FILE: &str = "relay-control";
const PAUSED: &str = "paused";
const ACTIVITY_LIFETIME: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app) struct RelayControl {
    path: PathBuf,
    generation: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum RelayStatus {
    #[default]
    Unconfigured,
    Idle,
    InUse,
    Paused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum DeviceRoute {
    Direct,
    Relay,
}

impl DeviceRoute {
    fn value(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::Relay => "relay",
        }
    }
}

pub(super) fn peer_paused(base: &Path, device: DeviceId) -> bool {
    !matches!(
        fs::symlink_metadata(base.join(format!("relay-paused-{device}"))),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    )
}

pub(super) fn set_peer_paused(base: &Path, device: DeviceId, paused: bool) -> io::Result<()> {
    let path = base.join(format!("relay-paused-{device}"));
    if paused {
        return tempfile::NamedTempFile::new_in(base)?
            .persist(path)
            .map(|_| ())
            .map_err(|error| error.error);
    }
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn recent_file(path: &Path, age: Duration) -> bool {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .is_ok_and(|modified| modified.elapsed().is_ok_and(|elapsed| elapsed < age))
}

pub(super) fn note_peer_activity(
    base: &Path,
    device: DeviceId,
    route: DeviceRoute,
) -> io::Result<()> {
    let path = base.join(format!("peer-route-{device}"));
    if recent_file(&path, Duration::from_secs(2))
        && fs::read_to_string(&path).is_ok_and(|value| value == route.value())
    {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(base)?;
    file.write_all(route.value().as_bytes())?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub(super) fn recent_peer_route(base: &Path, device: DeviceId) -> Option<DeviceRoute> {
    let path = base.join(format!("peer-route-{device}"));
    if !recent_file(&path, ACTIVITY_LIFETIME) {
        return None;
    }
    match fs::read_to_string(path).ok()?.as_str() {
        "direct" => Some(DeviceRoute::Direct),
        "relay" => Some(DeviceRoute::Relay),
        _ => None,
    }
}

fn read(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        result => result,
    }
}

pub(super) fn set_paused(base: &Path, paused: bool) -> io::Result<()> {
    let path = base.join(CONTROL_FILE);
    if read(&path).is_ok_and(|value| (value == PAUSED) == paused) {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(base)?;
    if paused {
        file.write_all(PAUSED.as_bytes())?;
    } else {
        // A new generation invalidates transports from before a quick pause and resume.
        let generation = file
            .path()
            .file_name()
            .expect("temporary file name")
            .to_owned();
        file.write_all(generation.as_encoded_bytes())?;
    }
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

impl RelayControl {
    pub(super) fn active(base: &Path) -> Option<Self> {
        let path = base.join(CONTROL_FILE);
        let generation = read(&path).ok()?;
        (generation != PAUSED).then_some(Self { path, generation })
    }

    pub(in crate::app) fn is_current(&self) -> bool {
        read(&self.path).is_ok_and(|generation| generation == self.generation)
    }

    pub(super) async fn changed(&self) {
        while self.is_current() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn activity_path(&self) -> PathBuf {
        self.path.with_file_name("relay-activity")
    }

    fn activity_value(&self, url: &RelayUrl) -> String {
        format!("{}\n{}", self.generation, url.as_str())
    }

    fn used_within(&self, url: &RelayUrl, age: Duration) -> bool {
        let path = self.activity_path();
        recent_file(&path, age)
            && fs::read_to_string(path).is_ok_and(|value| value == self.activity_value(url))
    }

    pub(super) fn note_activity(&self, url: &RelayUrl) {
        if self.is_current() && !self.used_within(url, Duration::from_secs(2)) {
            let _ = self.write_activity(url);
        }
    }

    fn write_activity(&self, url: &RelayUrl) -> io::Result<()> {
        let path = self.activity_path();
        let mut file = tempfile::NamedTempFile::new_in(path.parent().expect("relay directory"))?;
        file.write_all(self.activity_value(url).as_bytes())?;
        file.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

pub(super) fn status(base: &Path, url: Option<&RelayUrl>) -> RelayStatus {
    let Some(url) = url else {
        return RelayStatus::Unconfigured;
    };
    match RelayControl::active(base) {
        None => RelayStatus::Paused,
        Some(control) if control.used_within(url, ACTIVITY_LIFETIME) => RelayStatus::InUse,
        Some(_) => RelayStatus::Idle,
    }
}

#[cfg(test)]
#[path = "relay_control_tests.rs"]
mod tests;
