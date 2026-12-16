use super::switch_perf_tests::{SWITCH_POLL, SWITCH_TIMEOUT};
use crate::{
    agents::Backend,
    app::{FarcasterApp, project::trust},
    conversation::ConversationState,
    projects::TrustChoice,
    runtime::{RuntimeCommand, RuntimeEvent, RuntimeSnapshot, TestRuntime},
    sessions::SessionSummary,
    storage::{SessionRepository as _, TranscriptSession},
};
use gpui::{Bounds, Entity, Pixels, VisualTestContext};
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

fn messages(name: &str, count: usize) -> Vec<Value> {
    (0..count)
        .map(|i| json!({"role": if i % 2 == 0 {"user"} else {"assistant"}, "content":[{"type":"text", "text":format!("{name} message {i}")}]}))
        .collect()
}

fn store_chat(project: &Path, path: &Path, harness: Backend, history: &[Value]) {
    let repository = crate::app::persistence::shared().unwrap();
    assert!(
        repository
            .replace_transcript(
                TranscriptSession {
                    harness,
                    path,
                    project,
                    profile_id: None
                },
                0,
                history,
                &json!({}),
            )
            .unwrap()
    );
}

fn snapshot(row: &SessionSummary, messages: &[Value]) -> Arc<RuntimeSnapshot> {
    let mut conversation = ConversationState::default();
    conversation.replace_history(messages);
    Arc::new(RuntimeSnapshot {
        selected_session: Some(row.path.clone()),
        project: row.project.clone(),
        harness: Some(row.harness),
        conversation: Arc::new(conversation),
        document_ready: true,
        status: "Ready".into(),
        ..Default::default()
    })
}

fn click(cx: &mut VisualTestContext, app: &Entity<FarcasterApp>, row: &SessionSummary) {
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.select_rail_session(row.catalog_key(), window, cx)
        });
        window.draw(cx).clear(cx);
    });
}

fn assert_selected(app: &FarcasterApp, row: &SessionSummary) {
    assert_eq!(
        app.selected_rail_root().unwrap().catalog_key(),
        row.catalog_key()
    );
    assert_eq!(
        app.composer.sessions.current_buffer(),
        crate::sessions::session_buffer(row.harness, &row.path)
    );
}

fn wait_for_local_paint(
    cx: &mut VisualTestContext,
    app: &Entity<FarcasterApp>,
    text: &str,
    key: &'static str,
) -> Bounds<Pixels> {
    let deadline = Instant::now() + SWITCH_TIMEOUT;
    loop {
        cx.run_until_parked();
        let loaded = cx.update(|window, cx| {
            app.update(cx, |app, cx| app.drain_runtime(cx));
            window.draw(cx).clear(cx);
            let app = app.read(cx);
            let view = app.views.transcript.read(cx);
            view.local_display_items(app).is_some_and(|items| {
                assert!(app.awaiting_selection_snapshot());
                assert!(
                    items.iter().any(|item| item.text == text),
                    "wrong chat supplied local rows while awaiting {text}"
                );
                true
            })
        });
        if loaded && let Some(bounds) = cx.debug_bounds(key) {
            assert!(cx.debug_bounds("transcript-loading").is_none());
            return bounds;
        }
        assert!(
            Instant::now() < deadline,
            "no SQLite paint for {text} before route"
        );
        thread::sleep(SWITCH_POLL);
    }
}

fn with_saved_chat(
    name: &str,
    history: &[Value],
    cx: &mut gpui::TestAppContext,
    check: impl FnOnce(&mut VisualTestContext, &Entity<FarcasterApp>, &TestRuntime, SessionSummary),
) {
    crate::app::test_support::with_prepared_offline_app(
        name,
        cx,
        |project| {
            let project = project.canonicalize().unwrap();
            store_chat(&project, &project.join("saved"), Backend::Pi, history);
        },
        |cx, app, runtime, _| {
            let row = crate::app::persistence::open()
                .unwrap()
                .cached_sessions("")
                .unwrap()
                .into_iter()
                .find(|row| row.path.ends_with("saved"))
                .unwrap();
            trust::apply(&row.project, TrustChoice::TrustProject).unwrap();
            crate::agents::apply_project_trust(
                row.harness,
                &row.project,
                TrustChoice::TrustProject,
            )
            .unwrap();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    app.sessions.all = vec![row.clone()].into();
                    app.sessions.visible = vec![row.clone()].into();
                })
            });
            check(cx, app, runtime, row);
        },
    );
}

