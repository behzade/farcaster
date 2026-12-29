use super::*;
use crate::app::mobile_sessions::tests::chat;
use crate::runtime::{RunStatus, TestRuntime};
use futures::executor::block_on;

fn with_sidebar(
    name: &str,
    cx: &mut gpui::TestAppContext,
    test: impl FnOnce(&mut FarcasterApp, &Path, &TestRuntime, &mut Context<FarcasterApp>),
) {
    crate::app::test_support::with_offline_app(
        &format!("{}::{name}", module_path!()),
        cx,
        |cx, app, runtime, project| {
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.drafts.clear();
                    test(app, project, runtime, cx);
                })
            });
        },
    );
}

fn catalog(
    app: &FarcasterApp,
    query: &str,
    offset: usize,
) -> (Vec<Session>, link::SidebarCounts, bool) {
    let Response::Catalog {
        sessions, counts, ..
    } = block_on(app.mobile_catalog(query.to_owned(), offset).finish())
    else {
        panic!("expected a sidebar catalog");
    };
    (
        sessions,
        counts,
        counts.next_offset(offset as u32).is_some(),
    )
}

#[gpui::test]
fn each_section_is_paged_and_searched_independently(cx: &mut gpui::TestAppContext) {
    with_sidebar(
        "each_section_is_paged_and_searched_independently",
        cx,
        |app, project, _, _| {
            let mut rows = (1..=211)
                .map(|id| chat(project, id, id > 108))
                .collect::<Vec<_>>();
            for row in &mut rows[1..4] {
                row.is_running = true;
            }
            rows[4].parent_app_session_id = Some(6);
            app.sessions.all = rows.into();
            for id in [1, 3, 211] {
                app.sessions.order.set_pinned(id, true);
            }
            app.sessions.folders.create("In folder".to_owned(), Some(4));
            app.sync_working_sessions();
            let (first, counts, more) = catalog(app, "", 0);
            assert!(more);
            assert_eq!(
                (
                    counts.pinned,
                    counts.active,
                    counts.working,
                    counts.archived
                ),
                (2, 104, 1, 103)
            );
            assert_eq!([first[0].id, first[1].id], [1, 3]);
            let running = &first[2 + CATALOG_PAGE_SIZE];
            assert_eq!(running.id, 2);
            assert!(
                running
                    .sidebar
                    .as_ref()
                    .is_some_and(|s| s.working.is_some())
            );
            let archived = first
                .iter()
                .filter(|row| row.sidebar.as_ref().is_some_and(|s| s.archived))
                .map(|row| row.id)
                .collect::<Vec<_>>();
            assert_eq!(archived, (112..=211).rev().collect::<Vec<_>>());
            let (tail, _, more) = catalog(app, "", CATALOG_PAGE_SIZE);
            assert!(!more);
            assert_eq!(
                tail.iter().map(|row| row.id).collect::<Vec<_>>(),
                [8, 7, 6, 4, 111, 110, 109]
            );
            let folder = tail[3]
                .sidebar
                .as_ref()
                .and_then(|item| item.folder.as_ref())
                .expect("saved folder");
            assert_eq!(folder.name, "In folder");
            let (matches, counts, more) = catalog(app, "THREAD 109", 0);
            assert!(!more);
            assert_eq!((counts.archived, counts.active), (1, 0));
            assert_eq!(matches[0].id, 109);
            assert!(catalog(app, "", usize::MAX).0.is_empty());
            assert!(tail.iter().all(|row| row.sidebar.is_some()));
        },
    );
}

