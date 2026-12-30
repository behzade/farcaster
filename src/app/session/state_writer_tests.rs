use super::*;
use crate::projects::ProjectList;
use crate::runtime::RunStatus;
use std::{sync::mpsc, time::Duration};

pub(in crate::app) fn paused_writer() -> (SessionStateWriter, mpsc::Sender<()>) {
    let (release, gate) = mpsc::channel();
    let first = std::sync::Once::new();
    let (writer, _) = SessionStateWriter::spawn(move || {
        first.call_once(|| {
            gate.recv_timeout(Duration::from_secs(5))
                .expect("UI blocked on save")
        });
        persistence::shared()
    });
    (writer, release)
}

fn archived_row(project: &std::path::Path, id: i64) -> crate::sessions::SessionSummary {
    crate::sessions::SessionSummary::from_cached(
        format!("saved-{id}"),
        project.join(format!("session-{id}")),
        project.into(),
        "saved".into(),
        String::new(),
        String::new(),
        None,
        std::time::SystemTime::UNIX_EPOCH,
        0,
        Default::default(),
        true,
        false,
        "saved".into(),
    )
    .with_app_session_id(id)
}

#[gpui::test]
fn archived_folder_handoff_restores_only_after_latest_save(cx: &mut gpui::TestAppContext) {
    use crate::{
        runtime::{ArchiveTarget, RuntimeCommand},
        sessions::FolderDestination,
    };
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::archived_folder_handoff_restores_only_after_latest_save"
        ),
        cx,
        |cx, app, runtime, project| {
            let (writer, release) = paused_writer();
            let folder = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.writer = writer;
                    let row = archived_row(project, 17);
                    let key = row.catalog_key();
                    let other = archived_row(project, 18);
                    let other_key = other.catalog_key();
                    app.sessions.all = vec![row, other].into();
                    app.sessions.visible = app.sessions.all.to_vec().into();
                    app.set_session_pinned(17, true, cx);
                    while runtime.try_recv_command().is_some() {}
                    for name in ["First", "Second"] {
                        app.sessions.folders.create(name.into(), None);
                        let folder = app.sessions.folders.folders.last().unwrap().id;
                        app.move_session_to_folder(
                            key.clone(),
                            FolderDestination::Folder(folder),
                            window,
                            cx,
                        );
                    }
                    assert!(app.sessions.order.is_pinned(17));
                    assert!(runtime.try_recv_command().is_none());
                    let folder = app.sessions.folders.folders.last().unwrap().id;
                    app.move_session_to_folder(
                        other_key.clone(),
                        FolderDestination::Folder(folder),
                        window,
                        cx,
                    );
                    app.request_rail_archive(other_key.clone(), false, window, cx);
                    app.request_rail_archive(other_key, true, window, cx);
                    folder
                })
            });
            release.send(()).unwrap();
            cx.update(|_, cx| {
                futures::executor::block_on(app.read(cx).sessions.writer.flush()).unwrap()
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert!(!app.sessions.order.is_pinned(17));
                assert_eq!(app.sessions.folders.folder_for(17), Some(folder));
                assert_eq!(
                    persistence::open()
                        .unwrap()
                        .load_session_folders()
                        .unwrap()
                        .folder_for(17),
                    Some(folder)
                );
            });
            let requests = std::iter::from_fn(|| runtime.try_recv_command())
                .filter_map(|command| match command {
                    RuntimeCommand::SetSessionArchived { request, .. } => {
                        let ArchiveTarget::App(id) = request.target else {
                            panic!("expected a saved chat")
                        };
                        Some((id.get(), request.archived))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(requests, [(18, false), (18, true), (17, false)]);
        },
    );
}

