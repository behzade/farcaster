use super::*;

#[gpui::test]
fn session_filter_is_local_and_survives_late_refresh(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::session_filter_is_local_and_survives_late_refresh"
        ),
        cx,
        |cx, app, runtime, project| {
            let row = |id: &str, parent: Option<&str>| {
                SessionSummary::from_cached(
                    id.into(),
                    project.join(id),
                    project.into(),
                    id.into(),
                    String::new(),
                    String::new(),
                    parent.map(str::to_owned),
                    std::time::SystemTime::now(),
                    0,
                    Default::default(),
                    false,
                    false,
                    id.into(),
                )
            };
            let rows = vec![
                row("root", None),
                row("child", Some("root")),
                row("other", None),
            ];
            let revision = cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    app.sessions.visible = rows.clone().into();
                    app.sessions.all = rows.clone().into();
                    app.sessions.writer.revision()
                })
            });
            while runtime.try_recv_command().is_some() {}
            for (query, expected) in [("other", 1), ("  CHiLD ", 2)] {
                cx.update(|window, cx| {
                    app.read(cx)
                        .navigation
                        .search
                        .clone()
                        .update(cx, |input, cx| {
                            input.set_value(query, window, cx);
                            cx.emit(gpui_component::input::InputEvent::Change);
                        });
                });
                cx.run_until_parked();
                cx.update(|_, cx| {
                    let app = app.read(cx);
                    assert_eq!(app.sessions.visible.len(), expected);
                    assert_eq!(app.sessions.writer.revision(), revision);
                    assert_eq!(app.sessions.all.len(), 3);
                });
                assert!(runtime.try_recv_command().is_none());
            }
            let mut refreshed = rows.clone();
            refreshed.push(row("child-new", None));
            runtime.send_event(RuntimeEvent::Sessions {
                generation: 42,
                sessions: vec![rows[2].clone()],
                all_sessions: refreshed,
                activities: None,
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.drain_runtime(cx);
                    assert_eq!(app.navigation.session_filter, "child");
                    assert_eq!(
                        app.sessions
                            .visible
                            .iter()
                            .map(|row| row.id.as_str())
                            .collect::<Vec<_>>(),
                        ["root", "child", "child-new"]
                    );
                    app.clear_session_filter(window, cx);
                    assert_eq!(app.sessions.visible.len(), 4);
                    runtime.send_event(RuntimeEvent::Sessions {
                        generation: 43,
                        sessions: vec![rows[2].clone()],
                        all_sessions: rows.clone(),
                        activities: None,
                    });
                    app.drain_runtime(cx);
                    assert_eq!(app.sessions.visible.len(), rows.len());
                    assert!(app.navigation.session_filter.is_empty());
                })
            });
        },
    );
}
