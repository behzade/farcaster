use super::*;
use farcaster_pairing::sessions::CheckoutCatalog;
use std::fs;

#[gpui::test]
fn either_forget_button_removes_both_local_entries(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::either_forget_button_removes_both_local_entries"
        ),
        cx,
        |cx, app, _, _| {
            let base = directory().unwrap();
            cx.update(|_, cx| app.update(cx, |app, cx| app.set_relay_paused(true, cx)));
            std::fs::write(base.join("relay-url"), "https://relay.example.invalid/").unwrap();
            let devices = ["192.168.10.3:7434", "192.168.10.4:7434"].map(|address| {
                let id = farcaster_pairing::DeviceKey::generate().public();
                std::fs::write(base.join(format!("peer-{id}")), address).unwrap();
                save_machine(&Peer::new(id, address.parse().unwrap()).unwrap()).unwrap();
                std::fs::write(base.join(format!("checkouts-{id}.cbor")), "{}").unwrap();
                relay_management::tests::seed_legacy_removal(
                    &base,
                    id,
                    "https://older.example.invalid/",
                );
                id
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = crate::app::workspace::SettingsTab::Connections;
                })
            });
            cx.simulate_resize(size(px(1100.), px(1800.)));
            cx.run_until_parked();
            for (id, remaining) in [("forget-paired-device", 1), ("forget-linked-machine", 0)] {
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let viewport = cx.debug_bounds("settings-content").unwrap();
                cx.simulate_event(gpui::ScrollEvent {
                    source: gpui::ScrollSource::Pointer,
                    position: viewport.center(),
                    delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-100_000.))),
                    ..Default::default()
                });
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let button = cx.debug_bounds(id).expect(id);
                assert!(
                    viewport.contains(&button.center()),
                    "{id} is outside the viewport"
                );
                cx.simulate_click(button.center(), Default::default());
                cx.run_until_parked();
                let peers = saved_peers();
                let machines = saved_machines();
                assert!(relay_management::pending_revocations().is_empty());
                assert_eq!(peers.len(), remaining);
                assert_eq!(machines.len(), remaining);
                for device in devices {
                    let paired = peers.iter().any(|peer| peer.id() == device);
                    assert_eq!(machines.iter().any(|(id, _)| *id == device), paired);
                    assert_eq!(
                        base.join(format!("checkouts-{device}.cbor")).is_file(),
                        paired
                    );
                }
            }
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert!(cx.debug_bounds("forget-paired-device").is_none());
            assert!(cx.debug_bounds("forget-linked-machine").is_none());
        },
    );
}

#[gpui::test]
fn settings_connections_toggles_mobile_pairing_qr_card(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::settings_connections_toggles_mobile_pairing_qr_card"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| app.update(cx, |app, cx| app.open_settings(window, cx)));
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));

            let connections_tab = cx
                .debug_bounds("settings-tab-Connections")
                .expect("Connections tab");
            cx.simulate_click(connections_tab.center(), Default::default());
            cx.update(|window, cx| window.draw(cx).clear(cx));

            assert!(cx.debug_bounds("mobile-pairing-card").is_none());
            let toggle = cx
                .debug_bounds("toggle-mobile-pairing-qr")
                .expect("Pair mobile toggle");
            cx.simulate_click(toggle.center(), Default::default());
            cx.update(|window, cx| window.draw(cx).clear(cx));

            assert!(cx.debug_bounds("mobile-pairing-card").is_some());
        },
    );
}

#[gpui::test]
fn settings_disables_only_the_selected_machine_address(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::settings_disables_only_the_selected_machine_address"
        ),
        cx,
        |cx, app, _, _| {
            let id = farcaster_pairing::DeviceKey::generate().public();
            let old = "192.168.10.3:7434".parse().unwrap();
            let current = "10.22.10.81:7434".parse().unwrap();
            save_machine(&Peer::new(id, old).unwrap()).unwrap();
            save_machine(&Peer::new(id, current).unwrap()).unwrap();

            cx.update(|window, cx| app.update(cx, |app, cx| app.open_settings(window, cx)));
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let connections = cx.debug_bounds("settings-tab-Connections").unwrap();
            cx.simulate_click(connections.center(), Default::default());
            cx.update(|window, cx| window.draw(cx).clear(cx));

            let button = cx.debug_bounds("linked-address-192.168.10.3").unwrap();
            cx.simulate_click(button.center(), Default::default());
            let (_, machine) = saved_machines()
                .into_iter()
                .find(|(device, _)| *device == id)
                .unwrap();
            assert_eq!(machine.addresses, [*old.ip(), *current.ip()]);
            assert_eq!(machine.disabled_addresses, [*old.ip()]);
        },
    );
}

#[gpui::test]
fn narrow_settings_fit_relay_management_and_dismiss_pending_removal(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::narrow_settings_fit_relay_management_and_dismiss_pending_removal"
        ),
        cx,
        |cx, app, _, _| {
            let base = directory().unwrap();
            let device = farcaster_pairing::DeviceKey::generate().public();
            let url = format!("https://relay.example.invalid/{}/", "a".repeat(120));
            fs::write(base.join("relay-url"), &url).unwrap();
            relay_management::tests::seed_legacy_removal(&base, device, &url);

            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = crate::app::workspace::SettingsTab::Connections;
                })
            });
            cx.simulate_resize(size(px(560.), px(820.)));
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let viewport = cx.debug_bounds("settings-content").unwrap();
            cx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: viewport.center(),
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-100_000.))),
                ..Default::default()
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));

            let panel = cx.debug_bounds("settings-mobile-pairing").unwrap();
            for id in [
                "relay-ssh-alias",
                "save-relay-manager",
                "retry-relay-removal",
                "dismiss-relay-removal",
            ] {
                let control = cx.debug_bounds(id).expect(id);
                assert!(
                    control.right() <= panel.right(),
                    "{id}: {control:?} in {panel:?}"
                );
            }
            let dismiss = cx.debug_bounds("dismiss-relay-removal").unwrap();
            assert!(viewport.contains(&dismiss.center()));
            cx.simulate_click(dismiss.center(), Default::default());
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert!(relay_management::pending_revocations().is_empty());
            assert!(cx.debug_bounds("dismiss-relay-removal").is_none());
        },
    );
}

#[gpui::test]
fn relay_setup_inputs_use_known_phone_and_desktop_names(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::relay_setup_inputs_use_known_phone_and_desktop_names"
        ),
        cx,
        |_, _, _, _| {
            let base = directory().unwrap();
            let phone = farcaster_pairing::DeviceKey::generate().public();
            let desktop = farcaster_pairing::DeviceKey::generate().public();
            fs::write(base.join(format!("peer-{phone}")), "192.168.10.3:7434").unwrap();
            save_device_name(&format!("name-{phone}"), "Travel phone").unwrap();
            save_machine(&Peer::new(desktop, "192.168.10.4:7434".parse().unwrap()).unwrap())
                .unwrap();
            farcaster_pairing::storage::write(
                &base.join(format!("checkouts-{desktop}.cbor")),
                &CheckoutCatalog {
                    machine_name: "Studio desktop".into(),
                    projects: Vec::new(),
                },
            )
            .unwrap();

            let inputs = relay_setup_inputs().unwrap();
            assert_eq!(inputs["paired_devices"][phone.to_string()], "Travel phone");
            assert_eq!(
                inputs["paired_devices"][desktop.to_string()],
                "Studio desktop"
            );
        },
    );
}