#[gpui::test]
fn first_edits_survive_switching_before_draft_allocation(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::first_edits_survive_switching_before_draft_allocation"
        ),
        cx,
        |cx, app, _, project| {
            let (writer, resume) = paused_writer();
            let first = cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    futures::executor::block_on(app.sessions.writer.flush()).unwrap();
                    let target = app.composer.sessions.current_buffer().to_owned();
                    let (sessions, error) =
                        crate::app::composer::sessions::load(target.clone(), cx);
                    assert_eq!(error, None);
                    app.composer.sessions = sessions;
                    app.sessions.writer = writer;
                    target
                })
            });
            let edit = |value: &str, cx: &mut gpui::VisualTestContext| {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.composer.input.update(cx, |input, cx| {
                            input.set_value(value.to_owned(), window, cx);
                            cx.emit(gpui_component::input::InputEvent::Change);
                        });
                    });
                });
            };
            edit("first", cx);
            edit("latest first draft", cx);
            let (second, drain) = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let drain = app.sessions.draft_receipts.drain();
                    app.new_session(project.into(), window, cx);
                    (app.composer.sessions.current_buffer().to_owned(), drain)
                })
            });
            assert_ne!(first, second);
            edit("second draft", cx);
            cx.update(|_, cx| {
                futures::executor::block_on(app.read(cx).composer.sessions.flush()).unwrap();
            });
            let store = persistence::open().unwrap();
            assert!(store.load_composer_buffers().unwrap().is_empty());
            resume.send(()).unwrap();
            cx.update(|_, cx| {
                futures::executor::block_on(app.read(cx).sessions.writer.flush()).unwrap();
            });
            cx.run_until_parked();
            futures::executor::block_on(drain).expect("a later save is not a failure");
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert_eq!(app.composer.sessions.current_buffer(), second);
                assert_eq!(app.composer.input.read(cx).value().as_ref(), "second draft");
                futures::executor::block_on(app.composer.sessions.flush()).unwrap();
            });
            let restored = store.load_composer_buffers().unwrap();
            for (target, expected) in [(first, "latest first draft"), (second, "second draft")] {
                let record = restored
                    .iter()
                    .find(|row| row.target == target)
                    .expect("persisted draft buffer");
                assert_eq!(record.text, expected);
            }
        },
    );
}

#[gpui::test]
fn failed_handoffs_restore_drafts_and_folder_membership(cx: &mut gpui::TestAppContext) {
    use crate::{agents::Backend, app::composer::sessions::draft_target, runtime::RuntimeCommand};
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::failed_handoffs_restore_drafts_and_folder_membership"
        ),
        cx,
        |cx, app, runtime, project| {
            let (mut draft, failed, drain) = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    futures::executor::block_on(app.sessions.writer.flush())
                        .expect("initial saves");
                    let mut draft = crate::app::session::draft_store::new(
                        project.into(),
                        Some(Backend::Pi),
                        None,
                    );
                    draft.app_session_id =
                        crate::app::session::draft_store::save(&draft).expect("saved draft");
                    app.sessions.selected_draft = Some(draft.id.clone());
                    app.switch_composer_target(draft_target(&draft.id), window, cx);
                    app.sessions.drafts.insert(0, draft.clone());
                    let failed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
                    let gate = failed.clone();
                    let (writer, _) = SessionStateWriter::spawn(move || {
                        if gate.load(std::sync::atomic::Ordering::SeqCst) {
                            Err("fixture write failure".into())
                        } else {
                            persistence::shared()
                        }
                    });
                    app.sessions.writer = writer;
                    while runtime.try_recv_command().is_some() {}

                    app.change_draft_harness(Backend::Claude, window, cx);
                    assert!(futures::executor::block_on(app.sessions.writer.flush()).is_err());
                    (draft, failed, app.sessions.draft_receipts.drain())
                })
            });
            cx.run_until_parked();
            assert_eq!(
                futures::executor::block_on(drain),
                Err("fixture write failure".into())
            );
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    assert_eq!(app.sessions.drafts[0], draft);
                    app.change_draft_project(project.join("other"), window, cx);
                    assert!(futures::executor::block_on(app.sessions.writer.flush()).is_err());
                })
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    assert_eq!(app.sessions.drafts[0], draft);
                    assert_eq!(app.sessions.error.as_deref(), Some("fixture write failure"));
                    assert_eq!(app.project.path, project);
                    draft.submitted = true;
                    draft.session_path = Some(project.join("session"));
                    app.sessions.drafts[0] = draft.clone();
                    app.request_draft_archive(draft.id.clone(), true, window, cx);
                    assert!(app.sessions.drafts[0].archived);
                    let Some(RuntimeCommand::SetSessionArchived {
                        request,
                        draft_saved: Some(saved),
                    }) = runtime.try_recv_command()
                    else {
                        panic!("expected a draft archive intent")
                    };
                    let error = saved.recv_blocking().expect("receipt").unwrap_err();
                    app.finish_archive(request, Err(error), cx);
                    assert_eq!(app.sessions.drafts[0], draft);

                    app.sessions.folders.create("Folder".into(), None);
                    let folder = app.sessions.folders.folders.last().unwrap().id;
                    app.sessions
                        .folders
                        .create("Original".into(), Some(draft.app_session_id));
                    let original = app.sessions.folders.folders.last().unwrap().id;
                    let row = archived_row(project, draft.app_session_id);
                    let key = row.catalog_key();
                    app.sessions.all = vec![row].into();
                    app.move_session_to_folder(
                        key,
                        crate::sessions::FolderDestination::Folder(folder),
                        window,
                        cx,
                    );
                    let mut next = app.sessions.folders.clone();
                    next.remove(original);
                    assert!(app.save_session_folders(next, cx));
                    let mut next = app.sessions.folders.clone();
                    next.create("Replacement".into(), None);
                    assert!(app.save_session_folders(next, cx));
                    assert!(futures::executor::block_on(app.sessions.writer.flush()).is_err());
                })
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    assert_eq!(app.sessions.folders.folder_for(draft.app_session_id), None);
                    while let Some(command) = runtime.try_recv_command() {
                        assert!(!matches!(
                            command,
                            RuntimeCommand::NewSession { .. }
                                | RuntimeCommand::SetSessionArchived { .. }
                        ));
                    }
                    failed.store(false, std::sync::atomic::Ordering::SeqCst);
                    futures::executor::block_on(app.sessions.writer.flush())
                        .expect("retry rollback");
                    let store = persistence::open().expect("store");
                    assert!(
                        !store
                            .load_drafts()
                            .expect("drafts")
                            .iter()
                            .find(|saved| saved.id == draft.id)
                            .unwrap()
                            .archived
                    );
                    assert_eq!(
                        store
                            .load_session_folders()
                            .expect("folders")
                            .folder_for(draft.app_session_id),
                        None
                    );
                })
            });
        },
    );
}

