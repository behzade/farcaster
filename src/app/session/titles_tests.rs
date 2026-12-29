use super::*;
use crate::{
    agents::Backend,
    runtime::{RuntimeEvent, TestRuntime},
};

fn row(harness: Backend, id: i64, title: &str) -> SessionSummary {
    SessionSummary::from_cached_for_harness(
        id.to_string(),
        harness,
        "/shared/session".into(),
        "/project".into(),
        title.into(),
        String::new(),
        String::new(),
        None,
        std::time::SystemTime::now(),
        1,
        Default::default(),
        false,
        false,
        String::new(),
    )
    .with_app_session_id(id)
}

fn rename(
    app: &mut FarcasterApp,
    runtime: &TestRuntime,
    row: &SessionSummary,
    title: &str,
    window: &mut Window,
    cx: &mut Context<FarcasterApp>,
) -> u64 {
    app.begin_session_title_edit(
        row.catalog_key(),
        app.sessions.rail_session(row).title,
        window,
        cx,
    );
    app.sessions.title_input.update(cx, |input, cx| {
        input.set_value(title.to_owned(), window, cx)
    });
    app.commit_session_title_edit(window, cx);
    while let Some(command) = runtime.try_recv_command() {
        if let RuntimeCommand::RenameSession(request) = command {
            assert_eq!(request.session.catalog_key(), row.catalog_key());
            assert_eq!(request.name, title);
            return request.sequence;
        }
    }
    panic!("missing rename request");
}

#[gpui::test]
fn rename_rejection_refresh_and_reverse_results_are_scoped(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::rename_rejection_refresh_and_reverse_results_are_scoped"
        ),
        cx,
        |cx, app, runtime, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let pi = row(Backend::Pi, 10, "Original");
                    let codex = row(Backend::Codex, 11, "Sibling");
                    let refresh = |generation| {
                        runtime.send_event(RuntimeEvent::Sessions {
                            generation,
                            sessions: vec![pi.clone(), codex.clone()],
                            all_sessions: vec![pi.clone(), codex.clone()],
                            activities: None,
                        })
                    };
                    refresh(app.sessions.generation + 1);
                    app.drain_runtime(cx);
                    let check = |app: &FarcasterApp, title: &str| {
                        for catalog in [&app.sessions.visible, &app.sessions.all] {
                            for (row, expected) in [(&pi, title), (&codex, "Sibling")] {
                                let stored = catalog.by_key(&row.catalog_key()).unwrap();
                                assert_eq!(app.sessions.rail_session(stored).title, expected);
                            }
                        }
                    };
                    let reject = |sequence| {
                        runtime.send_event(RuntimeEvent::SessionRenameResult {
                            key: pi.catalog_key(),
                            sequence,
                            result: Err("rename denied".into()),
                        })
                    };
                    let accept = |sequence, title| {
                        runtime.send_event(RuntimeEvent::SessionRenameResult {
                            key: pi.catalog_key(),
                            sequence,
                            result: Ok(Box::new(row(Backend::Pi, 10, title))),
                        })
                    };
                    let first = rename(app, runtime, &pi, "Rejected", window, cx);
                    check(app, "Rejected");
                    refresh(app.sessions.generation + 1);
                    app.drain_runtime(cx);
                    check(app, "Rejected");
                    reject(first);
                    app.drain_runtime(cx);
                    check(app, "Original");
                    assert_eq!(app.sessions.error.as_deref(), Some("rename denied"));
                    refresh(app.sessions.generation + 1);
                    app.drain_runtime(cx);
                    check(app, "Original");

                    let second = rename(app, runtime, &pi, "Older", window, cx);
                    let third = rename(app, runtime, &pi, "Newer", window, cx);
                    accept(third, "Newer");
                    reject(second);
                    app.drain_runtime(cx);
                    check(app, "Newer");
                    assert!(app.sessions.error.is_none());
                    let fourth = rename(app, runtime, &pi, "Latest", window, cx);
                    accept(second, "Older");
                    app.drain_runtime(cx);
                    check(app, "Latest");
                    reject(fourth);
                    app.drain_runtime(cx);
                    check(app, "Newer");
                    assert!(app.sessions.pending_titles.edits.is_empty());
                });
            });
        },
    );
}
