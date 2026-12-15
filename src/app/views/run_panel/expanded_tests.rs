use gpui::{ParentElement as _, Styled as _};
use std::sync::Arc;

struct PanelHarness(gpui::Entity<crate::app::RunPanelView>, gpui::Pixels);
impl gpui::Render for PanelHarness {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
            .w(self.1)
            .h(gpui::px(800.0))
            .child(self.0.clone())
    }
}

use crate::{app::FarcasterApp, sessions::SessionSummary};

fn draw(cx: &mut gpui::VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn check_run_cards(cx: &mut gpui::VisualTestContext) {
    let advance = |cx: &mut gpui::VisualTestContext, ms| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(ms));
        draw(cx);
    };
    let click = |cx: &mut gpui::VisualTestContext, point| {
        cx.simulate_click(point, Default::default());
        draw(cx);
    };
    cx.simulate_resize(gpui::size(gpui::px(1240.), gpui::px(820.)));
    draw(cx);
    let chat = cx.debug_bounds("run-chat-area").unwrap();
    let composer = cx.debug_bounds("composer-frame").unwrap();
    let workspace = cx.debug_bounds("workspace-bar").unwrap();
    let controls = cx.debug_bounds("run-controls").unwrap();
    let agents = cx.debug_bounds("run-control-Agents").unwrap().center();
    let changes = cx.debug_bounds("run-control-Changes").unwrap().center();
    let jobs = cx
        .debug_bounds("run-control-Background activity")
        .unwrap()
        .center();
    assert_eq!(workspace.top(), gpui::px(0.));
    assert_eq!(workspace.size.height, crate::app::ui::grid::header_height());
    let sessions = cx.debug_bounds("sessions-card").unwrap();
    assert_eq!(sessions.top(), controls.top());
    assert!(
        cx.debug_bounds("session-heading").unwrap().bottom()
            <= cx.debug_bounds("session-search-header").unwrap().top()
    );
    assert!(controls.top() > workspace.bottom());

    // A delayed preview stays open while moving from its control to the card.
    cx.simulate_mouse_move(agents, None, Default::default());
    advance(cx, 250);
    assert!(cx.debug_bounds("run-card-Agents").is_none());
    advance(cx, 250);
    let card = cx.debug_bounds("run-card-Agents").unwrap();
    assert!(card.top() > controls.bottom());
    assert!((card.center().x - controls.center().x).abs() <= gpui::px(1.));
    assert!(chat.right() <= card.left());
    assert_eq!(cx.debug_bounds("run-chat-area"), Some(chat));
    cx.simulate_mouse_move(card.center(), None, Default::default());
    advance(cx, 300);
    assert_eq!(cx.debug_bounds("run-card-Agents"), Some(card));
    cx.simulate_mouse_move(chat.center(), None, Default::default());
    advance(cx, 300);
    assert!(cx.debug_bounds("run-card-Agents").is_none());

    // Closing a card suppresses hover until the pointer leaves the control.
    cx.simulate_mouse_move(agents, None, Default::default());
    click(cx, agents);
    click(cx, agents);
    advance(cx, 600);
    assert!(cx.debug_bounds("run-card-Agents").is_none());
    cx.simulate_mouse_move(chat.center(), None, Default::default());
    cx.simulate_mouse_move(agents, None, Default::default());
    advance(cx, 600);
    assert_eq!(cx.debug_bounds("run-card-Agents"), Some(card));
    click(cx, agents);
    cx.simulate_mouse_move(changes, None, Default::default());
    advance(cx, 600);
    assert!(cx.debug_bounds("run-card-Changes").is_some());
    cx.simulate_keystrokes("escape");
    draw(cx);
    assert!(cx.debug_bounds("run-card-Changes").is_none());
    assert_eq!(cx.debug_bounds("run-card-Agents"), Some(card));

    // Cards follow the control order, independent of click order.
    click(cx, changes);
    click(cx, jobs);
    let activity = cx.debug_bounds("run-card-Background activity").unwrap();
    let files = cx.debug_bounds("run-card-Changes").unwrap();
    assert!(activity.top() > cx.debug_bounds("run-card-Agents").unwrap().bottom());
    assert!(files.top() > activity.bottom());
    assert!(files.bottom() <= chat.bottom());
    assert_eq!(cx.debug_bounds("run-chat-area"), Some(chat));
    assert_eq!(cx.debug_bounds("composer-frame"), Some(composer));
    click(cx, jobs);
    click(cx, chat.center());
    assert!(cx.debug_bounds("run-card-Background activity").is_none());
    assert!(cx.debug_bounds("run-card-Changes").is_some());
    assert!(cx.debug_bounds("run-card-Agents").is_some());
    click(cx, agents);
    click(cx, changes);
    assert_eq!(cx.debug_bounds("run-chat-area"), Some(chat));
    assert_eq!(cx.debug_bounds("composer-frame"), Some(composer));
}

