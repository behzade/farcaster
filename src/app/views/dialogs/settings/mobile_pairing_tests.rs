use super::*;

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
                std::fs::write(base.join(format!("checkouts-{id}.json")), "{}").unwrap();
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
                        base.join(format!("checkouts-{device}.json")).is_file(),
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
