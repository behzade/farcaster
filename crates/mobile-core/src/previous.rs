//! Read only the pairing records and user settings that predate binary storage.
//! Never deserialize old drafts, project tabs, recordings or pending requests.
use std::{fs, io, path::Path};

use serde::Deserialize;

use crate::{ConfirmedPeer, client::Appearance};

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::File::open(path) {
        Ok(file) => Ok(Some(serde_json::from_reader(io::BufReader::new(file))?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn paired_machines(directory: &Path) -> io::Result<Vec<ConfirmedPeer>> {
    #[derive(Deserialize)]
    struct Machine {
        peer: ConfirmedPeer,
    }

    #[derive(Deserialize, Default)]
    struct Pairings {
        authenticated_peer: Option<ConfirmedPeer>,
        #[serde(default)]
        machines: Vec<Machine>,
    }

    let saved: Pairings = read(&directory.join("replay.json"))?.unwrap_or_default();
    Ok(saved
        .authenticated_peer
        .into_iter()
        .chain(saved.machines.into_iter().map(|machine| machine.peer))
        .collect())
}

pub(crate) fn machines(directory: &Path) -> io::Result<Vec<ConfirmedPeer>> {
    match read(&directory.join("compose-machines.json"))? {
        Some(peers) => Ok(peers),
        None => paired_machines(directory),
    }
}

pub(crate) fn appearance(directory: &Path, peers: &[ConfirmedPeer]) -> io::Result<Appearance> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Preferences {
        theme: String,
        group_by_project: bool,
        device_name: String,
        relay_url: Option<String>,
        machine: Option<String>,
    }

    let saved: Preferences = read(&directory.join("compose-settings.json"))?.unwrap_or_default();
    Ok(Appearance {
        theme: saved.theme,
        group_by_project: saved.group_by_project,
        device_name: saved.device_name,
        relay_url: saved.relay_url,
        machine: saved
            .machine
            .filter(|id| peers.iter().any(|peer| peer.peer_id.to_string() == *id))
            .or_else(|| peers.first().map(|peer| peer.peer_id.to_string())),
        ..Default::default()
    })
}
