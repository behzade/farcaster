use super::*;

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
