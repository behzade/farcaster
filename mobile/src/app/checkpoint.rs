use std::{fs, path::Path};

use serde::{Deserialize, Serialize};

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Checkpoint {
    pub(super) cursor: usize,
    pub(super) draft: String,
    #[serde(default)]
    pub(super) theme: String,
    #[serde(default)]
    pub(super) session_id: String,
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