#[gpui::test]
fn uncacheable_selection_routes_with_its_stamp_and_hides_stale_rows(cx: &mut gpui::TestAppContext) {
    let mut history = messages("saved", 80);
    history[79]["content"][0]["text"] = json!("x".repeat(1024 * 1024 + 1));
    with_saved_chat(
        concat!(
            module_path!(),
            "::uncacheable_selection_routes_with_its_stamp_and_hides_stale_rows"
        ),
        &history,
        cx,
        |cx, app, runtime, row| {
            std::fs::write(&row.path, "{}").expect("backing file for remembered snapshot");
            super::remembered_transcript::remember(&snapshot(&row, &messages("stale", 2)));
            click(cx, app, &row);
            let deadline = Instant::now() + SWITCH_TIMEOUT;
            let request = 'wait: loop {
                cx.run_until_parked();
                while let Some(command) = runtime.try_recv_command() {
                    if let RuntimeCommand::SelectSession {
                        path,
                        display_stamp,
                        request,
                        ..
                    } = command
                    {
                        assert_eq!(path, row.path);
                        assert_eq!(
                            display_stamp.map(|s| s.session_id),
                            Some(row.app_session_id)
                        );
                        break 'wait request.expect("selection route");
                    }
                }
                assert!(Instant::now() < deadline, "selection never routed");
                thread::sleep(SWITCH_POLL);
            };
            runtime.send_event(RuntimeEvent::SelectionRouted(request));
            runtime.send_event(RuntimeEvent::Snapshot {
                generation: 1,
                snapshot: Arc::new(RuntimeSnapshot {
                    selected_session: Some(row.path.clone()),
                    project: row.project.clone(),
                    harness: Some(row.harness),
                    status: "Loading history".into(),
                    ..Default::default()
                }),
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.drain_runtime(cx));
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert!(app.awaiting_history_rows(cx));
                assert!(app.snapshot.conversation.items.is_empty());
                let view = app.views.transcript.read(cx);
                assert!(view.local_display_items(app).is_none());
            });
            #[cfg(debug_assertions)]
            assert!(cx.debug_bounds("transcript-loading").is_some());
        },
    );
}

#[gpui::test]
fn history_search_opens_the_second_identical_reply(cx: &mut gpui::TestAppContext) {
    let mut history = messages("saved", 60);
    history[3]["content"][0]["text"] = json!("A142 installed");
    history[13] = history[3].clone();
    with_saved_chat(
        concat!(
            module_path!(),
            "::history_search_opens_the_second_identical_reply"
        ),
        &history,
        cx,
        |cx, app, runtime, row| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.visible = Default::default();
                    app.navigation.search_focus.focus(window, cx);
                });
                window.draw(cx).clear(cx);
            });
            cx.simulate_keystrokes("a 1 4 2 enter");
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(250));
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.simulate_keystrokes("down enter");
            wait_for_local_paint(cx, app, "A142 installed", "transcript-row-59");
            let request = cx.update(|_, cx| {
                app.read(cx)
                    .lifecycle
                    .awaiting_switch_route
                    .expect("selection route")
            });
            runtime.send_event(RuntimeEvent::SelectionRouted(request));
            runtime.send_event(RuntimeEvent::Snapshot {
                generation: 1,
                snapshot: snapshot(&row, &history),
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.drain_runtime(cx));
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert!(app.navigation.picker.is_none());
                assert!(app.navigation.session_filter.is_empty());
                assert_eq!(
                    app.views
                        .transcript
                        .read(cx)
                        .list
                        .logical_scroll_top()
                        .item_ix,
                    13
                );
            });
        },
    );
}

