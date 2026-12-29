use super::*;
use farcaster_pairing::{ConfirmedPeer, sessions::FileUpload};
use farcaster_sessions::ComposerSnapshot;

fn session(peer: &ConfirmedPeer, local: i64) -> farcaster_pairing::sessions::MachineSessionId {
    farcaster_pairing::sessions::MachineSessionId::new(peer.peer_id, local)
}

#[test]
fn restores_multiple_drafts_and_writes_attachment_bytes_only_on_change() {
    let directory = tempfile::tempdir().unwrap();
    let peer = ConfirmedPeer {
        addresses: vec!["192.168.1.2".parse().unwrap()],
        disabled_addresses: Vec::new(),
        alias: String::new(),
        name: String::new(),
        peer_id: farcaster_pairing::DeviceKey::generate().public(),
    };
    let upload = Upload::File(FileUpload::new("example.txt", b"attachment").unwrap());
    let mut drafts = open(
        Some(directory.path()),
        Some(peer.peer_id),
        Some(session(&peer, 1)),
    );
    drafts.set_upload(Some(upload.clone()));
    farcaster_pairing::runtime()
        .unwrap()
        .block_on(drafts.flush())
        .unwrap();

    let path = directory
        .path()
        .join("drafts")
        .join(peer.peer_id.to_string());
    let uploads = path.join("1.uploads");
    let bytes = fs::read(&uploads).unwrap();
    assert!(bytes.windows(10).any(|chunk| chunk == b"attachment"));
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
        Some(directory.path()),
        Some(peer.peer_id),
        Some(session(&peer, 2)),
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
fn failed_offscreen_promotion_recovers_under_the_permanent_chat_on_restart() {
    let directory = tempfile::tempdir().unwrap();
    let peer = ConfirmedPeer {
        addresses: vec!["192.168.1.2".parse().unwrap()],
        disabled_addresses: Vec::new(),
        alias: String::new(),
        name: String::new(),
        peer_id: farcaster_pairing::DeviceKey::generate().public(),
    };
    let upload = Upload::File(FileUpload::new("example.txt", b"attachment").unwrap());
    let mut drafts = open(
        Some(directory.path()),
        Some(peer.peer_id),
        Some(session(&peer, -1)),
    );
    let follow_up = ComposerSnapshot::new("follow-up".into(), 5, 4..5);
    drafts.set_upload(Some(upload.clone()));
    drafts.switch_to("1".into(), follow_up.clone());
    let path = directory
        .path()
        .join("drafts")
        .join(peer.peer_id.to_string());
    fs::create_dir_all(path.join("2.draft")).unwrap();

    drafts.promote("-1", "2".into());
    assert_eq!(drafts.current_buffer(), "1");
    let runtime = farcaster_pairing::runtime().unwrap();
    assert!(runtime.block_on(drafts.flush()).is_err());
    assert!(path.join("-1.draft").is_file());
    assert!(path.join("-1.uploads").is_file());
    drop(drafts);

    let drafts = open(
        Some(directory.path()),
        Some(peer.peer_id),
        Some(session(&peer, 2)),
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
        Some(directory.path()),
        Some(peer.peer_id),
        Some(session(&peer, 2)),
    );
    assert_eq!(reopened.current(), follow_up);
    assert!(reopened.current_upload() == Some(upload));
}

#[test]
fn flush_retries_a_failed_save_without_another_edit() {
    let directory = tempfile::tempdir().unwrap();
    let peer = ConfirmedPeer {
        addresses: vec!["192.168.1.2".parse().unwrap()],
        disabled_addresses: Vec::new(),
        alias: String::new(),
        name: String::new(),
        peer_id: farcaster_pairing::DeviceKey::generate().public(),
    };
    let occupied = directory
        .path()
        .join("drafts")
        .join(peer.peer_id.to_string())
        .join("1.draft");
    fs::create_dir_all(&occupied).unwrap();
    let mut drafts = open(
        Some(directory.path()),
        Some(peer.peer_id),
        Some(session(&peer, 1)),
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
        Some(directory.path()),
        Some(peer.peer_id),
        Some(session(&peer, 1)),
    );
    assert_eq!(restored.current(), text);
}
