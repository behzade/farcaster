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