#[gpui::test]
fn saved_selection_supersedes_unresolved_catalog_retry(cx: &mut gpui::TestAppContext) {
    with_saved_chat(
        concat!(
            module_path!(),
            "::saved_selection_supersedes_unresolved_catalog_retry"
        ),
        &messages("saved", 2),
        cx,
        |cx, app, runtime, saved| {
            let older = saved.project.join("older");
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.select_session(older.clone(), saved.project.clone(), window, cx);
                });
            });
            cx.run_until_parked();
            assert!(
                std::iter::from_fn(|| runtime.try_recv_command())
                    .any(|command| matches!(command, RuntimeCommand::RefreshSessions))
            );

            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.select_rail_session(saved.catalog_key(), window, cx);
                    assert!(app.lifecycle.opening_local.is_some());
                    app.sessions.all = Default::default();
                    app.sessions.visible = Default::default();
                    let mut target = saved.target();
                    target.path = older.clone();
                    app.runtime.session_targets.insert(older.clone(), target);
                });
            });
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_millis(101));
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert!(app.lifecycle.opening_local.is_none());
                assert!(app.lifecycle.pending_session_switch.is_none());
                assert!(app.sessions.error.is_none());
            });
            assert!(!std::iter::from_fn(|| runtime.try_recv_command())
                .any(|command| matches!(command, RuntimeCommand::SelectSession { path, .. } if path == older)));
        },
    );
}

#[gpui::test]
fn forking_cancels_a_staged_saved_selection(cx: &mut gpui::TestAppContext) {
    with_saved_chat(
        concat!(module_path!(), "::forking_cancels_a_staged_saved_selection"),
        &messages("saved", 2),
        cx,
        |cx, app, runtime, saved| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.select_rail_session(saved.catalog_key(), window, cx);
                    assert!(app.lifecycle.opening_local.is_some());
                    app.fork_session(saved.path.clone(), saved.project.clone(), window, cx);
                });
            });
            cx.run_until_parked();
            let mut forked = false;
            for command in std::iter::from_fn(|| runtime.try_recv_command()) {
                match command {
                    RuntimeCommand::ForkSession { path, .. } => {
                        assert_eq!(path, saved.path);
                        forked = true;
                    }
                    RuntimeCommand::SelectSession { .. } => {
                        panic!("older selection routed after fork")
                    }
                    _ => {}
                }
            }
            assert!(forked);
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert!(app.lifecycle.opening_local.is_none());
                assert!(app.lifecycle.pending_session_switch.is_none());
            });
        },
    );
}

