use super::{
    super::*, can_retry_revocations, capture_stderr, new_update_notice, parse_relay_url,
    pending_revocations, save_alias, saved_alias,
};

pub(in crate::app) fn seed_legacy_removal(base: &Path, device: DeviceId, url: &str) -> PathBuf {
    let record = super::PendingRevocation {
        url: url.into(),
        device,
    };
    let path = record.path(base);
    fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    path
}

const RELAY_A: &str = "https://relay-a.example.invalid/";
const RELAY_B: &str = "https://relay-b.example.invalid/";

fn pair(base: &Path) -> DeviceId {
    let device = DeviceKey::generate().public();
    save_peer(
        base,
        &Peer::new(device, "127.0.0.1:12345".parse().unwrap()).unwrap(),
    )
    .unwrap();
    device
}

#[gpui::test]
fn forget_is_local_after_relay_changes_and_with_legacy_removals(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::forget_is_local_after_relay_changes_and_with_legacy_removals"
        ),
        cx,
        |cx, app, _, _| {
            let base = directory().unwrap();
            relay_control::set_paused(&base, true).unwrap();
            let target = pair(&base);
            let other = DeviceKey::generate().public();
            save_machine(&Peer::new(other, "192.168.10.2:7434".parse().unwrap()).unwrap()).unwrap();
            let previously_forgotten = DeviceKey::generate().public();
            cx.update(|_, cx| {
                app.update(cx, |app, cx| app.set_session_relay(RELAY_A, cx).unwrap())
            });
            save_alias("relay-a").unwrap();
            share_relay(target, true).unwrap();
            cx.update(|_, cx| {
                app.update(cx, |app, cx| app.set_session_relay(RELAY_B, cx).unwrap())
            });
            assert!(offered_relay(target).unwrap().is_none());
            save_alias("relay-b").unwrap();
            assert_eq!(saved_alias().as_deref(), Some("relay-b"));
            cx.update(|_, cx| app.update(cx, |app, cx| app.set_session_relay("", cx).unwrap()));
            save_alias("").unwrap();
            assert!(!fs::read_dir(&base).unwrap().flatten().any(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("relay-revoke-")
            }));

            let stale = seed_legacy_removal(&base, target, RELAY_A);
            let kept = seed_legacy_removal(&base, other, RELAY_A);
            let pending = seed_legacy_removal(&base, previously_forgotten, RELAY_B);
            fs::write(base.join("relay-url"), RELAY_B).unwrap();
            save_alias("relay-b").unwrap();
            share_relay(target, true).unwrap();
            forget_device(target).unwrap();
            forget_device(target).unwrap();

            assert!(!paired(&base, target));
            assert!(saved_machines().iter().any(|(id, _)| *id == other));
            assert!(!stale.exists());
            assert!(kept.is_file() && pending.is_file());
            assert!(offered_relay(target).unwrap().is_none());
            let outstanding = pending_revocations();
            assert_eq!(outstanding.len(), 1);
            assert_eq!(outstanding[0].device, previously_forgotten);
            assert!(can_retry_revocations(&outstanding));
            forget_device(other).unwrap();
            assert!(!kept.exists());
            assert!(pending.is_file());
        },
    );
}

#[tokio::test]
async fn ssh_stderr_is_bounded_and_drained_to_end() {
    use tokio::io::AsyncWriteExt as _;

    let (reader, mut writer) = tokio::io::duplex(128);
    let mut captured = Vec::new();
    let (capture, write) = tokio::join!(capture_stderr(reader, &mut captured), async move {
        writer.write_all(&[b'x'; 8000]).await
    });
    capture.unwrap();
    write.unwrap();
    assert_eq!(captured, [b'x'; 4096]);
}