#[gpui::test]
fn phone_changes_saved_desktop_ranks_and_sees_completions(cx: &mut gpui::TestAppContext) {
    with_sidebar(
        "phone_changes_saved_desktop_ranks_and_sees_completions",
        cx,
        |app, project, runtime, cx| {
            let device = DeviceKey::generate().public();
            app.settings.group_sessions_by_project = false;
            let rows = (1..=4)
                .map(|id| chat(project, id, false))
                .collect::<Vec<_>>();
            app.sessions.all = rows.clone().into();
            app.sessions.visible = app.sessions.all.clone().into();
            let order = |app: &FarcasterApp| {
                catalog(app, "", 0)
                    .0
                    .into_iter()
                    .map(|s| s.id)
                    .collect::<Vec<_>>()
            };
            let move_before = |session, target| Request::MoveSession {
                session,
                target,
                after: false,
                grouped: false,
            };
            let pin = |session| Request::SetPinned {
                session,
                pinned: true,
            };
            for request in [move_before(1, 3), pin(4)] {
                let work = app.prepare_mobile_request(device, request, cx);
                assert!(matches!(block_on(work.finish()), Response::SidebarUpdated));
            }
            assert_eq!(order(app), [4, 1, 3, 2]);
            assert_eq!(app.sessions.order.pins(), &[4]);
            let row = &rows[1];
            let status = |status| crate::runtime::RuntimeEvent::SessionStatus {
                session: Some(row.path.clone()),
                target: crate::sessions::session_target(&row.path),
                record: Some(crate::agent_activity::SessionStatusRecord::for_row(row)),
                status,
                detail: None,
            };
            runtime.send_event(status(RunStatus::Waiting));
            app.drain_runtime(cx);
            assert_eq!(catalog(app, "", 0).1.working, 1);
            for invalid in [move_before(4, 2), pin(0), pin(-4), pin(i64::MIN), pin(99)] {
                assert!(matches!(
                    app.prepare_mobile_request(device, invalid, cx),
                    Work::Ready(Response::Rejected(_))
                ));
            }
            // The desktop can group by project while the phone uses a flat drawer.
            app.settings.group_sessions_by_project = true;
            runtime.send_event(status(RunStatus::Done));
            app.drain_runtime(cx);
            assert_eq!(order(app), [4, 2, 1, 3]);
            assert_eq!(catalog(app, "", 0).1.working, 0);
            block_on(app.sessions.writer.flush()).expect("write ranks");
            assert_eq!(
                persistence::open()
                    .expect("store")
                    .load_session_order()
                    .expect("saved ranks"),
                app.sessions.order
            );
        },
    );
}

#[gpui::test]
fn submitted_draft_stays_visible_until_the_desktop_has_a_transcript(cx: &mut gpui::TestAppContext) {
    with_sidebar(
        "submitted_draft_stays_visible_until_the_desktop_has_a_transcript",
        cx,
        |app, project, _, _| {
            let mut draft = DraftSession::new(
                Some(Backend::Codex),
                "starting".into(),
                17,
                project.to_owned(),
                5,
            );
            draft.submitted = true;
            draft.title = Some("Starting task".into());
            app.sessions.submitted_drafts.insert(draft.id.clone(), None);
            app.sessions.drafts = vec![draft];
            app.sessions.all.clear();
            app.sync_working_sessions();
            let (first, counts, _) = catalog(app, "", 0);
            assert_eq!((counts.active, counts.working), (0, 1));
            assert_eq!(first[0].id, -17);
            assert_eq!(first[0].title, "Starting task");
            assert!(
                first[0]
                    .sidebar
                    .as_ref()
                    .is_some_and(|s| s.awaiting_session)
            );
            assert!(app.mobile_target(-17).is_none());
            let Work::Ready(Response::SessionInfo { session, controls }) =
                app.mobile_session_info(-17)
            else {
                panic!("missing pending draft")
            };
            assert!(
                session
                    .sidebar
                    .is_some_and(|s| s.awaiting_session && !s.archived)
            );
            assert!(!controls.can_stop && !controls.composer_drafts);
            app.sessions.drafts[0].archived = true;
            app.sync_working_sessions();
            let (_, counts, _) = catalog(app, "", 0);
            assert_eq!((counts.working, counts.archived), (0, 1));
            app.sessions.drafts[0].archived = false;
            app.sessions.submitted_drafts.clear();
            app.sessions.all = vec![chat(project, 17, false)].into();
            app.sync_working_sessions();
            let (last, counts, _) = catalog(app, "", 0);
            assert_eq!((counts.active, counts.working), (1, 0));
            assert_eq!(last.len(), 1);
            assert_eq!(last[0].id, 17);
            assert!(matches!(
                app.mobile_session_info(-17),
                Work::Ready(Response::Rejected(_))
            ));
        },
    );
}

