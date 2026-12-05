use std::fs;

use farcaster_pairing::sessions::{FileUpload, MachineSessionId};
use farcaster_sessions::ComposerSnapshot;

use super::*;
use crate::app::drafts::open;

fn session(peer: &ConfirmedPeer, local: i64) -> MachineSessionId {
    MachineSessionId::new(peer.device_id().unwrap(), local)
}

#[test]
fn failed_migration_survives_a_checkpoint_save_and_retries_the_original_chat() {
    let directory = tempfile::tempdir().unwrap();
    let peer = ConfirmedPeer {
        addresses: vec!["192.168.1.2".parse().unwrap()],
        disabled_addresses: Vec::new(),
        alias: String::new(),
        name: String::new(),
        peer_id: farcaster_pairing::DeviceKey::generate()
            .public()
            .to_string(),
    };
    let path = directory.path().join("replay.json");
    let draft_path = directory
        .path()
        .join("composer-drafts")
        .join(&peer.peer_id)
        .join("1.draft");
    fs::create_dir_all(&draft_path).unwrap();
    let upload = Upload::File(FileUpload::new("example.txt", b"attachment").unwrap());
    Checkpoint {
        draft: "legacy".into(),
        draft_attachment: Some(upload.clone()),
        remote_session_id: Some(crate::app::checkpoint::SavedSession::Legacy(1)),
        authenticated_peer: Some(peer.clone()),
        ..Default::default()
    }
    .save(&path)
    .unwrap();

    let mut legacy = Checkpoint::load(Some(&path)).take_legacy_draft();
    let drafts = open(
        Some(&path),
        Some(&peer),
        Some(session(&peer, 1)),
        &mut legacy,
    );
    assert_eq!(drafts.current().text, "legacy");
    assert!(legacy.is_some());
    drop(drafts);
    Checkpoint {
        legacy_draft: legacy,
        remote_session_id: Some(crate::app::checkpoint::SavedSession::Legacy(2)),
        authenticated_peer: Some(peer.clone()),
        ..Default::default()
    }
    .save(&path)
    .unwrap();

    // The upload made it to disk, but the draft text failed to publish.
    assert!(draft_path.with_extension("uploads").is_file());
    fs::remove_dir(&draft_path).unwrap();
    let mut checkpoint = Checkpoint::load(Some(&path));
    let mut legacy = checkpoint.take_legacy_draft();
    let mut drafts = open(
        Some(&path),
        Some(&peer),
        checkpoint
            .remote_session_id
            .and_then(|s| s.resolve(peer.device_id().unwrap())),
        &mut legacy,
    );
    assert!(legacy.is_none());
    assert!(drafts.current().text.is_empty());
    assert_eq!(
        drafts
            .switch_to("1".into(), ComposerSnapshot::default())
            .text,
        "legacy"
    );
    assert!(drafts.current_upload() == Some(upload));
}
