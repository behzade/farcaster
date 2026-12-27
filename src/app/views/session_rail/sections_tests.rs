use super::super::{ActiveSessionItem, FarcasterApp, SessionRailKind, tests::item};
use crate::{
    agent_activity::SessionStatusRecord,
    runtime::{RunStatus, RuntimeEvent, TestRuntime},
    sessions::{SessionSummary, session_target},
};
use gpui::{MouseButton, point, px, size};

fn chats() -> Vec<SessionSummary> {
    ["D", "C", "B", "A"]
        .into_iter()
        .enumerate()
        .map(|(index, title)| {
            item(
                title,
                index as i64 + 1,
                "/project",
                SessionRailKind::Project,
                false,
            )
            .session
        })
        .collect()
}

fn setup(app: &mut FarcasterApp, rows: &[SessionSummary], cx: &mut gpui::Context<FarcasterApp>) {
    app.workspace.session_rail_hidden = false;
    app.settings.group_sessions_by_project = false;
    app.sessions.drafts.clear();
    app.sessions.selected_draft = None;
    app.sessions.all = rows.to_vec().into();
    app.sessions.visible = app.sessions.all.clone().into();
    app.sessions.project_filter = None;
    app.sync_working_sessions();
    app.notify_session_rail(cx);
    cx.notify();
}

fn with_sessions(
    test_name: &str,
    cx: &mut gpui::TestAppContext,
    rows: &[SessionSummary],
    test: impl FnOnce(
        &mut FarcasterApp,
        &TestRuntime,
        &mut gpui::Window,
        &mut gpui::Context<FarcasterApp>,
    ),
) {
    crate::app::test_support::with_offline_app(
        &format!("{}::{test_name}", module_path!()),
        cx,
        |cx, app, runtime, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    setup(app, rows, cx);
                    test(app, runtime, window, cx);
                })
            });
        },
    );
}

fn status(row: &SessionSummary, status: RunStatus) -> RuntimeEvent {
    RuntimeEvent::SessionStatus {
        session: Some(row.path.clone()),
        target: session_target(&row.path),
        record: Some(SessionStatusRecord::for_row(row)),
        detail: None,
        status,
    }
}

fn check(
    app: &FarcasterApp,
    active: &[i64],
    working: &[i64],
    cx: &mut gpui::Context<FarcasterApp>,
) {
    let prepared = app.prepared_active_rows(cx);
    assert_eq!(
        prepared
            .visible_items()
            .map(ActiveSessionItem::app_session_id)
            .collect::<Vec<_>>(),
        active
    );
    assert_eq!(
        prepared
            .working
            .iter()
            .map(|row| row.item().expect("working chat").app_session_id())
            .collect::<Vec<_>>(),
        working
    );
    let mut visible = active.to_vec();
    if app.working_expanded() {
        visible.extend_from_slice(working);
    }
    assert_eq!(
        app.visible_session_targets()
            .iter()
            .map(ActiveSessionItem::app_session_id)
            .collect::<Vec<_>>(),
        visible
    );
}

#[gpui::test]
fn dragged_chat_keeps_its_place_until_its_own_run_returns(cx: &mut gpui::TestAppContext) {
    let rows = chats();
    with_sessions(
        "dragged_chat_keeps_its_place_until_its_own_run_returns",
        cx,
        &rows,
        |app, runtime, _, cx| {
            check(app, &[4, 3, 2, 1], &[], cx);
            assert!(app.move_session_relative(1, 4, true, false, cx));
            check(app, &[4, 1, 3, 2], &[], cx);
            for (id, rest, returned) in [
                (2, [4, 1, 3], [2, 4, 1, 3]),
                (3, [2, 4, 1], [3, 2, 4, 1]),
                (1, [3, 2, 4], [1, 3, 2, 4]),
            ] {
                let row = &rows[id as usize - 1];
                runtime.send_event(status(row, RunStatus::Working));
                app.drain_runtime(cx);
                check(app, &rest, &[id], cx);
                runtime.send_event(status(row, RunStatus::Done));
                app.drain_runtime(cx);
                check(app, &returned, &[], cx);
            }
            assert!(app.move_session_relative(1, 2, true, false, cx));
            runtime.send_event(status(&rows[0], RunStatus::Done));
            app.drain_runtime(cx);
            check(app, &[3, 2, 1, 4], &[], cx);
            let mut with_new = rows.clone();
            with_new.push(item("new", 5, "/project", SessionRailKind::Project, false).session);
            setup(app, &with_new, cx);
            check(app, &[5, 3, 2, 1, 4], &[], cx);
        },
    );
}