#[gpui::test]
fn expanded_workers_keep_the_main_row_and_restore_sections_on_navigation(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::expanded_workers_keep_the_main_row_and_restore_sections_on_navigation"
        ),
        cx,
        |cx, app, _, project| {
            let project_path = project.canonicalize().unwrap();
            let project = project_path.as_path();
            crate::app::project::trust::apply(project, crate::projects::TrustChoice::TrustProject)
                .unwrap();
            assert!(
                std::process::Command::new("git")
                    .args(["init", "-q"])
                    .current_dir(project)
                    .status()
                    .unwrap()
                    .success()
            );
            let root = project.join("root.jsonl");
            let sessions = [
                ("root", None),
                ("other", None),
                ("a", Some("root")),
                ("b", Some("root")),
                ("c", Some("root")),
                ("d", Some("root")),
            ]
            .map(|(id, parent)| {
                SessionSummary::from_cached(
                    id.into(),
                    project.join(format!("{id}.jsonl")),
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
                    String::new(),
                )
            });
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    for session in &sessions {
                        std::fs::write(&session.path, "{}").unwrap();
                        app.activity
                            .row_focus
                            .insert(session.activity_key(), cx.focus_handle());
                    }
                    app.project.path = project.into();
                    app.project.repository.project = project.into();
                    Arc::make_mut(&mut app.snapshot).project = project.into();
                    app.sessions.all = sessions.to_vec().into();
                    app.sessions.visible = sessions.to_vec().into();
                    app.cancel_pending_session_switch();
                    app.sessions.selected_draft = None;
                    Arc::make_mut(&mut app.snapshot).selected_session = Some(root.clone());
                    app.activity.background_jobs = vec![
                        crate::protocol::BackgroundJob {
                            name: "Background job".into(),
                            command: "test".into(),
                            state: crate::protocol::BackgroundJobState::Running,
                            exit_code: None,
                        };
                        12
                    ];
                    app.project.repository.backend =
                        crate::repository::RepositoryBackend::discover(
                            project,
                            crate::repository::BackendPreference::Git,
                        )
                        .unwrap();
                    app.views.run_panel.update(cx, |_, cx| cx.notify());
                    cx.notify();
                })
            });
            check_run_cards(cx);
            cx.update(|window, cx| {
                let panel = app.read(cx).views.run_panel.clone();
                window.replace_root(cx, |_, _| PanelHarness(panel, gpui::px(332.0)));
            });
            draw(cx);
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert_eq!(app.snapshot.selected_session.as_ref(), Some(&root));
                assert!(app.sessions.all.root_for_path(Some(&root)).is_some());
            });
            let main_before = cx.debug_bounds("run-panel-main-agent").unwrap();
            let heading_before = cx.debug_bounds("run-panel-main-heading").unwrap();
            assert_eq!(heading_before.top(), crate::app::ui::grid::header_height());
            assert_eq!(
                heading_before.size.height,
                crate::app::ui::grid::header_height()
            );
            assert_eq!(main_before.center().y, heading_before.center().y);
            assert!(main_before.size.width < heading_before.size.width / 2.0);
            let recent_selectors: Vec<_> = ["b", "c", "d"]
                .map(|id| {
                    Box::leak(
                        format!(
                            "agent-card-{}",
                            crate::agent_activity::agent_activity_key(
                                &project.join(format!("{id}.jsonl"))
                            )
                        )
                        .into_boxed_str(),
                    ) as &'static str
                })
                .into();
            let recent_before: Vec<_> = recent_selectors
                .iter()
                .map(|selector| cx.debug_bounds(selector).unwrap())
                .collect();
            cx.simulate_click(recent_before[0].center(), Default::default());
            draw(cx);
            cx.update(|window, cx| {
                assert_eq!(
                    app.read(cx)
                        .lifecycle
                        .pending_session_switch
                        .as_ref()
                        .map(|(path, _)| path.as_path()),
                    Some(project.join("b.jsonl").as_path())
                );
                window.simulate_next_frame(cx);
                let panel = app.read(cx).views.run_panel.clone();
                panel.update(cx, |_, cx| cx.notify());
            });
            draw(cx);
            assert_eq!(
                cx.debug_bounds(recent_selectors[0]).unwrap(),
                recent_before[0],
                "clicking a worker in the collapsed list must keep the row in place"
            );
            assert!(cx.debug_bounds("run-panel-repository").is_some());
            let show = cx.debug_bounds("show-more-workers").unwrap();
            cx.simulate_click(show.center(), Default::default());
            draw(cx);
            assert_eq!(
                cx.debug_bounds("run-panel-main-agent").unwrap(),
                main_before
            );
            assert_eq!(
                recent_selectors
                    .iter()
                    .map(|selector| cx.debug_bounds(selector).unwrap())
                    .collect::<Vec<_>>(),
                recent_before,
                "expansion must keep recent worker rows in place"
            );
            assert!(cx.debug_bounds("show-more-workers").is_none());
            assert!(cx.debug_bounds("run-panel-plan").is_none());
            assert!(cx.debug_bounds("run-panel-repository").is_none());
            cx.simulate_click(main_before.center(), Default::default());
            draw(cx);
            assert!(cx.debug_bounds("run-panel-repository").is_some());
            let show = cx.debug_bounds("show-more-workers").unwrap();
            cx.simulate_click(show.center(), Default::default());
            draw(cx);
            cx.update(|_, cx| {
                assert!(
                    app.read(cx)
                        .views
                        .run_panel
                        .read(cx)
                        .workers_expanded_for(&sessions[0].catalog_key())
                )
            });
            let child_selector = Box::leak(
                format!("agent-card-{}", project.join("a.jsonl").display()).into_boxed_str(),
            );
            let child = cx
                .debug_bounds(child_selector)
                .expect("oldest worker visible");
            cx.simulate_click(child.center(), Default::default());
            draw(cx);
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx)
                        .lifecycle
                        .pending_session_switch
                        .as_ref()
                        .map(|(path, _)| path),
                    Some(&project.join("a.jsonl"))
                );
                assert!(
                    app.read(cx)
                        .views
                        .run_panel
                        .read(cx)
                        .workers_expanded_for(&sessions[0].catalog_key())
                )
            });
            let main = cx.debug_bounds("run-panel-main-agent").unwrap();
            cx.simulate_click(main.center(), Default::default());
            draw(cx);
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx)
                        .lifecycle
                        .pending_session_switch
                        .as_ref()
                        .map(|(path, _)| path),
                    Some(&root)
                );
                assert!(
                    !app.read(cx)
                        .views
                        .run_panel
                        .read(cx)
                        .workers_expanded_for(&sessions[0].catalog_key())
                )
            });
            assert!(cx.debug_bounds("run-panel-repository").is_some());
            assert!(cx.debug_bounds("show-more-workers").is_some());

            for draft in [false, true] {
                cx.update(|_, cx| {
                    app.update(cx, |app: &mut FarcasterApp, cx| {
                        app.cancel_pending_session_switch();
                        app.sessions.selected_draft = None;
                        Arc::make_mut(&mut app.snapshot).selected_session = Some(root.clone());
                        app.views.run_panel.update(cx, |_, cx| cx.notify());
                    })
                });
                draw(cx);
                let show = cx.debug_bounds("show-more-workers").unwrap();
                cx.simulate_click(show.center(), Default::default());
                draw(cx);
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        if draft {
                            app.sessions.selected_draft = Some("new-draft".into());
                            app.views.run_panel.update(cx, |_, cx| cx.notify());
                        } else {
                            app.select_rail_session(sessions[1].catalog_key(), window, cx);
                            assert_eq!(
                                app.sidebar_worker_root().unwrap().catalog_key(),
                                sessions[1].catalog_key()
                            );
                        }
                    })
                });
                draw(cx);
                cx.update(|_, cx| {
                    assert!(
                        !app.read(cx)
                            .views
                            .run_panel
                            .read(cx)
                            .workers_expanded_for(&sessions[0].catalog_key())
                    )
                });
                assert!(cx.debug_bounds("run-panel-repository").is_some());
                if draft {
                    assert!(cx.debug_bounds("show-more-workers").is_none());
                }
            }
        },
    );
}