#[gpui::test]
fn failed_save_blocks_normal_and_confirmed_quit(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::failed_save_blocks_normal_and_confirmed_quit"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    futures::executor::block_on(app.sessions.writer.flush()).unwrap();
                    let (writer, _) =
                        SessionStateWriter::spawn(|| Err("fixture quit save failure".into()));
                    app.sessions.writer = writer;
                    app.sessions
                        .writer
                        .save_projects(ProjectList::default())
                        .unwrap();
                });
            });
            for active in [false, true] {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.sessions.error = None;
                        if active {
                            app.activity
                                .run_statuses
                                .insert("test".into(), RunStatus::Working);
                        }
                        app.request_application_quit(window, cx);
                        if active {
                            assert!(app.lifecycle.pending_quit.is_some());
                            app.confirm_application_quit(window, cx);
                        }
                        assert!(futures::executor::block_on(app.sessions.writer.flush()).is_err());
                    })
                });
                cx.run_until_parked();
                cx.update(|_, cx| assert!(!app.read(cx).lifecycle.saving_before_quit));
                cx.update(|_, cx| {
                    assert_eq!(
                        app.read(cx).sessions.error.as_deref(),
                        Some("fixture quit save failure")
                    )
                });
            }
        },
    );
}

#[gpui::test]
fn quit_waits_for_changes_queued_after_its_first_flush(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::quit_waits_for_changes_queued_after_its_first_flush"
        ),
        cx,
        |cx, app, _, _| {
            let (started_tx, started_rx) = mpsc::channel();
            let (resume_tx, resume_rx) = mpsc::channel();
            let opens = std::sync::atomic::AtomicUsize::new(0);
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    futures::executor::block_on(app.sessions.writer.flush()).unwrap();
                    let (writer, _) = SessionStateWriter::spawn(move || {
                        if opens.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
                            started_tx.send(()).unwrap();
                            resume_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                        }
                        persistence::shared()
                    });
                    app.sessions.writer = writer;
                    app.sessions.selected_draft = None;
                    // Let quit's selection save take the first pause and the folder save the second.
                    app.request_application_quit(window, cx);
                });
            });
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    let mut folders = app.sessions.folders.clone();
                    folders.create("Queued during quit".into(), None);
                    app.sessions.writer.save_folders(folders).unwrap();
                })
            });
            resume_tx.send(()).unwrap();
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            cx.run_until_parked();
            cx.update(|_, cx| {
                assert!(
                    app.read(cx).lifecycle.saving_before_quit,
                    "quit did not wait for the later change"
                )
            });
            resume_tx.send(()).unwrap();
            cx.update(|_, cx| {
                futures::executor::block_on(app.read(cx).sessions.writer.flush()).unwrap();
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                assert!(
                    !app.read(cx).lifecycle.saving_before_quit,
                    "saved state should allow quit"
                )
            });
            assert!(
                persistence::open()
                    .unwrap()
                    .load_session_folders()
                    .unwrap()
                    .folders
                    .iter()
                    .any(|folder| folder.name == "Queued during quit")
            );
        },
    );
}