#[tokio::test]
async fn ssh_revocation_uses_path_without_overriding_host_config() {
    use std::{os::unix::fs::PermissionsExt as _, process::Command};

    const CHILD: &str = "FARCASTER_TEST_SSH_REVOCATION_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let pending = super::PendingRevocation {
            url: RELAY_A.into(),
            device: DeviceKey::generate().public(),
        };
        super::revoke("test-relay", &pending).await.unwrap();
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let old_config = temp.path().join(".ssh/farcaster-relays");
    fs::create_dir_all(&old_config).unwrap();
    fs::write(old_config.join("test-relay.conf"), "").unwrap();
    let ssh = temp.path().join("ssh");
    fs::write(
        &ssh,
        r#"#!/bin/sh
while [ "$#" -gt 3 ]; do
    [ "$1" != -F ] || exit 1
    shift
done
[ "$1" = test-relay ] && [ "$2" = FARCASTER-REVOKE-v1 ] || exit 1
printf 'FARCASTER-REVOKED-v1 https://relay-a.example.invalid/ %s\n' "$3"
"#,
    )
    .unwrap();
    fs::set_permissions(ssh, fs::Permissions::from_mode(0o700)).unwrap();
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "app::mobile_sessions::relay_management::tests::ssh_revocation_uses_path_without_overriding_host_config"])
        .env(CHILD, "1")
        .env("HOME", temp.path())
        .env("PATH", temp.path())
        .output()
        .unwrap();
    assert!(
        child.status.success() && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}

#[gpui::test]
fn forgetting_clears_voice_parts_for_only_the_forgotten_peer(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::forgetting_clears_voice_parts_for_only_the_forgotten_peer"
        ),
        cx,
        |_, _, _, _| {
            let base = directory().unwrap();
            let forgotten = pair(&base);
            let kept = pair(&base);
            let voice = base.join("voice");
            let target = voice.join(forgotten.to_string());
            let other = voice.join(kept.to_string());
            fs::create_dir_all(target.join("recording")).unwrap();
            fs::create_dir_all(other.join("recording")).unwrap();

            forget_device(forgotten).unwrap();

            assert!(!target.exists());
            assert!(other.join("recording").is_dir());
        },
    );
}

#[gpui::test]
fn removes_delivered_and_expired_voice_parts_but_keeps_retryable_parts(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::removes_delivered_and_expired_voice_parts_but_keeps_retryable_parts"
        ),
        cx,
        |_, _, _, _| {
            let base = directory().unwrap();
            let device = pair(&base);
            let voice = base.join("voice").join(device.to_string());
            let send = |id, response| {
                let submission_id = link::submission_key([id; 16]);
                let path = voice.join(&submission_id);
                fs::create_dir_all(&path).unwrap();
                let (reply, receipt) = async_channel::bounded(1);
                reply.try_send(response).unwrap();
                futures::executor::block_on(
                    Work::Prompt(PromptDelivery {
                        receipt,
                        device,
                        submission_id,
                    })
                    .finish(),
                );
                path
            };
            let delivered = send(1, Response::Submitted);
            let unsent = send(2, reject("The backend did not confirm delivery."));
            let stale = voice.join(link::submission_key([3; 16]));
            fs::create_dir_all(&stale).unwrap();
            fs::File::open(&stale)
                .unwrap()
                .set_modified(std::time::SystemTime::now() - Duration::from_secs(8 * 86400))
                .unwrap();

            prune_voice_recordings(&base).unwrap();
            assert!(!delivered.exists());
            assert!(!stale.exists());
            assert!(unsent.is_dir());
        },
    );
}

#[test]
fn saved_ssh_alias_survives_the_storage_change() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("relay-management");
    fs::write(
        &path,
        serde_json::json!({"url": RELAY_A, "alias": "my-relay"}).to_string(),
    )
    .unwrap();
    let previous = super::management(dir.path()).unwrap();
    assert_eq!(previous.alias, "my-relay");
    super::storage::write_synced(&path, &previous).unwrap();
    let current = super::management(dir.path()).unwrap();
    assert_eq!(current.url, RELAY_A);
    assert_eq!(current.alias, previous.alias);
}

#[test]
fn upgrade_notice_is_shown_once_for_each_relay_and_release() {
    let dir = tempfile::tempdir().unwrap();
    let relay = parse_relay_url("https://relay.example.com/")
        .unwrap()
        .unwrap();
    assert!(new_update_notice(dir.path(), &relay, "v1.0.1"));
    assert!(!new_update_notice(dir.path(), &relay, "v1.0.1"));
    assert!(new_update_notice(dir.path(), &relay, "v1.0.2"));
}
