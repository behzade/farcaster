use super::{super::*, can_retry_revocations, pending_revocations, save_alias, saved_alias};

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

fn pending_urls(device: DeviceId) -> Vec<String> {
    let mut urls = pending_revocations()
        .into_iter()
        .filter(|pending| pending.device == device)
        .map(|pending| pending.url)
        .collect::<Vec<_>>();
    urls.sort_unstable();
    urls
}

#[gpui::test]
fn forgetting_records_both_legacy_management_and_active_relay(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::forgetting_records_both_legacy_management_and_active_relay"
        ),
        cx,
        |_, _, _, _| {
            let base = directory().unwrap();
            let device = pair(&base);
            let settings = base.join("relay-url");
            fs::write(&settings, RELAY_A).unwrap();
            save_alias("relay-a").unwrap();
            // Older versions replaced this file without preserving the old URL.
            fs::write(&settings, RELAY_B).unwrap();
            assert!(saved_alias().is_none());

            forget_device(device).unwrap();

            assert!(!paired(&base, device));
            assert_eq!(pending_urls(device), [RELAY_A, RELAY_B]);
            assert!(can_retry_revocations(&pending_revocations()));
        },
    );
}

#[gpui::test]
fn forgetting_deduplicates_equivalent_relay_urls(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::forgetting_deduplicates_equivalent_relay_urls"
        ),
        cx,
        |_, _, _, _| {
            let base = directory().unwrap();
            let device = pair(&base);
            fs::write(
                base.join("relay-url"),
                "HTTPS://RELAY-A.EXAMPLE.INVALID:443",
            )
            .unwrap();
            save_alias("relay-a").unwrap();
            share_relay(device, true).unwrap();

            forget_device(device).unwrap();
            forget_device(device).unwrap();

            assert_eq!(pending_urls(device), [RELAY_A]);
            assert!(!base.join(format!("relay-offer-{device}")).exists());
        },
    );
}

#[gpui::test]
fn switching_and_clearing_relay_preserves_urls_for_peers_at_the_time(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::switching_and_clearing_relay_preserves_urls_for_peers_at_the_time"
        ),
        cx,
        |cx, app, _, _| {
            let base = directory().unwrap();
            relay_control::set_paused(&base, true).unwrap();
            let first = pair(&base);
            cx.update(|_, cx| app.update(cx, |app, cx| app.set_session_relay(RELAY_A, cx)))
                .unwrap();
            share_relay(first, true).unwrap();

            cx.update(|_, cx| app.update(cx, |app, cx| app.set_session_relay(RELAY_B, cx)))
                .unwrap();
            assert!(offered_relay(first).unwrap().is_none());
            assert!(!base.join(format!("relay-offer-{first}")).exists());
            let second = pair(&base);
            share_relay(second, true).unwrap();
            cx.update(|_, cx| app.update(cx, |app, cx| app.set_session_relay("", cx)))
                .unwrap();

            assert!(!base.join("relay-url").exists());
            assert!(!base.join(format!("relay-offer-{second}")).exists());
            assert!(pending_revocations().is_empty());
            forget_device(first).unwrap();
            forget_device(second).unwrap();
            assert_eq!(pending_urls(first), [RELAY_A, RELAY_B]);
            assert_eq!(pending_urls(second), [RELAY_B]);
            assert!(!can_retry_revocations(&pending_revocations()));
        },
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

#[gpui::test]
fn replacing_or_removing_management_keeps_older_relay_obligations(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::replacing_or_removing_management_keeps_older_relay_obligations"
        ),
        cx,
        |_, _, _, _| {
            const RELAY_C: &str = "https://relay-c.example.invalid/";
            let base = directory().unwrap();
            let device = pair(&base);
            let settings = base.join("relay-url");
            fs::write(&settings, RELAY_A).unwrap();
            save_alias("relay-a").unwrap();
            fs::write(&settings, RELAY_B).unwrap();
            save_alias("relay-b").unwrap();
            assert_eq!(saved_alias().as_deref(), Some("relay-b"));
            fs::write(&settings, RELAY_C).unwrap();
            save_alias("").unwrap();

            assert!(!base.join("relay-management").exists());
            assert!(pending_revocations().is_empty());
            forget_device(device).unwrap();
            assert_eq!(pending_urls(device), [RELAY_A, RELAY_B, RELAY_C]);
        },
    );
}

#[gpui::test]
fn forgetting_keeps_other_revocations_when_one_write_fails(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::forgetting_keeps_other_revocations_when_one_write_fails"
        ),
        cx,
        |_, _, _, _| {
            let base = directory().unwrap();
            let device = pair(&base);
            save_machine(&Peer::new(device, "192.168.10.2:7434".parse().unwrap()).unwrap())
                .unwrap();
            let settings = base.join("relay-url");
            fs::write(&settings, RELAY_A).unwrap();
            save_alias("relay-a").unwrap();
            fs::write(&settings, RELAY_B).unwrap();
            let blocked = super::PendingRevocation {
                url: RELAY_A.into(),
                device,
            };
            fs::create_dir(blocked.path(&base)).unwrap();

            assert!(forget_device(device).is_err());
            assert!(!paired(&base, device));
            assert!(saved_machines().is_empty());
            assert_eq!(pending_urls(device), [RELAY_B]);
        },
    );
}