#[test]
fn save_warnings_track_recovery_and_dismissal_per_writer() {
    use PersistenceSource::{Composer, Session};
    let (mut writer, _) = SessionStateWriter::spawn(|| Err("unused".into()));
    writer.update_error(Session, Err("locked".into()));
    writer.update_error(Composer, Err("locked".into()));
    assert_eq!(writer.warning(), Some((Composer, "locked")));
    writer.dismiss_warning(Composer, "locked");
    writer.update_error(Composer, Err("locked".into()));
    assert_eq!(writer.warning(), Some((Session, "locked")));
    writer.update_error(Session, Ok(()));
    assert_eq!(writer.warning(), None);
    writer.update_error(Composer, Err("disk full".into()));
    writer.dismiss_warning(Composer, "locked");
    assert_eq!(writer.warning(), Some((Composer, "disk full")));
    writer.dismiss_warning(Composer, "disk full");
    writer.update_error(Composer, Ok(()));
    writer.update_error(Composer, Err("disk full".into()));
    assert_eq!(writer.warning(), Some((Composer, "disk full")));
}

#[gpui::test]
fn failed_composer_save_blocks_quit(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(module_path!(), "::failed_composer_save_blocks_quit"),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let (writer, _) = crate::storage::ComposerPersistenceWorker::spawn(|| {
                        Err("fixture composer save failure".into())
                    });
                    app.composer.sessions = crate::sessions::ComposerSessions::new(
                        "test".into(),
                        vec![],
                        Box::new(writer),
                    );
                    app.composer
                        .sessions
                        .capture_current(crate::sessions::ComposerSnapshot::new(
                            "unsaved".into(),
                            0,
                            0..0,
                        ));
                    app.sessions.selected_draft = None;
                    app.request_application_quit(window, cx);
                    futures::executor::block_on(app.sessions.writer.flush()).unwrap();
                    assert!(futures::executor::block_on(app.composer.sessions.flush()).is_err());
                });
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert!(!app.lifecycle.saving_before_quit);
                assert_eq!(
                    app.sessions.error.as_deref(),
                    Some("fixture composer save failure")
                );
            });
        },
    );
}

#[gpui::test]
fn quit_reflushes_composer_changes_queued_after_its_barrier(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::quit_reflushes_composer_changes_queued_after_its_barrier"
        ),
        cx,
        |cx, app, _, project| {
            let (started_tx, started_rx) = mpsc::channel();
            let (resume_tx, resume_rx) = mpsc::channel();
            let opens = std::sync::atomic::AtomicUsize::new(0);
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let (writer, _) = crate::storage::ComposerPersistenceWorker::spawn(move || {
                        if opens.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 {
                            started_tx.send(()).unwrap();
                            resume_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                        }
                        persistence::shared()
                    });
                    let mut draft = crate::app::session::draft_store::new(
                        project.into(),
                        Some(crate::agents::Backend::Pi),
                        None,
                    );
                    draft.app_session_id = crate::app::session::draft_store::save(&draft)
                        .expect("persistent composer draft");
                    app.composer.sessions = crate::sessions::ComposerSessions::new(
                        crate::sessions::draft_target(&draft.id),
                        vec![],
                        Box::new(writer),
                    );
                    app.composer
                        .sessions
                        .capture_current(crate::sessions::ComposerSnapshot::new(
                            "initial".into(),
                            0,
                            0..0,
                        ));
                    app.sessions.selected_draft = None;
                    app.request_application_quit(window, cx);
                });
            });
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    let target = app.composer.sessions.current_target().to_owned();
                    app.composer
                        .sessions
                        .record_submission(&target, "late submission");
                })
            });
            resume_tx.send(()).unwrap();
            started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            cx.run_until_parked();
            cx.update(|_, cx| assert!(app.read(cx).lifecycle.saving_before_quit));
            resume_tx.send(()).unwrap();
            cx.update(|_, cx| {
                futures::executor::block_on(app.read(cx).composer.sessions.flush()).unwrap();
                // The second quit pass also saves the sidebar selection on a separate writer.
                futures::executor::block_on(app.read(cx).sessions.writer.flush())
                    .expect("save the selection before checking quit");
            });
            cx.run_until_parked();
            cx.update(|_, cx| assert!(!app.read(cx).lifecycle.saving_before_quit));
            assert!(
                persistence::open()
                    .unwrap()
                    .load_composer_sessions()
                    .unwrap()
                    .iter()
                    .any(|record| record.history.as_slice() == ["late submission"])
            );
        },
    );
}

