use super::*;
use crate::{Backend, StateStore, sessions};

fn fixture() -> (tempfile::TempDir, SharedStateStore, DraftSession) {
    let temp = tempfile::tempdir().expect("fixture");
    let mut store = crate::StateStore::open_at(&temp.path().join("state.sqlite3")).expect("store");
    let mut draft = DraftSession::with_id(
        Some(crate::agents::Backend::Pi),
        "draft".into(),
        temp.path().into(),
    );
    draft.app_session_id = store.allocate_app_session_id(&draft).expect("draft");
    (temp, SharedStateStore::new(store), draft)
}

#[test]
fn session_order_migrates_on_first_change_and_survives_reopen() -> Result<(), String> {
    let (temp, store, _) = fixture();
    let mut order = store.with(|store| {
        store.save_app_session_order(&[2, 3, 1])?;
        store.load_session_order()
    })?;
    assert!(order.position(2) > order.position(3));
    let (writer, _) = SessionStateWriter::spawn(move || Ok(store.clone()));
    assert!(order.set_pinned(2, true));
    writer.save_session_order(order.clone())?;
    assert!(order.return_to_top(1, 3));
    order.working_collapsed = true;
    writer.save_session_order(order.clone())?;
    futures::executor::block_on(writer.flush())?;
    let reopened = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    assert_eq!(reopened.load_session_order()?, order);
    Ok(())
}

#[test]
fn selected_sessions_survive_reopen_and_keep_projects_separate() {
    let (temp, store, first) = fixture();
    let other_project = temp.path().join("other");
    let mut second =
        DraftSession::with_id(Some(Backend::Pi), "second".into(), other_project.clone());
    second.app_session_id = store
        .with(|store| store.allocate_app_session_id(&second))
        .unwrap();
    let worker_store = store.clone();
    let (writer, _) = SessionStateWriter::spawn(move || Ok(worker_store.clone()));
    writer
        .save_selected_session(first.project.clone(), Some(first.app_session_id))
        .unwrap();
    writer
        .save_selected_session(other_project.clone(), Some(second.app_session_id))
        .unwrap();
    futures::executor::block_on(writer.flush()).unwrap();
    let reopened = StateStore::open_at(&temp.path().join("state.sqlite3")).unwrap();
    assert_eq!(
        reopened.load_selected_session(&first.project).unwrap(),
        Some(first.app_session_id)
    );
    assert_eq!(
        reopened.load_selected_session(&other_project).unwrap(),
        Some(second.app_session_id)
    );
    assert_eq!(
        reopened.load_last_selected_project().unwrap(),
        Some(sessions::normalize_session_path(&other_project))
    );

    writer
        .save_selected_session(other_project.clone(), Some(second.app_session_id))
        .unwrap();
    writer
        .save_selected_session(first.project.clone(), Some(first.app_session_id))
        .unwrap();
    futures::executor::block_on(writer.flush()).unwrap();
    assert_eq!(
        reopened.load_last_selected_project().unwrap(),
        Some(sessions::normalize_session_path(&first.project)),
        "command order must win over the per-project map's key order"
    );

    writer
        .save_selected_session(first.project.clone(), None)
        .unwrap();
    futures::executor::block_on(writer.flush()).unwrap();
    assert_eq!(
        reopened.load_selected_session(&first.project).unwrap(),
        None
    );
    assert_eq!(
        reopened.load_selected_session(&other_project).unwrap(),
        Some(second.app_session_id)
    );

    store.with(|store| store.remove_draft(&second.id)).unwrap();
    assert_eq!(
        reopened.load_selected_session(&other_project).unwrap(),
        None
    );
}

