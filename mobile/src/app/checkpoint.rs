use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use super::ConfirmedPeer;

/// Persisted non-secret mobile UI checkpoint.
///
/// Pairing invite secrets (`key=...`) are intentionally excluded and must never
/// be serialized here. Only confirmed desktop peer metadata is saved.
#[derive(Default, Deserialize, Serialize)]
pub(super) struct Checkpoint {
    pub(super) draft: String,
    #[serde(
        default,
        alias = "draft_image",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) draft_attachment: Option<super::attachment::Upload>,
    #[serde(default)]
    pub(super) theme: String,
    #[serde(default)]
    pub(super) remote_session_id: Option<i64>,
    #[serde(default)]
    pub(super) authenticated_peer: Option<ConfirmedPeer>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(super) pending_prompts: Vec<super::remote::SavedPrompt>,
}

impl Checkpoint {
    pub(super) fn load(path: Option<&Path>) -> Self {
        path.and_then(|path| fs::read(path).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    pub(super) fn save(&self, path: &Path) {
        let temporary = path.with_extension("tmp");
        let result = serde_json::to_vec(self)
            .map_err(std::io::Error::other)
            .and_then(|data| fs::write(&temporary, data))
            .and_then(|()| fs::rename(temporary, path));
        if let Err(error) = result {
            log::warn!("Could not save mobile checkpoint: {error}");
        }
    }
}