#[gpui::test]
fn expanded_workers_build_only_visible_cards_and_reveal_selection(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::expanded_workers_build_only_visible_cards_and_reveal_selection"
        ),
        cx,
        |cx, app, runtime, project| {
            let project_path = project.canonicalize().unwrap();
            let project = project_path.as_path();
            crate::app::project::trust::apply(project, crate::projects::TrustChoice::TrustProject)
                .unwrap();
            let root = project.join("root.jsonl");
            let oldest = project.join("worker-0000.jsonl");
            let clicked = project.join("worker-0487.jsonl");
            let sessions: Vec<_> = std::iter::once(("root".to_owned(), None, 0))
                .chain((0..500).map(|i| (format!("worker-{i:04}"), Some("root".to_owned()), i)))
                .map(|(id, parent, age)| {
                    SessionSummary::from_cached(
                        id.clone(),
                        project.join(format!("{id}.jsonl")),
                        project.into(),
                        id,
                        String::new(),
                        String::new(),
                        parent,
                        std::time::UNIX_EPOCH + std::time::Duration::from_secs(age),
                        0,
                        Default::default(),
                        false,
                        false,
                        String::new(),
                    )
                })
                .collect();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    for session in &sessions {
                        app.activity
                            .row_focus
                            .insert(session.activity_key(), cx.focus_handle());
                    }
                    std::fs::write(&oldest, "{}").unwrap();
                    std::fs::write(&clicked, "{}").unwrap();
                    app.sessions.visible = sessions.clone().into();
                    app.sessions.all = sessions.into();
                    app.cancel_pending_session_switch();
                    app.sessions.selected_draft = None;
                    Arc::make_mut(&mut app.snapshot).selected_session = Some(root.clone());
                    app.views.run_panel.update(cx, |_, cx| cx.notify());
                });
                let panel = app.read(cx).views.run_panel.clone();
                window.replace_root(cx, |_, _| PanelHarness(panel, gpui::px(332.0)));
            });
            let draw = |cx: &mut gpui::VisualTestContext| {
                super::agents::CARD_BUILDS.with(|count| count.set(0));
                cx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                });
                let built = super::agents::CARD_BUILDS.with(|count| count.get());
                assert!(
                    built < 60,
                    "built {built} cards for a viewport of 500 workers"
                );
            };
            draw(cx);
            let show = cx.debug_bounds("show-more-workers").unwrap();
            super::agents::CARD_BUILDS.with(|count| count.set(0));
            cx.simulate_click(show.center(), Default::default());
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            let built = super::agents::CARD_BUILDS.with(|count| count.get());
            assert!(built > 0 && built < 150, "expanding built {built} cards");
            assert!(cx.debug_bounds("show-more-workers").is_none());
            assert!(cx.debug_bounds("run-panel-main-agent").is_some());
            let oldest_selector = Box::leak(
                format!(
                    "agent-card-{}",
                    crate::agent_activity::agent_activity_key(&oldest)
                )
                .into_boxed_str(),
            );
            assert!(cx.debug_bounds(oldest_selector).is_none());

            let distance_selector = Box::leak(
                format!(
                    "agent-card-{}",
                    crate::agent_activity::agent_activity_key(&clicked)
                )
                .into_boxed_str(),
            );
            let before_scroll = cx.debug_bounds(distance_selector).unwrap();
            super::worker_list::PREPARATIONS.with(|count| count.set(0));
            super::agents::CARD_BUILDS.with(|count| count.set(0));
            let pointer = gpui::point(gpui::px(150.0), gpui::px(200.0));
            cx.simulate_event(gpui::ScrollEvent {
                position: pointer,
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-600.0))),
                modifiers: Default::default(),
                touch_phase: gpui::TouchPhase::Moved,
                source: gpui::ScrollSource::Pointer,
            });
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            let built = super::agents::CARD_BUILDS.with(|count| count.get());
            assert!(built < 100, "wheel scroll built {built} cards");
            assert_eq!(
                super::worker_list::PREPARATIONS.with(|count| count.get()),
                0,
                "wheel input must reuse preparation without filesystem work for all workers"
            );
            assert!(cx.debug_bounds("run-panel-main-agent").is_some());
            let after_scroll = cx.debug_bounds(distance_selector).unwrap();
            assert!(
                (before_scroll.top() - after_scroll.top() - gpui::px(600.0)).abs() < gpui::px(1.0),
                "wheel distance must include offscreen rows"
            );

            let list_top = cx.debug_bounds("run-panel-main-heading").unwrap().bottom()
                + crate::app::ui::theme::theme().space.xs;
            cx.simulate_event(gpui::ScrollEvent {
                position: pointer,
                delta: gpui::ScrollDelta::Pixels(gpui::point(
                    gpui::px(0.0),
                    list_top + gpui::px(2.0) - after_scroll.center().y,
                )),
                ..Default::default()
            });
            draw(cx);
            let clipped_row = cx.debug_bounds(distance_selector).unwrap();
            assert!(clipped_row.top() < list_top && clipped_row.center().y > list_top);
            cx.simulate_click(clipped_row.center(), Default::default());
            draw(cx);
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx)
                        .lifecycle
                        .pending_session_switch
                        .as_ref()
                        .map(|(path, _)| path),
                    Some(&clicked)
                );
            });
            assert_eq!(
                cx.debug_bounds(distance_selector).unwrap(),
                clipped_row,
                "clicking a partially visible worker must keep the row in place"
            );
            super::worker_list::PREPARATIONS.with(|count| count.set(0));

            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.cancel_pending_session_switch();
                    Arc::make_mut(&mut app.snapshot).selected_session = Some(oldest.clone());
                    app.views.run_panel.update(cx, |_, cx| cx.notify());
                });
            });
            draw(cx);
            assert!(
                cx.debug_bounds(oldest_selector).is_some(),
                "selected worker must scroll into view"
            );
            assert!(cx.debug_bounds("run-panel-main-agent").is_some());

            assert_eq!(
                super::worker_list::PREPARATIONS.with(|count| count.get()),
                0,
                "selection in the same family must reuse prepared workers"
            );
            cx.update(|_, cx| {
                app.update(cx, |app, cx| app.notify_run_panel(cx));
            });
            draw(cx);
            assert_eq!(
                super::worker_list::PREPARATIONS.with(|count| count.get()),
                0,
                "a panel redraw must reuse workers until their data changes"
            );

            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let row = app
                        .sessions
                        .all
                        .iter()
                        .find(|row| row.path == oldest)
                        .unwrap();
                    let activity = crate::agent_activity::AgentActivity::limited_fallback(row);
                    runtime.send_event(crate::runtime::RuntimeEvent::AgentActivityUpdated {
                        key: row.activity_key(),
                        activity: activity,
                    });
                    app.drain_runtime(cx);
                });
            });
            draw(cx);
            assert_eq!(
                super::worker_list::PREPARATIONS.with(|count| count.get()),
                1,
                "a changed worker must update its visible family"
            );

            cx.update(|_, cx| {
                let panel = app.read(cx).views.run_panel.clone();
                panel.update(cx, |_, cx| cx.notify());
            });
            draw(cx);
            assert!(cx.debug_bounds(oldest_selector).is_some());

            let scroll_to_top = |cx: &mut gpui::VisualTestContext| {
                cx.simulate_event(gpui::ScrollEvent {
                    position: gpui::point(gpui::px(150.0), gpui::px(200.0)),
                    delta: gpui::ScrollDelta::Pixels(gpui::point(
                        gpui::px(0.0),
                        gpui::px(100_000.0),
                    )),
                    ..Default::default()
                });
                draw(cx);
            };
            scroll_to_top(cx);
            assert!(
                cx.debug_bounds("run-panel-main-agent").is_some(),
                "wheel must return to the top before selecting across the gap"
            );
            cx.simulate_event(gpui::ScrollEvent {
                position: gpui::point(gpui::px(150.0), gpui::px(200.0)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-1500.0))),
                ..Default::default()
            });
            draw(cx);
            let middle_selector = Box::leak(
                format!(
                    "agent-card-{}",
                    crate::agent_activity::agent_activity_key(&project.join("worker-0468.jsonl"))
                )
                .into_boxed_str(),
            );
            assert!(
                cx.debug_bounds(middle_selector).is_some(),
                "wheel must traverse the middle rows"
            );
            assert!(cx.debug_bounds(oldest_selector).is_none());
            scroll_to_top(cx);

            cx.update(|window, cx| {
                let panel = app.read(cx).views.run_panel.clone();
                window.replace_root(cx, |_, _| PanelHarness(panel, gpui::px(420.0)));
            });
            draw(cx);
            let before_resize_scroll = cx.debug_bounds(distance_selector).unwrap();
            cx.simulate_event(gpui::ScrollEvent {
                position: gpui::point(gpui::px(150.0), gpui::px(200.0)),
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-600.0))),
                ..Default::default()
            });
            draw(cx);
            let after_resize_scroll = cx.debug_bounds(distance_selector).unwrap();
            assert!(
                (before_resize_scroll.top() - after_resize_scroll.top() - gpui::px(600.0)).abs()
                    < gpui::px(1.0)
            );
            scroll_to_top(cx);
            let next_oldest = project.join("worker-0020.jsonl");
            let next_selector = Box::leak(
                format!(
                    "agent-card-{}",
                    crate::agent_activity::agent_activity_key(&next_oldest)
                )
                .into_boxed_str(),
            );
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    Arc::make_mut(&mut app.snapshot).selected_session = Some(next_oldest.clone());
                    app.views.run_panel.update(cx, |_, cx| cx.notify());
                });
            });
            draw(cx);
            assert!(
                cx.debug_bounds(next_selector).is_some(),
                "measured worker across an unmeasured gap must be revealed"
            );

            cx.update(|window, cx| {
                let focus = app.read(cx).activity.row_focus[&app
                    .read(cx)
                    .sessions
                    .all
                    .by_path(&oldest)
                    .unwrap()
                    .activity_key()]
                    .clone();
                focus.focus(window, cx);
            });
            scroll_to_top(cx);
            cx.update(|window, cx| {
                assert!(
                    app.read(cx).activity.row_focus[&app
                        .read(cx)
                        .sessions
                        .all
                        .by_path(&oldest)
                        .unwrap()
                        .activity_key()]
                        .is_focused(window)
                );
            });
            cx.simulate_keystrokes("enter");
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx)
                        .lifecycle
                        .pending_session_switch
                        .as_ref()
                        .map(|(path, _)| path),
                    Some(&oldest),
                    "offscreen focused worker must retain its Enter handler"
                );
            });
        },
    );
}