#[test]
fn removal_after_an_in_flight_save_stays_deleted_and_latest_folders_win() {
    let (_temp, store, draft) = fixture();
    let (started_tx, started_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::sync_channel(1);
    let resume = std::sync::Mutex::new(Some(resume_rx));
    let worker_store = store.clone();
    let (writer, _) = SessionStateWriter::spawn(move || {
        if let Some(resume) = resume.lock().expect("gate").take() {
            started_tx.send(()).expect("started");
            resume.recv_timeout(Duration::from_secs(5)).expect("resume");
        }
        Ok(worker_store.clone())
    });
    writer.save_draft(draft.clone()).expect("save");
    started_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("in flight");
    writer.remove_draft(draft.id).expect("discard");
    let mut folders = SessionFolders::default();
    for index in 0..5 {
        folders.create(format!("Folder {index}"), None);
        writer.save_folders(folders.clone()).expect("folders");
    }
    resume_tx.send(()).expect("resume");
    futures::executor::block_on(writer.flush()).expect("drain");
    store
        .with(|store| {
            assert!(store.load_drafts()?.is_empty());
            assert_eq!(
                serde_json::to_value(store.load_session_folders()?).unwrap(),
                serde_json::to_value(&folders).unwrap()
            );
            Ok(())
        })
        .expect("verify");
}

#[test]
fn failed_batches_keep_deletions_for_retry_and_flush_reports_failure() {
    let (_temp, store, draft) = fixture();
    let blocked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let gate = blocked.clone();
    let worker_store = store.clone();
    let (writer, updates) = SessionStateWriter::spawn(move || {
        if gate.load(std::sync::atomic::Ordering::SeqCst) {
            Err("fixture unavailable store".into())
        } else {
            Ok(worker_store.clone())
        }
    });
    writer.remove_draft(draft.id).expect("remove");
    assert!(futures::executor::block_on(writer.flush()).is_err());
    assert!(updates.recv_blocking().expect("error").is_err());
    assert_eq!(
        store
            .with(|store| store.load_drafts())
            .expect("drafts")
            .len(),
        1
    );
    blocked.store(false, std::sync::atomic::Ordering::SeqCst);
    futures::executor::block_on(writer.flush()).expect("retry");
    assert!(
        store
            .with(|store| store.load_drafts())
            .expect("drafts")
            .is_empty()
    );
    assert!(updates.recv_blocking().expect("recovery").is_ok());
}

#[test]
fn shutdown_flush_drains_queued_changes() {
    let (_temp, store, mut draft) = fixture();
    let worker_store = store.clone();
    let (writer, updates) = SessionStateWriter::spawn(move || Ok(worker_store.clone()));
    draft.title = Some("Saved before exit".into());
    writer.save_draft(draft).expect("save");
    drop(writer);
    assert!(
        updates.recv_blocking().is_err(),
        "shutdown saved without errors"
    );
    assert_eq!(
        store.with(|store| store.load_drafts()).expect("drafts")[0]
            .title
            .as_deref(),
        Some("Saved before exit")
    );
}

#[test]
fn flush_waits_without_blocking_its_caller() {
    use futures::FutureExt;
    let (_temp, store, draft) = fixture();
    let (started_tx, started_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::sync_channel(1);
    let resume = std::sync::Mutex::new(Some(resume_rx));
    let (writer, _) = SessionStateWriter::spawn(move || {
        if let Some(resume) = resume.lock().unwrap().take() {
            started_tx.send(()).unwrap();
            resume.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        Ok(store.clone())
    });
    writer.save_draft(draft).unwrap();
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let mut flush = Box::pin(writer.flush());
    assert!(flush.as_mut().now_or_never().is_none());
    resume_tx.send(()).unwrap();
    futures::executor::block_on(flush).expect("saved");
}

#[test]
fn a_stopped_writer_rejects_changes_and_flush() {
    let (sender, receiver) = mpsc::channel();
    drop(receiver);
    let writer = SessionStateWriter {
        sender,
        revision: Cell::new(0),
    };
    assert!(writer.save_projects(ProjectList::default()).is_err());
    assert_eq!(writer.revision(), 0);
    assert!(futures::executor::block_on(writer.flush()).is_err());
}

#[test]
fn draft_receipt_includes_prior_preference() -> Result<(), String> {
    let (temp, store, mut draft) = fixture();
    let (writer, _) = SessionStateWriter::spawn(move || Ok(store.clone()));
    let profile = "00000000-0000-4000-8000-000000000001";
    writer.save_harness_preference(Backend::Codex, Some(profile.into()))?;
    draft.change_profile(Backend::Codex, profile.into());
    let saved = writer.save_draft_with_identity(draft.clone())?;
    assert_eq!(saved.recv_blocking().unwrap()?.get(), draft.app_session_id);
    let reopened = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    assert_eq!(
        reopened.load_preferred_harness(temp.path())?,
        Some(Backend::Codex)
    );
    assert_eq!(
        reopened.load_preferred_profile_id()?.as_deref(),
        Some(profile)
    );
    assert_eq!(reopened.load_drafts()?[0].profile_id, draft.profile_id);
    Ok(())
}
