pub mod catalog;
pub mod drafts;
mod previous;
pub use previous::paired_machines;
pub mod recordings;
pub mod remote;

pub use farcaster_pairing::ConfirmedPeer;
pub use farcaster_pairing::sessions::Upload;

pub mod client;

#[cfg(feature = "bindings")]
uniffi::setup_scaffolding!();

#[cfg(target_os = "android")]
pub mod android_qr;

#[cfg(all(target_os = "android", feature = "bindings"))]
mod android_dns;