#[gpui::test]
fn shared_locators_keep_panel_family_activity_focus_and_click_target(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{
        agent_activity::{AgentActivity, AgentLifecycle},
        agents::{Backend, WorkerStatus},
        runtime::{RuntimeCommand, RuntimeEvent, RuntimeSnapshot},
    };
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::shared_locators_keep_panel_family_activity_focus_and_click_target"
        ),
        cx,
        |cx, app, runtime, project| {
            let project = project.canonicalize().unwrap();
            crate::app::project::trust::apply(&project, crate::projects::TrustChoice::TrustProject)
                .unwrap();
            let make = |id, name, parent, profile: &str| {
                let mut row = super::tests::worker_session(&project, id, name, parent);
                row.is_running = parent.is_some();
                row.harness = Backend::Codex;
                row.profile_id = Some(profile.to_owned());
                row
            };
            let a = make(11, "root", None, "a");
            let b = make(22, "root", None, "b");
            let wa = make(33, "worker", Some(11), "a");
            let wb = make(44, "worker", Some(22), "b");
            let rows = vec![a.clone(), b.clone(), wa.clone(), wb.clone()];
            let activity = |row, status| AgentActivity::from_worker_status(row, status, false);
            let a_card: &str =
                Box::leak(format!("agent-card-{:?}", wa.catalog_key()).into_boxed_str());
            let b_card: &str =
                Box::leak(format!("agent-card-{:?}", wb.catalog_key()).into_boxed_str());
            let draw = |cx: &mut gpui::VisualTestContext| {
                cx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                })
            };
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.selected_draft = None;
                    app.snapshot = Arc::new(RuntimeSnapshot {
                        selected_session: Some(a.path.clone()),
                        project: project.clone(),
                        harness: Some(a.harness),
                        profile_id: a.profile_id.clone(),
                        ..Default::default()
                    });
                    runtime.send_event(RuntimeEvent::Sessions {
                        generation: app.sessions.generation + 1,
                        sessions: rows.clone(),
                        all_sessions: rows,
                        activities: Some((
                            [
                                (wa.activity_key(), activity(&wa, WorkerStatus::NeedsInput)),
                                (wb.activity_key(), activity(&wb, WorkerStatus::Failed)),
                            ]
                            .into(),
                            false,
                        )),
                    });
                    app.drain_runtime(cx);
                    assert_ne!(
                        app.activity.row_focus[&wa.activity_key()],
                        app.activity.row_focus[&wb.activity_key()]
                    );
                });
                let panel = app.read(cx).views.run_panel.clone();
                window.replace_root(cx, |_, _| PanelHarness(panel, gpui::px(332.0)));
            });
            draw(cx);
            assert!(cx.debug_bounds(a_card).is_some());
            assert!(cx.debug_bounds(b_card).is_none());
            super::worker_list::PREPARATIONS.with(|count| count.set(0));
            runtime.send_event(RuntimeEvent::AgentActivityUpdated {
                key: wb.activity_key(),
                activity: activity(&wb, WorkerStatus::Running),
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.drain_runtime(cx);
                    assert_eq!(
                        app.activity.agents[&wa.activity_key()].lifecycle,
                        AgentLifecycle::NeedsInput
                    );
                    assert_eq!(
                        app.activity.agents[&wb.activity_key()].lifecycle,
                        AgentLifecycle::Working
                    );
                    assert!(
                        app.views
                            .run_panel
                            .read(cx)
                            .has_prepared_workers_for(&a.catalog_key())
                    );
                    app.select_rail_session(b.catalog_key(), window, cx);
                });
            });
            draw(cx);
            assert!(cx.debug_bounds(a_card).is_none());
            let bounds = cx.debug_bounds(b_card).expect("second family's worker");
            assert_eq!(
                super::worker_list::PREPARATIONS.with(|count| count.get()),
                1
            );
            cx.simulate_click(bounds.center(), Default::default());
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert_eq!(app.lifecycle.requested_session_key, Some(wb.catalog_key()));
                assert_eq!(
                    app.sidebar_worker_root().unwrap().catalog_key(),
                    b.catalog_key()
                );
            });
            assert!(std::iter::from_fn(|| runtime.try_recv_command()).any(|command|
                matches!(command, RuntimeCommand::SelectSession { key: Some(key), .. } if key == wb.catalog_key())));
            draw(cx);
            let main = cx.debug_bounds("run-panel-main-agent").unwrap();
            cx.simulate_click(main.center(), Default::default());
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx).lifecycle.requested_session_key,
                    Some(b.catalog_key())
                )
            });
        },
    );
}
