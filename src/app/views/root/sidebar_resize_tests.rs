use super::*;
use gpui::{point, px};

#[test]
fn collapse_requires_a_short_press_without_any_drag() {
    let started = Instant::now();
    let mut press = SidebarResize {
        sidebar: Sidebar::Details,
        origin: point(px(100.0), px(100.0)),
        started,
        moved: false,
    };
    press.track(point(px(102.0), px(102.0)));
    assert!(press.is_click(started + Duration::from_millis(249)));
    assert!(!press.is_click(started + Duration::from_millis(250)));
    press.track(point(px(100.0), px(104.0)));
    press.track(press.origin);
    assert!(!press.is_click(started + Duration::from_millis(100)));
}

#[gpui::test]
fn collapsed_sidebars_reopen_from_their_edge_buttons(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::collapsed_sidebars_reopen_from_their_edge_buttons"
        ),
        cx,
        |cx, app, _, _| {
            cx.simulate_resize(gpui::size(px(1440.0), px(900.0)));
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.views.workgraph_inspector_issue = Some(1);
                    cx.notify();
                })
            });

            for (edge, button, divider) in [
                (
                    "session-rail-edge",
                    "toggle-session-rail",
                    "session-rail-resize",
                ),
                ("run-panel-edge", "toggle-run-panel", "run-panel-resize"),
            ] {
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let handle = cx.debug_bounds(divider).expect("visible divider");
                cx.simulate_click(handle.center(), Default::default());
                cx.update(|window, cx| window.draw(cx).clear(cx));
                assert!(
                    cx.debug_bounds(divider).is_none(),
                    "{divider} should collapse"
                );
                let strip = cx.debug_bounds(edge).expect("collapsed edge strip");
                let pill = cx.debug_bounds(button).expect("edge expand button");
                let theme = crate::app::ui::theme::theme();
                assert_eq!(strip.size.width, theme.size(16.0));
                assert_eq!(pill.size, gpui::size(theme.size(6.0), theme.size(64.0)));
                assert_eq!(pill.center(), strip.center());

                cx.simulate_click(pill.center(), Default::default());
                cx.update(|window, cx| window.draw(cx).clear(cx));
                assert!(cx.debug_bounds(edge).is_none());
                assert!(cx.debug_bounds(divider).is_some());
            }
        },
    );
}

#[gpui::test]
fn dividers_track_drags_and_save_clicks(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(module_path!(), "::dividers_track_drags_and_save_clicks"),
        cx,
        |cx, app, _, _| {
            for (sidebar, selector) in [
                (Sidebar::Sessions, "session-rail-resize"),
                (Sidebar::Details, "run-panel-resize"),
            ] {
                let divider = |cx: &mut gpui::VisualTestContext| {
                    cx.update(|window, cx| window.draw(cx).clear(cx));
                    cx.debug_bounds(selector).map(|bounds| bounds.center())
                };
                let origin = divider(cx).expect("visible divider");
                // Click on the panel side of the right divider, where session details block hits.
                cx.simulate_click(origin + point(px(2.), px(0.)), Default::default());
                assert_eq!(divider(cx), None);
                let saved = crate::app::persistence::open()
                    .unwrap()
                    .load_panel_layout()
                    .unwrap()
                    .unwrap();
                assert!(match sidebar {
                    Sidebar::Sessions => saved.session_rail_hidden,
                    Sidebar::Details => saved.run_panel_hidden,
                });
                cx.update(|_, cx| app.update(cx, |app, cx| app.toggle_sidebar(sidebar, cx)));
                assert_eq!(divider(cx), Some(origin), "reopening preserves width");

                cx.simulate_mouse_down(origin, MouseButton::Left, Default::default());
                for dx in [30., -20.] {
                    let position = origin + point(px(dx), px(0.));
                    cx.simulate_mouse_move(position, Some(MouseButton::Left), Default::default());
                    assert_eq!(divider(cx), Some(position), "track movement before release");
                }
                let destination = origin + point(px(10.), px(0.));
                cx.simulate_mouse_up(destination, MouseButton::Left, Default::default());
                assert_eq!(divider(cx), Some(destination), "apply the release position");
            }
        },
    );
}
