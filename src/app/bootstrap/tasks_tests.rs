use super::*;
use futures::{executor::block_on, future};

#[test]
fn idle_tick_checks_for_notices_after_project_switch() {
    let (_send, updates) = async_channel::bounded(1);
    let mut refresh = NoticeRefresh { active: false };

    assert!(block_on(wait_for_notice_refresh(
        &updates,
        future::ready(()),
    )));
    assert!(!refresh.update(false));

    assert!(block_on(wait_for_notice_refresh(
        &updates,
        future::ready(()),
    )));
    assert!(refresh.update(true));
}

#[test]
fn final_expiry_redraws_once_then_empty_ticks_do_not() {
    let mut refresh = NoticeRefresh { active: true };

    assert!(refresh.update(true));
    assert!(refresh.update(false));
    assert!(!refresh.update(false));
}

#[test]
fn posted_notice_wakes_refresh_before_timer() {
    let (send, updates) = async_channel::bounded(1);
    send.try_send(()).expect("post wakes notice refresh");

    assert!(block_on(wait_for_notice_refresh(
        &updates,
        future::pending()
    )));
}

#[test]
fn closed_notice_updates_stop_refresh() {
    let (send, updates) = async_channel::bounded(1);
    drop(send);

    assert!(!block_on(wait_for_notice_refresh(
        &updates,
        future::pending(),
    )));
}

#[gpui::test]
fn a_single_wake_drains_multiple_batches_in_order(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::a_single_wake_drains_multiple_batches_in_order"
        ),
        cx,
        |cx, app, events, project| {
            let first = project.join("a");
            let second = project.join("b");
            let third = project.join("c");
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.lifecycle._event_task = spawn_runtime_events(
                        &app.runtime,
                        window.window_handle(),
                        Duration::ZERO,
                        cx,
                    );
                    for (path, id) in [(&first, "1"), (&second, "2"), (&third, "3"), (&second, "4")]
                    {
                        events.send_event(RuntimeEvent::SessionTarget(SessionTarget {
                            path: path.clone(),
                            harness: Backend::Codex,
                            id: id.into(),
                        }));
                    }
                    // A zero budget still finishes one event. Leave the other
                    // three to the foreground task with only one pending wake.
                    assert!(app.drain_runtime_batch(Duration::ZERO, cx));
                    assert_eq!(app.runtime.session_targets[&first].id, "1");
                    assert!(!app.runtime.session_targets.contains_key(&second));
                });
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let targets = &app.read(cx).runtime.session_targets;
                assert_eq!(targets[&second].id, "4");
                assert_eq!(targets[&third].id, "3");
            });
        },
    );
}
