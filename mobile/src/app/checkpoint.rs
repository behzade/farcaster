use std::path::Path;

use farcaster_pairing::{sessions::MachineSessionId, storage};
use minicbor::{Decode, Encode};

use super::ConfirmedPeer;

/// Keep pairing secrets out of the checkpoint. Only confirmed peers belong here.
#[derive(Default, Decode, Encode)]
pub(super) struct Checkpoint {
    #[n(0)]
    pub(super) project_preferences:
        std::collections::HashMap<String, super::new_chat::ProjectPreference>,
    #[n(1)]
    pub(super) theme: String,
    #[n(2)]
    pub(super) group_sessions_by_project: bool,
    #[cbor(n(3), with = "farcaster_pairing::storage::session_id::optional")]
    pub(super) remote_session_id: Option<MachineSessionId>,
    #[n(4)]
    pub(super) authenticated_peer: Option<ConfirmedPeer>,
    #[n(5)]
    pub(super) device_name: String,
    #[n(6)]
    pub(super) machines: Vec<super::machines::SavedMachine>,
    #[n(7)]
    pub(super) pending_prompts: Vec<super::remote::SavedPrompt>,
}

impl Checkpoint {
    pub(super) fn load(path: Option<&Path>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        match storage::read(path) {
            Ok(Some(saved)) => saved,
            Ok(None) => {
                let mut peers = path
                    .parent()
                    .and_then(|root| farcaster_mobile_core::paired_machines(root).ok())
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(ConfirmedPeer::validate);
                Self {
                    authenticated_peer: peers.next(),
                    machines: peers.map(super::machines::SavedMachine::new).collect(),
                    ..Default::default()
                }
            }
            Err(error) => {
                log::warn!("Could not restore the mobile checkpoint: {error}");
                Self::default()
            }
        }
    }

    pub(super) fn save(&self, path: &Path) -> std::io::Result<()> {
        storage::write(path, self)
    }
}

#[cfg(test)]
#[path = "checkpoint_tests.rs"]
mod tests;
