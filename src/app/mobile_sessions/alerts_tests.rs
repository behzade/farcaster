use super::*;
use crate::app::mobile_sessions::tests::chat;
use futures::FutureExt;

#[gpui::test]
fn paired_alerts_follow_desktop_focus_and_keep_unresolved_questions(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::paired_alerts_follow_desktop_focus_and_keep_unresolved_questions"
        ),
        cx,
        |cx, app, runtime, project| {
            let project = project.canonicalize().unwrap();
            let other = chat(&project, 41, false);
            let chat = chat(&project, 42, false);
            let target = (chat.path.clone(), project.clone());
            let watch = |cx: &mut gpui::VisualTestContext, revision| {
                cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        app.drain_runtime(cx);
                        app.prepare_mobile_request(
                            DeviceKey::generate().public(),
                            Request::alerts(revision),
                            cx,
                        )
                    })
                })
            };
            let alerts = |work: Work| match work.finish().now_or_never() {
                Some(Response::Alerts { revision, items }) => (revision, items),
                _ => panic!("expected immediate alert snapshot"),
            };
            cx.update(|window, cx| {
                window.activate_window();
                app.update(cx, |app, _| {
                    app.sessions.selected_draft = None;
                    let snapshot = Arc::make_mut(&mut app.snapshot);
                    snapshot.project = project;
                    snapshot.selected_session = Some(other.path.clone());
                    app.sessions.all = vec![other, chat].into();
                });
            });
            let (revision, items) = alerts(watch(cx, None));
            assert!(items.is_empty());
            let waiting = watch(cx, Some(revision));
            let emit = |kind, body: &str| {
                runtime.send_event(crate::runtime::RuntimeEvent::SystemNotification {
                    kind,
                    title: "Test".into(),
                    body: body.into(),
                    target: Some(target.clone()),
                })
            };
            let prompt = "Allow `rm *.tmp` in [build](out)?";
            emit(NotificationKind::Question(1), prompt);
            cx.update(|_, cx| app.update(cx, |app, cx| app.drain_runtime(cx)));
            let (_, pending) = alerts(waiting);
            assert_eq!(pending.len(), 1);
            let question = &pending[0];
            assert_eq!(question.kind, AlertKind::Question);
            assert_eq!(question.session, 42);
            assert_eq!(question.title, "Thread 42");
            assert_eq!(question.preview.as_deref(), Some(prompt));

            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    Arc::make_mut(&mut app.snapshot).selected_session = Some(target.0.clone());
                });
            });
            cx.deactivate_window();
            emit(
                NotificationKind::Completed,
                "**Fixed** [login](/src/login.rs).\n\nTests passed.",
            );
            let (_, items) = alerts(watch(cx, None));
            assert_eq!(items[0], *question);
            assert_eq!(items[1].kind, AlertKind::Completed);
            assert_eq!(
                items[1].preview.as_deref(),
                Some("Fixed login. Tests passed.")
            );

            cx.update(|window, _| window.activate_window());
            emit(NotificationKind::Input(2), "Select model");
            emit(NotificationKind::Failed, "Timed out");
            assert_eq!(alerts(watch(cx, None)).1, pending);

            runtime.send_event(crate::runtime::RuntimeEvent::SessionInputResolved(1));
            assert!(alerts(watch(cx, None)).1.is_empty());
        },
    );
}

#[test]
fn alerts_wait_for_a_unique_live_root_and_expire_old_results() {
    let project = Path::new("/project");
    let chat = chat(project, 2, false);
    let target = (chat.path.clone(), project.to_owned());
    let mut state = SessionAlerts::default();
    state.record(&target, NotificationKind::Failed, false, "Timed out");
    state.refresh(&SessionCatalog::default());
    assert!(state.current.borrow().1.is_empty());
    let mut archive = chat.clone();
    archive.archived = true;
    state.refresh(&vec![archive].into());
    assert!(state.current.borrow().1.is_empty());
    let mut other = chat.clone();
    other.app_session_id = 3;
    state.refresh(&vec![chat.clone(), other].into());
    assert!(state.current.borrow().1.is_empty());
    let live = vec![chat].into();
    state.refresh(&live);
    assert_eq!(state.current.borrow().1[0].kind, AlertKind::Failed);
    state.entries[0].created -= RESULT_LIFETIME;
    state.refresh(&live);
    assert!(state.current.borrow().1.is_empty());
}