#[gpui::test]
fn working_panel_collapse_and_pin_controls_follow_live_events(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::working_panel_collapse_and_pin_controls_follow_live_events"
        ),
        cx,
        |cx, app, runtime, _| {
            cx.simulate_resize(size(px(1400.), px(900.)));
            let rows = chats();
            cx.update(|_, cx| app.update(cx, |app, cx| setup(app, &rows, cx)));
            let draw = |cx: &mut gpui::VisualTestContext| {
                cx.update(|_, cx| app.update(cx, |app, cx| app.drain_runtime(cx)));
                cx.update(|window, cx| window.draw(cx).clear(cx));
            };
            let click = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
                let button = cx.debug_bounds(selector).expect("visible sidebar control");
                cx.simulate_click(button.center(), Default::default());
                draw(cx);
            };
            draw(cx);
            assert!(cx.debug_bounds("working-panel").is_none());
            runtime.send_event(status(&rows[1], RunStatus::Working));
            draw(cx);
            assert!(cx.debug_bounds("session-status-glyph").is_none());
            assert!(cx.debug_bounds("session-status-label").is_none());
            let working = cx.debug_bounds("working-panel").expect("Working header");
            let working_count = cx.debug_bounds("working-panel-count").unwrap();
            let archived = cx.debug_bounds("archived-panel").expect("Archived header");
            let chat = cx.debug_bounds("session-pin-2").expect("Working chat");
            assert!(
                working.bottom() <= chat.top() && chat.bottom() <= archived.top(),
                "{working:?} {chat:?} {archived:?}"
            );
            click(cx, "working-panel");
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    assert!(!app.working_expanded());
                    check(app, &[4, 3, 1], &[2], cx);
                })
            });
            click(cx, "working-panel");
            runtime.send_event(status(&rows[1], RunStatus::Retrying));
            draw(cx);
            assert!(cx.debug_bounds("session-status-label").is_some());
            runtime.send_event(status(&rows[1], RunStatus::Working));
            draw(cx);
            assert!(cx.debug_bounds("session-status-label").is_none());
            click(cx, "session-pin-2");
            let pinned = cx.debug_bounds("pinned-sessions").expect("Pinned header");
            let pinned_count = cx.debug_bounds("pinned-sessions-count").unwrap();
            let divider = cx.debug_bounds("session-scope-divider").expect("divider");
            assert_eq!(pinned.top(), divider.bottom());
            assert_eq!(pinned.size, working.size);
            assert_eq!(pinned_count.right(), working_count.right());
            assert!(cx.debug_bounds("working-panel").is_none());
            assert!(cx.debug_bounds("session-status-label").is_some());
            let pin = cx.debug_bounds("session-pin-2").unwrap();
            runtime.send_event(status(&rows[1], RunStatus::Done));
            draw(cx);
            assert_eq!(cx.debug_bounds("session-pin-2"), Some(pin));
            cx.update(|_, cx| app.update(cx, |app, cx| check(app, &[2, 4, 3, 1], &[], cx)));
            click(cx, "session-pin-2");
            assert!(cx.debug_bounds("pinned-sessions").is_none());
            cx.update(|_, cx| app.update(cx, |app, cx| check(app, &[4, 3, 2, 1], &[], cx)));

            // Drag D under A by the row body, then use the same gesture to reorder pins.
            let drop_after_a = |cx: &mut gpui::VisualTestContext| {
                let source = cx.debug_bounds("session-pin-1").expect("D").center();
                let target = cx.debug_bounds("session-pin-4").expect("A").center();
                let start = point(source.x - px(64.), source.y);
                let end = point(
                    target.x - px(64.),
                    target.y + super::super::session_row_height() / 2.,
                );
                cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
                cx.simulate_mouse_move(
                    start + point(px(12.), px(0.)),
                    Some(MouseButton::Left),
                    Default::default(),
                );
                cx.simulate_mouse_move(end, Some(MouseButton::Left), Default::default());
                draw(cx);
                cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
                draw(cx);
            };
            drop_after_a(cx);
            cx.update(|_, cx| app.update(cx, |app, cx| check(app, &[4, 1, 3, 2], &[], cx)));
            click(cx, "session-pin-1");
            click(cx, "session-pin-4");
            cx.update(|_, cx| assert_eq!(app.read(cx).sessions.order.pins(), &[1, 4]));
            drop_after_a(cx);
            cx.update(|_, cx| assert_eq!(app.read(cx).sessions.order.pins(), &[4, 1]));
        },
    );
}