#[gpui::test]
fn saved_chat_paints_before_routing_and_ignores_superseded_reads(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_prepared_offline_app(
        concat!(
            module_path!(),
            "::saved_chat_paints_before_routing_and_ignores_superseded_reads"
        ),
        cx,
        |project| {
            let project = project.canonicalize().unwrap();
            let shared = project.join("shared-locator");
            store_chat(&project, &shared, Backend::Pi, &messages("pi", 2));
            store_chat(&project, &shared, Backend::Codex, &messages("codex", 4));
            store_chat(
                &project,
                &project.join("third"),
                Backend::Pi,
                &messages("third", 6),
            );
        },
        |cx, app, runtime, project| {
            cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(900.)));
            let project = project.canonicalize().unwrap();
            trust::apply(&project, TrustChoice::TrustProject).unwrap();
            let rows = crate::app::persistence::open()
                .unwrap()
                .cached_sessions("")
                .unwrap();
            let pi = rows
                .iter()
                .find(|r| r.harness == Backend::Pi && r.path.ends_with("shared-locator"))
                .unwrap();
            let codex = rows.iter().find(|r| r.harness == Backend::Codex).unwrap();
            let third = rows.iter().find(|r| r.path.ends_with("third")).unwrap();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    app.sessions.all = rows.clone().into();
                    app.sessions.visible = rows.clone().into();
                })
            });
            assert!(rows.iter().all(|row| row.has_local_transcript));
            let draft_id = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.new_session(project.clone(), window, cx);
                    let draft_id = app.sessions.selected_draft.clone().unwrap();
                    app.select_rail_session(pi.catalog_key(), window, cx);
                    assert!(app.lifecycle.opening_local.is_some());
                    app.resume_draft(draft_id.clone(), project.clone(), window, cx);
                    assert!(app.lifecycle.opening_local.is_none());
                    draft_id
                })
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert_eq!(app.sessions.selected_draft.as_ref(), Some(&draft_id));
                assert!(
                    app.views
                        .transcript
                        .read(cx)
                        .local_display_items(app)
                        .is_none()
                );
            });
            click(cx, app, pi);
            let pi_bounds = wait_for_local_paint(cx, app, "pi message 1", "transcript-row-1");
            let old_route =
                cx.update(|_, cx| app.read(cx).lifecycle.awaiting_switch_route.unwrap());
            runtime.send_event(RuntimeEvent::SelectionRouted(old_route));
            runtime.send_event(RuntimeEvent::Snapshot {
                generation: 1,
                snapshot: snapshot(pi, &messages("pi", 2)),
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.drain_runtime(cx));
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert!(!app.awaiting_selection_snapshot());
                assert_selected(app, pi);
            });
            assert_eq!(cx.debug_bounds("transcript-row-1"), Some(pi_bounds));

            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.select_rail_session(codex.catalog_key(), window, cx);
                    app.select_rail_session(third.catalog_key(), window, cx);
                });
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert_selected(app, pi);
                assert_eq!(app.snapshot.conversation.items[1].text, "pi message 1");
            });
            assert_eq!(cx.debug_bounds("transcript-row-1"), Some(pi_bounds));
            assert!(cx.debug_bounds("transcript-loading").is_none());

            let bounds = wait_for_local_paint(cx, app, "third message 5", "transcript-row-5");
            let current_route = cx.update(|_, cx| {
                let app = app.read(cx);
                assert_selected(app, third);
                app.lifecycle.awaiting_switch_route.unwrap()
            });
            runtime.send_event(RuntimeEvent::SelectionRouted(old_route));
            for (row, name, count) in [(pi, "pi", 2), (codex, "codex", 4)] {
                runtime.send_event(RuntimeEvent::Snapshot {
                    generation: 1,
                    snapshot: snapshot(row, &messages(name, count)),
                });
                assert_eq!(
                    wait_for_local_paint(cx, app, "third message 5", "transcript-row-5"),
                    bounds
                );
            }
            runtime.send_event(RuntimeEvent::SelectionRouted(current_route));
            assert_eq!(
                wait_for_local_paint(cx, app, "third message 5", "transcript-row-5"),
                bounds
            );
            std::fs::write(&third.path, "{}").unwrap();
            super::remembered_transcript::remember(&snapshot(third, &messages("old", 1)));
            let loading = Arc::new(RuntimeSnapshot {
                selected_session: Some(third.path.clone()),
                project: project.clone(),
                harness: Some(third.harness),
                status: "Loading history".into(),
                ..Default::default()
            });
            assert_eq!(
                super::remembered_transcript::stand_in(loading.clone())
                    .conversation
                    .items[0]
                    .text,
                "old message 0"
            );
            runtime.send_event(RuntimeEvent::Snapshot {
                generation: 2,
                snapshot: loading,
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.drain_runtime(cx));
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert_eq!(
                    app.views
                        .transcript
                        .read(cx)
                        .local_display_items(app)
                        .unwrap()[5]
                        .text,
                    "third message 5"
                );
            });
            assert_eq!(cx.debug_bounds("transcript-row-5"), Some(bounds));
            assert!(cx.debug_bounds("transcript-loading").is_none());
            runtime.send_event(RuntimeEvent::Snapshot {
                generation: 2,
                snapshot: snapshot(third, &messages("third", 6)),
            });
            for _ in 0..4 {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| app.drain_runtime(cx));
                    window.draw(cx).clear(cx);
                    let app = app.read(cx);
                    assert!(!app.awaiting_selection_snapshot());
                    assert_eq!(app.snapshot.conversation.items[5].text, "third message 5");
                });
                assert_eq!(cx.debug_bounds("transcript-row-5"), Some(bounds));
            }

            click(cx, app, codex);
            wait_for_local_paint(cx, app, "codex message 3", "transcript-row-3");
            let rejected = cx.update(|_, cx| app.read(cx).lifecycle.awaiting_switch_route.unwrap());
            runtime.send_event(RuntimeEvent::SelectionRejected(rejected));
            cx.update(|_, cx| app.update(cx, |app, cx| app.drain_runtime(cx)));
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert!(!app.awaiting_selection_snapshot());
                assert_eq!(app.snapshot.conversation.items[5].text, "third message 5");
                assert!(
                    app.views
                        .transcript
                        .read(cx)
                        .local_display_items(app)
                        .is_none()
                );
            });
            assert_eq!(cx.debug_bounds("transcript-row-5"), Some(bounds));
        },
    );
}