#[gpui::test]
fn idless_draft_archive_returns_while_its_first_save_is_blocked(cx: &mut gpui::TestAppContext) {
    use crate::runtime::{ArchiveTarget, RuntimeCommand, RuntimeEvent};
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::idless_draft_archive_returns_while_its_first_save_is_blocked"
        ),
        cx,
        |cx, app, runtime, project| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let mut draft = crate::sessions::DraftSession::fresh(
                        Some(crate::agents::Backend::Pi),
                        project.into(),
                    );
                    draft.submitted = true;
                    let key = draft.id.clone();
                    app.sessions.drafts.insert(0, draft);
                    let (started, wait) = mpsc::channel();
                    let (release, gate) = mpsc::channel();
                    let (writer, _) = SessionStateWriter::spawn(move || {
                        started.send(()).unwrap();
                        gate.recv_timeout(Duration::from_secs(5))
                            .map_err(|_| "UI did not return from archive".to_owned())?;
                        persistence::shared()
                    });
                    app.sessions.writer = writer;
                    while runtime.try_recv_command().is_some() {}
                    app.request_draft_archive(key.clone(), true, window, cx);
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    assert!(app.sessions.drafts[0].archived);
                    assert_eq!(app.sessions.drafts[0].app_session_id, 0);
                    app.request_draft_archive(key.clone(), false, window, cx);
                    assert!(!app.sessions.drafts[0].archived);

                    let mut allocated = None;
                    for archived in [true, false] {
                        let Some(RuntimeCommand::SetSessionArchived {
                            request,
                            draft_saved: Some(receipt),
                        }) = runtime.try_recv_command()
                        else {
                            panic!("missing archive command");
                        };
                        assert_eq!(request.target, ArchiveTarget::Draft(key.clone()));
                        release.send(()).unwrap();
                        let id = receipt
                            .recv_blocking()
                            .unwrap()
                            .expect("allocate a durable identity");
                        if let Some(previous) = allocated {
                            assert_eq!(id, previous);
                        }
                        allocated = Some(id);
                        runtime.send_event(RuntimeEvent::DraftIdentitySaved {
                            draft: key.clone(),
                            app_session_id: id,
                        });
                        let mut store = persistence::open().unwrap();
                        let rows = store
                            .archive_app_session(id, archived)
                            .unwrap()
                            .into_iter()
                            .collect();
                        runtime.send_event(RuntimeEvent::SessionArchiveResult {
                            request,
                            rows: Ok(rows),
                        });
                        app.drain_runtime(cx);
                        assert_eq!(app.sessions.drafts[0].app_session_id, id.get());
                        assert!(
                            !app.sessions.drafts[0].archived,
                            "older acknowledgment replaced the pending restore"
                        );
                    }
                    assert!(!app.sessions.archive_writes.has_pending());
                    assert!(
                        !persistence::open()
                            .unwrap()
                            .load_drafts()
                            .unwrap()
                            .into_iter()
                            .find(|row| row.id == key)
                            .unwrap()
                            .archived
                    );
                })
            })
        },
    );
}

