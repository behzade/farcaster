use super::*;
use crate::app::checkpoint::Checkpoint;
use farcaster_pairing::sessions::FileUpload;
use farcaster_sessions::ComposerSnapshot;

fn session(peer: &ConfirmedPeer, local: i64) -> farcaster_pairing::sessions::MachineSessionId {
    farcaster_pairing::sessions::MachineSessionId::new(peer.device_id().unwrap(), local)
}

#[test]
fn restores_multiple_drafts_and_writes_attachment_bytes_only_on_change() {
    let directory = tempfile::tempdir().unwrap();
    let peer = ConfirmedPeer {
        previous_addresses: Vec::new(),
        alias: String::new(),
        name: String::new(),
        host: "192.168.1.2:7433".into(),
        peer_id: farcaster_pairing::DeviceKey::generate()
            .public()
            .to_string(),
    };
    let checkpoint = directory.path().join("replay.json");
    let upload = Upload::File(FileUpload::new("example.txt", b"attachment").unwrap());
    let mut legacy = Some(LegacyDraft {
        peer_id: Some(peer.peer_id.clone()),
        session: 1,
        text: "legacy".into(),
        upload: Some(upload.clone()),
    });
    let mut drafts = open(
        Some(&checkpoint),
        Some(&peer),
        Some(session(&peer, 1)),
        &mut legacy,
    );
    assert!(legacy.is_none());
    assert_eq!(drafts.current().text, "legacy");

    let path = directory.path().join("composer-drafts").join(&peer.peer_id);
    let uploads = path.join("1.uploads");
    let bytes = fs::read(&uploads).unwrap();
    #[cfg(unix)]
    let inode = {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(&uploads).unwrap().ino()
    };

    let first = ComposerSnapshot::new("first".into(), 2, 2..2);
    let second = ComposerSnapshot::new("second".into(), 5, 1..5);
    drafts.switch_to("2".into(), first.clone());
    drafts.capture_current(second.clone());
    farcaster_pairing::runtime()
        .unwrap()
        .block_on(drafts.flush())
        .unwrap();
    drop(drafts);

    let mut restored = open(
        Some(&checkpoint),
        Some(&peer),
        Some(session(&peer, 2)),
        &mut None,
    );
    assert_eq!(restored.current(), second);
    assert!(restored.model.attachments_for("1").is_empty());
    assert!(!restored.loaded.contains("1"));
    assert_eq!(restored.switch_to("1".into(), second), first);
    assert!(restored.current_upload() == Some(upload));
    assert_eq!(fs::read(&uploads).unwrap(), bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(fs::metadata(&uploads).unwrap().ino(), inode);
    }
}

#[test]
fn failed_migration_survives_a_checkpoint_save_and_retries_the_original_chat() {
    let directory = tempfile::tempdir().unwrap();
    let peer = ConfirmedPeer {
        previous_addresses: Vec::new(),
        alias: String::new(),
        name: String::new(),
        host: "192.168.1.2:7433".into(),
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

#[test]
fn failed_offscreen_promotion_recovers_under_the_permanent_chat_on_restart() {
    let directory = tempfile::tempdir().unwrap();
    let peer = ConfirmedPeer {
        previous_addresses: Vec::new(),
        alias: String::new(),
        name: String::new(),
        host: "192.168.1.2:7433".into(),
        peer_id: farcaster_pairing::DeviceKey::generate()
            .public()
            .to_string(),
    };
    let checkpoint = directory.path().join("replay.json");
    let upload = Upload::File(FileUpload::new("example.txt", b"attachment").unwrap());
    let mut drafts = open(
        Some(&checkpoint),
        Some(&peer),
        Some(session(&peer, -1)),
        &mut None,
    );
    let follow_up = ComposerSnapshot::new("follow-up".into(), 5, 4..5);
    drafts.set_upload(Some(upload.clone()));
    drafts.switch_to("1".into(), follow_up.clone());
    let path = directory.path().join("composer-drafts").join(&peer.peer_id);
    fs::create_dir_all(path.join("2.draft")).unwrap();

    drafts.promote("-1", "2".into());
    assert_eq!(drafts.current_buffer(), "1");
    let runtime = farcaster_pairing::runtime().unwrap();
    assert!(runtime.block_on(drafts.flush()).is_err());
    assert!(path.join("-1.draft").is_file());
    assert!(path.join("-1.uploads").is_file());
    drop(drafts);

    let drafts = open(
        Some(&checkpoint),
        Some(&peer),
        Some(session(&peer, 2)),
        &mut None,
    );
    assert_eq!(drafts.current(), follow_up);
    assert!(drafts.current_upload() == Some(upload.clone()));
    assert_eq!(drafts.model.attachments_for("2").len(), 1);
    assert!(runtime.block_on(drafts.flush()).is_err());
    fs::remove_dir(path.join("2.draft")).unwrap();
    runtime.block_on(drafts.flush()).unwrap();
    assert!(!path.join("-1.draft").exists());
    assert!(!path.join("-1.uploads").exists());
    drop(drafts);

    let reopened = open(
        Some(&checkpoint),
        Some(&peer),
        Some(session(&peer, 2)),
        &mut None,
    );
    assert_eq!(reopened.current(), follow_up);
    assert!(reopened.current_upload() == Some(upload));
}

#[test]
fn flush_retries_a_failed_save_without_another_edit() {
    let directory = tempfile::tempdir().unwrap();
    let peer = ConfirmedPeer {
        previous_addresses: Vec::new(),
        alias: String::new(),
        name: String::new(),
        host: "192.168.1.2:7433".into(),
        peer_id: farcaster_pairing::DeviceKey::generate()
            .public()
            .to_string(),
    };
    let checkpoint = directory.path().join("replay.json");
    let occupied = directory
        .path()
        .join("composer-drafts")
        .join(&peer.peer_id)
        .join("1.draft");
    fs::create_dir_all(&occupied).unwrap();
    let mut drafts = open(
        Some(&checkpoint),
        Some(&peer),
        Some(session(&peer, 1)),
        &mut None,
    );
    let text = ComposerSnapshot::new("recent".into(), 6, 6..6);
    drafts.capture_current(text.clone());
    let runtime = farcaster_pairing::runtime().unwrap();
    assert!(runtime.block_on(drafts.flush()).is_err());
    assert!(runtime.block_on(drafts.flush()).is_err());
    fs::remove_dir(occupied).unwrap();
    runtime.block_on(drafts.flush()).unwrap();
    drop(drafts);
    let restored = open(
        Some(&checkpoint),
        Some(&peer),
        Some(session(&peer, 1)),
        &mut None,
    );
    assert_eq!(restored.current(), text);
}
