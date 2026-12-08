pub mod catalog;
pub mod drafts;
pub mod recordings;
pub mod remote;

use serde::{Deserialize, Serialize};

pub use farcaster_pairing::ConfirmedPeer;
pub use farcaster_pairing::sessions::Upload;

#[derive(Clone, Deserialize, Serialize)]
pub struct LegacyDraft {
    pub peer_id: Option<String>,
    pub session: i64,
    pub text: String,
    pub upload: Option<Upload>,
}

pub mod client;

#[cfg(feature = "bindings")]
uniffi::setup_scaffolding!();

#[cfg(target_os = "android")]
pub mod android_qr;

#[cfg(all(target_os = "android", feature = "bindings"))]
mod android_dns;
