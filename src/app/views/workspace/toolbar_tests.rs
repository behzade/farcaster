use std::sync::Arc;

use gpui::{Bounds, Pixels, VisualTestContext, px, size};

use crate::app::{AppSurface, PickerScope, ProjectPickerIntent, test_support::with_offline_app};

fn controls(cx: &mut VisualTestContext) -> [Bounds<Pixels>; 5] {
    [
        "workspace-session-title",
        "open-projects",
        "show-chat-surface",
        "show-editor-surface",
        "show-terminal-surface",
    ]
    .map(|id| cx.debug_bounds(id).expect(id))
}

fn resize(cx: &mut VisualTestContext, width: f32) {
    cx.simulate_resize(size(px(width), px(820.)));
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, id: &'static str) {
    let point = cx.debug_bounds(id).expect(id).center();
    cx.simulate_click(point, Default::default());
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
fn toolbar_tracks_panes_and_stays_put_across_views(cx: &mut gpui::TestAppContext) {
    with_offline_app(
        concat!(
            module_path!(),
            "::toolbar_tracks_panes_and_stays_put_across_views"
        ),
        cx,
        |cx, app, _, project| {
            let session = crate::sessions::SessionSummary::from_cached(
                "toolbar-session".into(),
                project.join("toolbar-session.jsonl"),
                project.join("a-very-long-project-name-with-no-natural-breaks"),
                "Keep my reading position when switching between long conversations".into(),
                String::new(),
                String::new(),
                None,
                std::time::SystemTime::now(),
                0,
                Default::default(),
                false,
                false,
                String::new(),
            );
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    Arc::make_mut(&mut app.snapshot).selected_session = Some(session.path.clone());
                    app.sessions.all = vec![session.clone()].into();
                    app.sessions.visible = vec![session].into();
                    app.sessions.selected_draft = None;
                    app.lifecycle.pending_session_switch = None;
                    cx.notify();
                });
            });

            for (width, side) in [
                (390., 330.),
                (540., 330.),
                (620., 330.),
                (960., 330.),
                (1180., 220.),
                (1180., 430.),
                (1600., 330.),
                (1240., 330.),
            ] {
                cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        app.begin_session_rail_resize(app.views.session_rail.read(cx).width(), cx);
                        app.update_session_rail_resize(px(side), cx);
                        app.begin_run_panel_resize(-app.views.run_panel.read(cx).width(), cx);
                        app.update_run_panel_resize(-px(side), cx);
                        app.finish_resizes(cx);
                    });
                });
                resize(cx, width);
                let [title, project, chat, editor, terminal] = controls(cx);
                let navigation = cx.debug_bounds("workspace-navigation").unwrap();
                let tools = cx.debug_bounds("workspace-project-tools").unwrap();
                let name = cx.debug_bounds("workspace-project-name").unwrap();
                assert!(
                    navigation.right() < project.left() && title.size.width > name.size.width,
                    "width {width}, project {name:?}, title {title:?}"
                );
                assert!(
                    project.right() < title.left() && title.right() < chat.left(),
                    "width {width}"
                );
                assert!(chat.right() <= editor.left() && editor.right() <= terminal.left());
                assert!(terminal.right() < tools.left());
                for bounds in [project, title, chat, editor, terminal, tools] {
                    assert_eq!(bounds.center().y, navigation.center().y, "width {width}");
                }
                if width >= 960. {
                    let rail = cx.debug_bounds("sessions-card").unwrap();
                    let new = cx.debug_bounds("sidebar-new-session-control").unwrap();
                    assert_eq!(navigation.right(), rail.right());
                    assert!(new.right() < rail.right());
                }
                if width >= 1180. {
                    let composer = cx.debug_bounds("composer-frame").unwrap();
                    assert_eq!(name.left(), composer.left());
                    assert!((terminal.left()..terminal.right()).contains(&composer.right()));
                    let plan = cx.debug_bounds("open-project-work").unwrap();
                    let notices = cx.debug_bounds("open-worker-notices").unwrap();
                    assert!(
                        tools.left() < plan.left()
                            && plan.right() < notices.left()
                            && notices.right() < tools.right()
                    );
                }
            }

            let windowed = cx.debug_bounds("workspace-sidebar-toggle").unwrap();
            let toggle_fullscreen = |cx: &mut VisualTestContext| {
                cx.update(|window, cx| {
                    window.toggle_fullscreen();
                    window.draw(cx).clear(cx);
                });
            };
            toggle_fullscreen(cx);
            let toggle = cx.debug_bounds("workspace-sidebar-toggle").unwrap();
            assert_eq!(toggle.left(), crate::app::ui::grid::sidebar_inset());
            #[cfg(target_os = "macos")]
            assert!(windowed.left() > toggle.left());
            for hidden in [true, false] {
                click(cx, "workspace-sidebar-toggle");
                assert_eq!(cx.debug_bounds("workspace-sidebar-toggle"), Some(toggle));
                assert_eq!(cx.debug_bounds("sessions-card").is_none(), hidden);
                assert_eq!(
                    cx.debug_bounds("sidebar-new-session-control").is_none(),
                    hidden
                );
                assert!(controls(cx)[0].left() > toggle.right());
            }
            toggle_fullscreen(cx);
            assert_eq!(cx.debug_bounds("workspace-sidebar-toggle"), Some(windowed));

            let positions = controls(cx);
            for surface in [AppSurface::Editor, AppSurface::Terminal, AppSurface::Chat] {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| app.set_surface(surface, cx));
                    window.draw(cx).clear(cx);
                });
                assert_eq!(controls(cx), positions, "{surface:?}");
            }
        },
    );
}

#[gpui::test]
fn toolbar_actions_work_inline_and_in_menus(cx: &mut gpui::TestAppContext) {
    with_offline_app(
        concat!(module_path!(), "::toolbar_actions_work_inline_and_in_menus"),
        cx,
        |cx, app, _, _| {
            for (width, menu) in [(1240., false), (510., true)] {
                resize(cx, width);
                let select = |cx: &mut VisualTestContext, button, item| {
                    if menu {
                        click(cx, "workspace-project-menu");
                        click(cx, item);
                    } else {
                        click(cx, button);
                    }
                };
                select(cx, "open-project-work", "dropdown-menu-icon-0");
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        assert_eq!(app.workspace.surface, AppSurface::Work);
                        app.show_chat_surface(window, cx);
                    });
                    window.draw(cx).clear(cx);
                });
                select(cx, "open-worker-notices", "dropdown-menu-icon-1");
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        assert!(app.overlays.view.worker_notices);
                        app.close_sheet(window, cx);
                    });
                });
            }

            resize(cx, 800.);
            click(cx, "workspace-sidebar-toggle");
            click(cx, "sidebar-new-session-control");
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert!(!app.overlays.view.sessions);
                assert_eq!(
                    app.navigation.picker.as_ref().unwrap().scope,
                    PickerScope::Projects(ProjectPickerIntent::NewSession)
                );
            });
        },
    );
}