#[gpui::test]
fn short_saved_suffix_paints_before_route_and_stays_at_its_final_position(
    cx: &mut gpui::TestAppContext,
) {
    check_saved_suffix_fit(
        cx,
        concat!(
            module_path!(),
            "::short_saved_suffix_paints_before_route_and_stays_at_its_final_position"
        ),
        6000.,
        false,
    );
}

#[gpui::test]
fn wrapped_saved_suffix_paints_without_reading_the_full_document(cx: &mut gpui::TestAppContext) {
    check_saved_suffix_fit(
        cx,
        concat!(
            module_path!(),
            "::wrapped_saved_suffix_paints_without_reading_the_full_document"
        ),
        2000.,
        true,
    );
}

fn check_saved_suffix_fit(
    cx: &mut gpui::TestAppContext,
    test_name: &'static str,
    height: f32,
    wrapped: bool,
) {
    let mut document = messages("tall", 84);
    if wrapped {
        document[83]["content"][0]["text"] = "Wrapped reply text ".repeat(750).into();
    }
    with_saved_chat(test_name, &document, cx, |cx, app, runtime, row| {
        cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(height)));
        click(cx, app, &row);
        let text = document[83]["content"][0]["text"]
            .as_str()
            .expect("reply text");
        let deadline = Instant::now() + SWITCH_TIMEOUT;
        let route = loop {
            cx.run_until_parked();
            let route = cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                let view = app.views.transcript.read(cx);
                let items = view.local_display_items(app)?;
                assert!(app.awaiting_selection_snapshot());
                assert!(items.len() < document.len());
                assert_eq!(items.last().expect("visible reply").text, text);
                if !wrapped {
                    assert_eq!(view.local_display_row_count(app), 64);
                }
                app.lifecycle.awaiting_switch_route
            });
            assert!(cx.debug_bounds("transcript-loading").is_none());
            if let Some(route) = route {
                break route;
            }
            assert!(Instant::now() < deadline, "no saved paint before routing");
            thread::sleep(SWITCH_POLL);
        };
        if wrapped {
            return;
        }

        let last = cx
            .debug_bounds("transcript-row-63")
            .expect("last visible row");
        let gap = cx
            .debug_bounds("transcript-older-loading")
            .expect("older messages indicator");
        assert!(gap.bottom() <= last.top());
        runtime.send_event(RuntimeEvent::SelectionRouted(route));
        let mut partial = snapshot(&row, &document[20..]);
        Arc::make_mut(&mut partial).saved_history =
            Some(crate::runtime::SavedHistory::RefreshingPartial);
        runtime.send_event(RuntimeEvent::Snapshot {
            generation: 2,
            snapshot: partial,
        });
        let draw = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.drain_runtime(cx));
                window.draw(cx).clear(cx);
            })
        };
        draw(cx);
        assert_eq!(cx.debug_bounds("transcript-row-63"), Some(last));
        assert_eq!(cx.debug_bounds("transcript-older-loading"), Some(gap));
        runtime.send_event(RuntimeEvent::Snapshot {
            generation: 2,
            snapshot: snapshot(&row, &document),
        });
        for _ in 0..4 {
            draw(cx);
            assert_eq!(cx.debug_bounds("transcript-row-83"), Some(last));
            assert!(cx.debug_bounds("transcript-older-loading").is_none());
        }
    });
}