#[gpui::test]
fn draft_handoff_ignores_superseded_edits_and_navigation(cx: &mut gpui::TestAppContext) {
    use crate::{agents::Backend, runtime::RuntimeCommand};

    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::draft_handoff_ignores_superseded_edits_and_navigation"
        ),
        cx,
        |cx, app, runtime, project| {
            let (writer, release) = paused_writer();
            let (first, second) = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.writer = writer;
                    let id = app.sessions.selected_draft.clone().unwrap();
                    app.change_draft_project(project.join("next"), window, cx);
                    assert!(!app.can_submit());
                    app.change_draft_harness(Backend::Claude, window, cx);
                    app.change_draft_harness(Backend::Pi, window, cx);
                    assert!(app.sessions.draft_changes.contains_key(&id));
                    assert!(app.project.pending_trust_command.is_none());
                    app.new_session(project.into(), window, cx);
                    let next = app.sessions.selected_draft.clone().unwrap();
                    assert_ne!(id, next);
                    app.cancel_pending_session_switch();
                    assert!(app.can_submit());
                    app.resume_draft(id.clone(), project.join("next"), window, cx);
                    assert!(!app.can_submit());
                    assert_eq!(app.sessions.selected_draft.as_ref(), Some(&next));
                    app.resume_draft(next.clone(), project.into(), window, cx);
                    assert!(app.can_submit());
                    (id, next)
                })
            });
            release.send(()).unwrap();
            cx.update(|_, cx| {
                futures::executor::block_on(app.read(cx).sessions.writer.flush()).unwrap()
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert_eq!(app.sessions.selected_draft.as_ref(), Some(&second));
                assert_eq!(app.project.path, project);
                assert!(app.sessions.draft_changes.is_empty());
                assert!(app.sessions.draft_session_ids[&first] > 0);
                assert!(!matches!(&app.project.pending_trust_command,
                    Some(RuntimeCommand::NewSession { id, .. }) if id == &first));
            });
            assert!(!std::iter::from_fn(|| runtime.try_recv_command()).any(
                |command| matches!(command, RuntimeCommand::NewSession { id, .. } if id == first)
            ));
            let saved = persistence::open()
                .unwrap()
                .load_drafts()
                .unwrap()
                .into_iter()
                .find(|row| row.id == first)
                .unwrap();
            assert_eq!(saved.harness, Some(Backend::Pi));
            assert_eq!(
                saved.project,
                crate::sessions::normalize_session_path(&project.join("next"))
            );
        },
    );
}

#[gpui::test]
fn restored_draft_routes_its_pending_account_change(cx: &mut gpui::TestAppContext) {
    use crate::{agents::Backend, runtime::RuntimeCommand};

    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::restored_draft_routes_its_pending_account_change"
        ),
        cx,
        |cx, app, _, project| {
            let id = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let id = app.sessions.selected_draft.clone().unwrap();
                    app.change_draft_harness(Backend::Claude, window, cx);
                    app.new_session(project.into(), window, cx);
                    assert_ne!(app.sessions.selected_draft.as_ref(), Some(&id));
                    app.resume_draft(id.clone(), project.into(), window, cx);
                    app.restore_rejected_selection(window, cx);
                    assert_eq!(app.sessions.selected_draft.as_ref(), Some(&id));
                    assert!(!app.can_submit());
                    futures::executor::block_on(app.sessions.writer.flush()).unwrap();
                    id
                })
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert!(matches!(&app.project.pending_trust_command,
                    Some(RuntimeCommand::NewSession { id: target, harness: Some(Backend::Claude), .. }) if target == &id));
            });
        },
    );
}

#[gpui::test]
fn draft_folder_assignment_waits_for_identity(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::draft_folder_assignment_waits_for_identity"
        ),
        cx,
        |cx, app, _, _| {
            let (writer, release) = paused_writer();
            let (id, folder) = cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.writer = writer;
                    app.sessions.folders.create("Work".into(), None);
                    let folder = app.sessions.folders.folders.last().unwrap().id;
                    assert!(app.assign_session_folder(0, Some(folder), cx));
                    assert!(app.sessions.folders.membership.is_empty());
                    (app.sessions.selected_draft.clone().unwrap(), folder)
                })
            });
            release.send(()).unwrap();
            cx.update(|_, cx| {
                futures::executor::block_on(app.read(cx).sessions.writer.flush()).unwrap()
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                let session = app.sessions.draft_session_ids[&id];
                assert_eq!(app.sessions.folders.folder_for(session), Some(folder));
                futures::executor::block_on(app.sessions.writer.flush()).unwrap();
                assert_eq!(
                    persistence::open()
                        .unwrap()
                        .load_session_folders()
                        .unwrap()
                        .folder_for(session),
                    Some(folder)
                );
            });
        },
    );
}
