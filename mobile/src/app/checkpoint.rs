use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

use super::{ConfirmedPeer, attachment::Upload};

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct LegacyDraft {
    pub(super) peer_id: Option<String>,
    pub(super) session: i64,
    pub(super) text: String,
    pub(super) upload: Option<Upload>,
}

/// Persisted non-secret mobile UI checkpoint.
///
/// Pairing invite secrets (`key=...`) are intentionally excluded and must never
/// be serialized here. Only confirmed desktop peer metadata is saved.
#[derive(Default, Deserialize, Serialize)]
pub(super) struct Checkpoint {
    #[serde(default)]
    pub(super) draft: String,
    #[serde(
        default,
        alias = "draft_image",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) draft_attachment: Option<Upload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) legacy_draft: Option<LegacyDraft>,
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

    pub(super) fn take_legacy_draft(&mut self) -> Option<LegacyDraft> {
        self.legacy_draft.take().or_else(|| {
            let text = std::mem::take(&mut self.draft);
            let upload = self.draft_attachment.take();
            (!text.is_empty() || upload.is_some()).then(|| LegacyDraft {
                peer_id: self
                    .authenticated_peer
                    .as_ref()
                    .map(|peer| peer.peer_id.clone()),
                session: self.remote_session_id.unwrap_or_default(),
                text,
                upload,
            })
        })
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