#[gpui::test]
fn working_respects_folders_pins_search_and_batched_completions(cx: &mut gpui::TestAppContext) {
    let rows = chats();
    with_sessions(
        "working_respects_folders_pins_search_and_batched_completions",
        cx,
        &rows,
        |app, runtime, _, cx| {
            app.sessions.folders.create("Work".into(), Some(4));
            app.set_session_pinned(3, true, cx);
            for row in &rows {
                runtime.send_event(status(row, RunStatus::Working));
            }
            app.drain_runtime(cx);
            check(app, &[3, 4], &[2, 1], cx);
            runtime.send_event(status(&rows[0], RunStatus::Waiting));
            runtime.send_event(status(&rows[1], RunStatus::Retrying));
            app.drain_runtime(cx);
            check(app, &[3, 4], &[2, 1], cx);
            app.sessions.visible = vec![rows[2].clone()].into();
            app.notify_session_rail(cx);
            check(app, &[3], &[], cx);
            runtime.send_event(status(&rows[1], RunStatus::NeedsInput));
            runtime.send_event(status(&rows[0], RunStatus::Failed));
            app.drain_runtime(cx);
            app.sessions.visible = app.sessions.all.clone().into();
            app.notify_session_rail(cx);
            check(app, &[3, 1, 2, 4], &[], cx);
            assert!(app.move_session_relative(4, 3, false, false, cx));
            check(app, &[4, 3, 1, 2], &[], cx);
            app.set_session_pinned(4, false, cx);
            assert!(app.sessions.folders.folder_for(4).is_some());
            app.settings.group_sessions_by_project = true;
            app.set_session_pinned(3, false, cx);
            check(app, &[1, 2, 4, 3], &[], cx);
            app.settings.group_sessions_by_project = false;
            check(app, &[1, 2, 4], &[3], cx);
            app.begin_status_filter(RunStatus::NeedsInput, cx);
            check(app, &[2], &[], cx);
            app.end_status_filter(cx);
            check(app, &[1, 2, 4], &[3], cx);
        },
    );
}

#[gpui::test]
fn pin_survives_archive_and_unassigned_chats_stay_distinct(cx: &mut gpui::TestAppContext) {
    let mut rows = chats();
    rows[0].app_session_id = 0;
    rows[1].app_session_id = 0;
    with_sessions(
        "pin_survives_archive_and_unassigned_chats_stay_distinct",
        cx,
        &rows,
        |app, runtime, window, cx| {
            app.set_session_pinned(3, true, cx);
            check(app, &[3, 4, 0, 0], &[], cx);
            let key = rows[2].catalog_key();
            app.request_rail_archive(key.clone(), true, window, cx);
            check(app, &[4, 0, 0], &[], cx);
            app.request_rail_archive(key, false, window, cx);
            check(app, &[3, 4, 0, 0], &[], cx);
            runtime.send_event(status(&rows[0], RunStatus::Compacting));
            app.drain_runtime(cx);
            check(app, &[3, 4, 0], &[0], cx);
            let current = app.prepared_active_rows(cx);
            assert_eq!(
                current.working_identities().collect::<Vec<_>>(),
                [super::super::session_row_identity(&rows[0])]
            );
            runtime.send_event(status(&rows[1], RunStatus::Working));
            runtime.send_event(status(&rows[0], RunStatus::Stopped));
            app.drain_runtime(cx);
            check(app, &[3, 4, 0], &[0], cx);
            assert_eq!(
                app.prepared_active_rows(cx)
                    .working_identities()
                    .collect::<Vec<_>>(),
                [super::super::session_row_identity(&rows[1])]
            );
            runtime.send_event(status(&rows[1], RunStatus::Done));
            app.drain_runtime(cx);
            check(app, &[3, 4, 0, 0], &[], cx);
        },
    );
}

