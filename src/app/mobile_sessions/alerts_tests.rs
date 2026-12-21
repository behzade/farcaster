use super::*;
use crate::app::mobile_sessions::tests::chat;
use futures::executor::block_on;

#[gpui::test]
fn paired_alerts_wake_for_questions_and_keep_them_until_resolved(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::paired_alerts_wake_for_questions_and_keep_them_until_resolved"
        ),
        cx,
        |cx, app, runtime, project| {
            let project = project.canonicalize().unwrap();
            let chat = chat(&project, 42, false);
            let target = (chat.path.clone(), project.clone());
            let watch = |cx: &mut gpui::VisualTestContext, revision| {
                cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        app.drain_runtime(cx);
                        app.prepare_mobile_request(
                            DeviceKey::generate().public(),
                            Request::Alerts { revision },
                            cx,
                        )
                    })
                })
            };
            cx.update(|window, cx| {
                window.activate_window();
                app.update(cx, |app, _| {
                    app.sessions.all = vec![chat].into();
                    let snapshot = Arc::make_mut(&mut app.snapshot);
                    snapshot.project = project;
                    snapshot.selected_session = Some(target.0.clone());
                });
            });
            let Response::Alerts { revision, items } = block_on(watch(cx, None).finish()) else {
                panic!("expected initial snapshot")
            };
            assert!(items.is_empty());
            let waiting = watch(cx, Some(revision));
            let emit = |kind| {
                runtime.send_event(crate::runtime::RuntimeEvent::SystemNotification {
                    kind,
                    title: "Test".into(),
                    body: "private details".into(),
                    target: Some(target.clone()),
                })
            };
            emit(NotificationKind::Question(1));
            cx.update(|_, cx| app.update(cx, |app, cx| app.drain_runtime(cx)));
            let Response::Alerts { items, .. } = block_on(waiting.finish()) else {
                panic!("question did not wake the paired device")
            };
            assert_eq!(items.len(), 1);
            let question = &items[0];
            assert_eq!(question.kind, AlertKind::Question);
            assert_eq!(question.session, 42);
            assert_eq!(question.title, "Thread 42");
            emit(NotificationKind::Completed);
            let Response::Alerts { items, .. } = block_on(watch(cx, None).finish()) else {
                panic!()
            };
            assert_eq!(items[0], *question);
            assert_eq!(items[1].kind, AlertKind::Completed);
            runtime.send_event(crate::runtime::RuntimeEvent::SessionInputResolved(1));
            let Response::Alerts {
                items: remaining, ..
            } = block_on(watch(cx, None).finish())
            else {
                panic!()
            };
            assert_eq!(remaining, items[1..]);
        },
    );
}

#[test]
fn alerts_wait_for_a_unique_live_root_and_expire_old_results() {
    let project = Path::new("/project");
    let chat = chat(project, 2, false);
    let target = (chat.path.clone(), project.to_owned());
    let mut state = SessionAlerts::default();
    state.record(&target, NotificationKind::Failed);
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