#[gpui::test]
fn archived_chats_allow_read_and_restore_only_and_failed_restore_rolls_back(
    cx: &mut gpui::TestAppContext,
) {
    with_sidebar(
        "archived_chats_allow_read_and_restore_only_and_failed_restore_rolls_back",
        cx,
        |app, project, runtime, cx| {
            let device = DeviceKey::generate().public();
            app.sessions.all = vec![chat(project, 42, true)].into();
            app.sessions.order.set_pinned(42, true);
            let Work::Ready(Response::SessionInfo { session, controls }) =
                app.prepare_mobile_request(device, Request::SessionInfo { session: 42 }, cx)
            else {
                panic!("missing info")
            };
            assert!(session.sidebar.is_some_and(|s| s.archived));
            assert!(!controls.composer_drafts && !controls.can_stop);
            assert!(matches!(
                app.prepare_mobile_request(
                    device,
                    Request::Transcript {
                        session: 42,
                        query: Default::default(),
                    },
                    cx
                ),
                Work::Transcript { .. }
            ));
            for request in [
                Request::Archive { session: 42 },
                Request::SetPinned {
                    session: 42,
                    pinned: false,
                },
                Request::ReadDraft {
                    session: 42,
                    revision: None,
                },
                Request::Submit {
                    target: link::SubmitTarget::Session(42),
                    attachments: vec![],
                    id: [7; 16],
                    mode: Delivery::Queue,
                    text: "hello".into(),
                },
                Request::Stop { session: 42 },
                Request::Restore { session: -42 },
            ] {
                assert!(matches!(
                    app.prepare_mobile_request(device, request, cx),
                    Work::Ready(Response::Rejected(_))
                ));
            }
            while runtime.try_recv_command().is_some() {}
            for saved in [Err("disk full".to_owned()), Ok(())] {
                let Work::Controls(reply, Response::SidebarUpdated) =
                    app.prepare_mobile_request(device, Request::Restore { session: 42 }, cx)
                else {
                    panic!("expected write")
                };
                assert!(reply.is_empty());
                let Some(RuntimeCommand::SetSessionArchived { request, .. }) =
                    runtime.try_recv_command()
                else {
                    panic!("missing restore write");
                };
                assert!(!request.archived);
                app.finish_archive(request, saved.clone().map(|_| Vec::new()), cx);
                assert_eq!(reply.try_recv().expect("saved archive"), saved);
                let (_, counts, _) = catalog(app, "", 0);
                assert_eq!(
                    (counts.pinned, counts.archived),
                    if saved.is_ok() { (1, 0) } else { (0, 1) }
                );
            }
        },
    );
}

#[gpui::test]
fn catalog_discovers_projects_and_reports_location_errors(cx: &mut gpui::TestAppContext) {
    with_sidebar(
        "catalog_discovers_projects_and_reports_location_errors",
        cx,
        |app, root, _, _| {
            let folder = root.join("new-project");
            std::fs::create_dir(&folder).unwrap();
            app.sessions.all = vec![chat(&folder, 1, false), chat(&folder, 2, false)].into();
            let sessions = catalog(app, "", 0).0;
            let uid = sessions[0].project_uid.expect("discovered project");
            assert_eq!(sessions[1].project_uid, Some(uid));

            let mut store = crate::app::project::locations::open_store().unwrap();
            store.with_connection(|db| {
                let tx = db
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                    .unwrap();
                assert_eq!(catalog(app, "", 0).0[0].project_uid, Some(uid));
                tx.rollback().unwrap();
                db.execute_batch(
                    "CREATE TRIGGER deny_location BEFORE INSERT ON project_locations
                     BEGIN SELECT RAISE(FAIL,'cannot record location'); END;",
                )
                .unwrap();
            });
            let other = root.join("other-project");
            std::fs::create_dir(&other).unwrap();
            app.sessions.all = vec![chat(&other, 3, false)].into();
            let Response::Rejected(error) = block_on(app.mobile_catalog(String::new(), 0).finish())
            else {
                panic!("expected project lookup error");
            };
            assert!(error.to_string().contains("cannot record location"));
        },
    );
}