#[gpui::test]
fn working_scroll_reveals_offscreen_chat_and_preserves_archive_space(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::working_scroll_reveals_offscreen_chat_and_preserves_archive_space"
        ),
        cx,
        |cx, app, runtime, project| {
            crate::app::project::trust::apply(project, crate::projects::TrustChoice::TrustProject)
                .expect("trust the test project");
            let mut rows = chats();
            rows.push(item("Archived", 5, "/project", SessionRailKind::Archived, false).session);
            for chat in &mut rows {
                chat.project = project.to_owned();
            }
            cx.simulate_resize(size(px(1400.), px(900.)));
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    setup(app, &rows, cx);
                    for chat in rows.iter().take(4) {
                        runtime.send_event(status(chat, RunStatus::Working));
                    }
                    app.drain_runtime(cx);
                    app.sessions.archived_expanded = true;
                    check(app, &[], &[4, 3, 2, 1], cx);
                })
            });
            let draw = |cx: &mut gpui::VisualTestContext| {
                cx.update(|_, cx| app.update(cx, |app, cx| app.drain_runtime(cx)));
                for _ in 0..2 {
                    cx.update(|window, cx| window.draw(cx).clear(cx));
                }
            };
            draw(cx);
            let working = cx.debug_bounds("working-panel").expect("Working header");
            let archive = cx.debug_bounds("archived-panel").expect("Archived header");
            assert!(
                cx.debug_bounds("session-pin-1")
                    .is_none_or(|last| last.bottom() > archive.top())
            );
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.switch_to_session_number(4, window, cx))
            });
            draw(cx);
            let last = cx
                .debug_bounds("session-pin-1")
                .expect("last running session");
            assert!(
                last.top() >= working.bottom() && last.bottom() <= archive.top(),
                "{last:?} {working:?} {archive:?}"
            );

            let row = super::super::session_row_height();
            let start = point(working.center().x, working.top() + px(2.));
            let end = start - point(px(0.), row * 2.);
            cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
            cx.simulate_mouse_move(end, Some(MouseButton::Left), Default::default());
            draw(cx);
            cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
            draw(cx);

            // The drag stops at four chats and leaves Archived in place.
            let resized = cx.debug_bounds("working-panel").unwrap();
            assert_eq!(resized.top(), working.top() - row);
            assert_eq!(cx.debug_bounds("archived-panel").unwrap(), archive);
            let saved = crate::app::persistence::open()
                .unwrap()
                .load_panel_layout()
                .unwrap()
                .unwrap();
            assert_eq!(
                saved.working_height,
                Some(f32::from(working.size.height + row * 4.))
            );
            assert_eq!(saved.archived_height, None);

            runtime.send_event(status(&rows[0], RunStatus::Done));
            draw(cx);
            assert_eq!(cx.debug_bounds("working-panel").unwrap(), working);
            runtime.send_event(status(&rows[0], RunStatus::Working));
            draw(cx);
            assert_eq!(cx.debug_bounds("working-panel").unwrap(), resized);
        },
    );
}

#[gpui::test]
fn catalog_updates_wait_for_workers_and_return_in_finish_order(cx: &mut gpui::TestAppContext) {
    let rows = chats();
    let mut worker = item("worker", 5, "/project", SessionRailKind::Project, true).session;
    worker.parent_app_session_id = Some(1);
    let mut other = rows[1].clone();
    other.is_running = true;
    with_sessions(
        "catalog_updates_wait_for_workers_and_return_in_finish_order",
        cx,
        &rows,
        |app, runtime, _, cx| {
            runtime.send_event(RuntimeEvent::SessionUpdated(worker.clone()));
            runtime.send_event(RuntimeEvent::SessionUpdated(other.clone()));
            app.drain_runtime(cx);
            check(app, &[4, 3], &[2, 1], cx);
            runtime.send_event(status(&rows[0], RunStatus::Done));
            app.drain_runtime(cx);
            check(app, &[4, 3], &[2, 1], cx);
            other.is_running = false;
            worker.is_running = false;
            runtime.send_event(RuntimeEvent::SessionUpdated(other));
            runtime.send_event(RuntimeEvent::SessionUpdated(worker));
            app.drain_runtime(cx);
            check(app, &[1, 2, 4, 3], &[], cx);
        },
    );
}
