use super::*;
use crate::agents::Backend;

#[test]
fn pending_prompt_reads_isolate_damage_and_scope_ids() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let store = StateStore::open_at(&root.path().join("state.sqlite3"))?;
    let enqueue = |name: &str| {
        let path = root.path().join(name);
        store.enqueue_prompt(
            &sessions::session_target(&path),
            Backend::Codex,
            root.path(),
            Some(&path),
            PromptMode::Normal,
            name,
            &[],
        )
    };
    let first = enqueue("first")?;
    let damaged = enqueue("damaged")?;
    let last = enqueue("last")?;
    let cancelled = enqueue("cancelled")?;
    store.cancel_queued_prompts(&[cancelled])?;
    store
        .connection
        .execute("UPDATE outbox SET images_json='bad' WHERE id=?1", [damaged])?;

    let recovered = store.queued_prompts()?;
    assert_eq!(
        recovered.iter().map(|p| p.id).collect::<Vec<_>>(),
        [first, last]
    );
    assert_eq!(store.queued_prompt(last)?.as_ref(), Some(&recovered[1]));
    let error = store.queued_prompt(damaged).expect_err("damaged prompt");
    assert!(error.contains(&format!("pending prompt {damaged}")));
    assert!(store.queued_prompt(cancelled)?.is_none());
    assert!(store.queued_prompt(-1)?.is_none());
    assert_eq!(
        store.pending_outbox_ids(&[damaged, last, last, cancelled, -1])?,
        HashSet::from([damaged, last])
    );
    assert!(store.pending_outbox_ids(&[])?.is_empty());

    let catalog = store.cached_sessions("")?;
    let row = |name| {
        catalog
            .iter()
            .find(|row| row.path.ends_with(name))
            .expect("queued session")
            .clone()
    };
    assert!(!store.session_family_has_pending(&[row("cancelled")])?);
    store.connection.execute(
        "UPDATE sessions SET locator=?1 WHERE id=(SELECT session_id FROM outbox WHERE id=?2)",
        params![
            root.path().join("legacy/../damaged").to_string_lossy(),
            damaged
        ],
    )?;
    let mut legacy = row("damaged");
    legacy.app_session_id = 0;
    assert!(store.session_family_has_pending(&[legacy])?);
    Ok(())
}

#[test]
fn pending_prompt_reads_defer_unfinished_families_only_at_startup()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let store = StateStore::open_at(&root.path().join("state.sqlite3"))?;
    store.connection.execute_batch(
        "INSERT INTO projects(id,path,added_ms) VALUES(1,'/project',0);
         INSERT INTO sessions(id,project_id,harness,locator,modified_ms,created_ms) VALUES
            (1,1,'pi','/parent',0,0), (2,1,'pi','/child',0,0),
            (3,1,'pi','/other',0,0), (4,1,'pi','/moving',0,0);
         INSERT INTO outbox(id,session_id,mode,message,created_ms)
            SELECT id,id,'normal','unsent',0 FROM sessions;
         INSERT INTO session_ops(session_id,kind,intent_json,created_ms) VALUES
            (1,'delete','{}',0), (2,'delete','{}',0),
            (3,'rename','{}',0), (4,'move','bad',0);",
    )?;
    let recovered = store.queued_prompts()?;
    assert_eq!(recovered.iter().map(|p| p.id).collect::<Vec<_>>(), [3]);
    assert!(store.queued_prompt(2)?.is_some());
    assert_eq!(
        store.pending_outbox_ids(&[1, 2, 4])?,
        HashSet::from([1, 2, 4])
    );
    store.connection.execute(
        "UPDATE session_ops SET state='failed' WHERE kind IN ('move','delete')",
        [],
    )?;
    assert_eq!(store.queued_prompts()?.len(), 4);
    Ok(())
}

fn submit_client_prompt(
    repo: &SharedStateStore,
    project: &Path,
    session: Option<&Path>,
    client_submission_id: Option<&str>,
) -> Result<EnqueuedPrompt, String> {
    let target = session.map(sessions::session_target);
    repo.submit_prompt(PromptSubmission {
        client_submission_id,
        target: target.as_deref().unwrap_or("draft:chat"),
        harness: Backend::Codex,
        project,
        session,
        profile_id: None,
        provisional_title: None,
        mode: PromptMode::Normal,
        message: "same transcript",
        display_message: None,
        invocation: None,
        images: &[],
    })
}

#[test]
fn transcript_links_client_ids_by_receipt_after_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let database = root.path().join("state.sqlite3");
    let repo = SharedStateStore::open_at(&database)?;
    let path = root.path().join("session.jsonl");
    let other_path = root.path().join("other.jsonl");
    let locator = |path| TranscriptSession {
        path,
        project: root.path(),
        harness: Backend::Codex,
        profile_id: None,
    };
    let mut receipts = Vec::new();
    for (path, receipt, client) in [
        (&path, "receipt-a", Some("mobile-a")),
        (&path, "receipt-b", Some("mobile-b")),
        (&path, "legacy", None),
        (&other_path, "receipt-a", Some("mobile-other")),
    ] {
        let target = sessions::session_target(path);
        let prompt = submit_client_prompt(&repo, root.path(), Some(path), client)?;
        receipts.push((prompt.outbox_id, target, path, receipt));
    }
    drop(repo);
    let repo = SharedStateStore::open_at(&database)?;
    for (outbox_id, target, path, receipt) in receipts {
        repo.with(|store| {
            store.complete_delivered_prompt(outbox_id, &target, Some(path), receipt, true)
        })?;
    }
    repo.with(|store| {
        store
            .connection
            .execute("DELETE FROM outbox WHERE state='acked'", [])
            .map_err(|error| error.to_string())?;
        Ok(())
    })?;
    drop(repo);
    let repo = SharedStateStore::open_at(&database)?;
    // A move may commit after the transcript stamp is read.
    let (session_id, _) = repo.transcript_event_head(locator(&path))?.unwrap();
    repo.with(|store| {
        store
            .connection
            .execute(
                "UPDATE sessions SET locator='moved.jsonl' WHERE id=?1",
                [session_id],
            )
            .map_err(|error| error.to_string())?;
        Ok(())
    })?;
    assert_eq!(
        repo.transcript_client_submission_ids(session_id, &["receipt-a", "receipt-b", "legacy"])?,
        HashMap::from([
            ("receipt-a".into(), "mobile-a".into()),
            ("receipt-b".into(), "mobile-b".into()),
        ])
    );
    let (other, _) = repo.transcript_event_head(locator(&other_path))?.unwrap();
    assert_eq!(
        repo.transcript_client_submission_ids(other, &["receipt-a"])?,
        HashMap::from([("receipt-a".into(), "mobile-other".into())])
    );
    Ok(())
}

#[test]
fn prompt_submission_saves_the_draft_before_a_late_writer_save()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let database = root.path().join("state.sqlite3");
    let repo = SharedStateStore::open_at(&database)?;
    let mut writer = StateStore::open_at(&database)?;
    let old_project = root.path().join("previous-project");
    let mut stale = DraftSession::fresh(Some(Backend::Pi), old_project.clone());
    stale.profile_id = Some("old profile".into());
    let target = sessions::draft_target(&stale.id);
    let image = PromptImage::new("YWJj".into(), "image/png".into());
    let images = [image.clone()];
    let submit = |harness| PromptSubmission {
        client_submission_id: None,
        target: &target,
        harness,
        project: root.path(),
        session: None,
        profile_id: Some("profile"),
        provisional_title: Some("Composer title"),
        mode: PromptMode::Normal,
        message: "expanded prompt",
        display_message: Some("visible prompt"),
        invocation: Some("/command"),
        images: &images,
    };
    writer.connection.execute_batch(
        "CREATE TRIGGER reject_outbox BEFORE INSERT ON outbox BEGIN SELECT RAISE(ABORT,'reject enqueue'); END",
    )?;
    assert!(repo.submit_prompt(submit(Backend::Codex)).is_err());
    assert!(writer.load_drafts()?.is_empty());
    writer
        .connection
        .execute_batch("DROP TRIGGER reject_outbox")?;

    let allocated = writer.save_draft_with_identity(stale.clone())?;
    let queued = repo.submit_prompt(submit(Backend::Codex))?;
    assert_eq!(queued.app_session_id, allocated);
    assert!(queued.bound_session.is_none());
    assert!(queued.images[0].path.is_some());
    assert_eq!(queued.images[0].clone().into_inline()?, image);
    stale.title = Some("Old draft title".into());

    assert_eq!(
        writer.save_draft_with_identity(stale.clone())?,
        queued.app_session_id
    );
    stale.app_session_id = queued.app_session_id.get();
    writer.save_session_changes(&SessionStateChanges {
        drafts: [(stale.id.clone(), Some(stale.clone()))].into(),
        ..Default::default()
    })?;
    let draft = writer.load_drafts()?.remove(0);
    assert!(draft.submitted);
    assert_eq!(draft.app_session_id, queued.app_session_id.get());
    assert_eq!(draft.harness, Some(Backend::Codex));
    assert_eq!(draft.project, sessions::normalize_session_path(root.path()));
    assert_eq!(draft.profile_id.as_deref(), Some("profile"));
    assert_eq!(draft.title.as_deref(), Some("Composer title"));
    assert!(draft.session_path.is_none());

    let path = sessions::normalize_session_path(&root.path().join("registered"));
    writer.connection.execute(
        "UPDATE sessions SET locator=?1, backend_id='native' WHERE id=?2",
        params![path.to_string_lossy(), draft.app_session_id],
    )?;
    for mismatch in [
        submit(Backend::Pi),
        PromptSubmission {
            project: &old_project,
            ..submit(Backend::Codex)
        },
        PromptSubmission {
            profile_id: None,
            ..submit(Backend::Codex)
        },
    ] {
        assert!(repo.submit_prompt(mismatch).is_err());
    }
    assert_eq!(writer.queued_prompts()?.len(), 1);
    let retry = repo.submit_prompt(submit(Backend::Codex))?;
    assert_eq!(retry.app_session_id, queued.app_session_id);
    assert_eq!(
        retry.bound_session,
        Some(sessions::SessionTarget {
            harness: Backend::Codex,
            path: path.clone(),
            id: "native".into(),
        })
    );
    let recovered = writer.queued_prompts()?.remove(0);
    assert_eq!(recovered.id, queued.outbox_id);
    assert_eq!(recovered.project, draft.project);
    assert_eq!(recovered.harness, Backend::Codex);
    assert_eq!(recovered.session, Some(path));
    assert_eq!(recovered.backend_session_id.as_deref(), Some("native"));
    assert_eq!(recovered.images, queued.images);
    assert_eq!(recovered.display_message.as_deref(), Some("visible prompt"));
    Ok(())
}

#[test]
fn accepted_receipt_stays_pending_and_is_idempotent() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let database = temp.path().join("state.sqlite3");
    let session = temp.path().join("session");
    let mut store = StateStore::open_at(&database)?;
    let id = store.enqueue_prompt(
        "draft:a",
        Backend::Codex,
        temp.path(),
        None,
        PromptMode::FollowUp,
        "same text",
        &[],
    )?;
    store.record_prompt_acceptance(id, "draft:a", Some(&session), "first", true)?;
    store.record_prompt_acceptance(id, "draft:a", Some(&session), "first", true)?;
    assert_eq!(store.queued_prompts()?.len(), 1);
    let accepted: i64 = store.connection.query_row(
        "SELECT COUNT(*) FROM session_events
          WHERE json_extract(body,'$.type')='accepted_prompt'
            AND json_extract(body,'$.submissionId')='first'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(accepted, 1);
    drop(store);
    let store = StateStore::open_at(&database)?;
    assert_eq!(store.queued_prompts()?.len(), 1);
    Ok(())
}

#[test]
fn late_delivery_receipt_acks_only_its_pending_outbox_row() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = tempfile::tempdir()?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let first = store.enqueue_prompt(
        "draft:late",
        Backend::Codex,
        temp.path(),
        None,
        PromptMode::FollowUp,
        "first",
        &[],
    )?;
    let second = store.enqueue_prompt(
        "draft:late",
        Backend::Codex,
        temp.path(),
        None,
        PromptMode::FollowUp,
        "second",
        &[],
    )?;

    store.record_prompt_receipt_delivered("late-first", Some(first))?;

    let states = store
        .connection
        .prepare("SELECT id, state FROM outbox ORDER BY id")?
        .query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(
        states,
        vec![(first, "acked".into()), (second, "pending".into())]
    );
    Ok(())
}

#[test]
fn native_history_acks_only_the_dispatched_row_after_restart()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let database = temp.path().join("state.sqlite3");
    let session = temp.path().join("session");
    let store = StateStore::open_at(&database)?;
    let first = store.enqueue_prompt(
        "session:replay",
        Backend::Codex,
        temp.path(),
        Some(&session),
        PromptMode::Normal,
        "same text",
        &[],
    )?;
    let second = store.enqueue_prompt(
        "session:replay",
        Backend::Codex,
        temp.path(),
        Some(&session),
        PromptMode::Normal,
        "same text",
        &[],
    )?;
    store.record_prompt_dispatch(first, "codex-cli-first")?;
    store.record_prompt_dispatch(second, "codex-cli-second")?;
    drop(store);

    let mut store = StateStore::open_at(&database)?;
    store.reconcile_prompt_deliveries(
        &session,
        &crate::sessions::PromptDeliveryReconciliation {
            delivered: vec!["codex-cli-first".into()],
            pending: Vec::new(),
            absence_is_not_delivered: false,
        },
    )?;
    let queued = store.queued_prompts()?;
    assert_eq!(
        queued.iter().map(|prompt| prompt.id).collect::<Vec<_>>(),
        [second]
    );
    let states = store
        .connection
        .prepare("SELECT state FROM outbox ORDER BY id")?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(states, ["acked", "pending"]);
    store.record_prompt_receipt_delivered("codex-cli-second", None)?;
    assert!(store.queued_prompts()?.is_empty());
    Ok(())
}

#[test]
fn delivered_prompt_completion_rolls_back_acceptance_if_delivery_write_fails()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let database = temp.path().join("state.sqlite3");
    let session = temp.path().join("session");
    let mut store = StateStore::open_at(&database)?;
    let id = store.enqueue_prompt(
        "draft:atomic",
        Backend::Codex,
        temp.path(),
        None,
        PromptMode::FollowUp,
        "exact queued payload",
        &[],
    )?;
    store.begin_prompt(id)?;
    store.connection.execute_batch(
        "CREATE TRIGGER fail_delivery_write BEFORE INSERT ON session_events
          WHEN json_extract(NEW.body,'$.type')='prompt_delivery_receipt'
          BEGIN SELECT RAISE(ABORT, 'test delivery write failure'); END;",
    )?;
    let error = store
        .complete_delivered_prompt(id, "draft:atomic", Some(&session), "atomic-id", true)
        .expect_err("delivery write must fail");
    assert!(error.contains("test delivery write failure"));
    drop(store);

    let mut store = StateStore::open_at(&database)?;
    let saved: (String, String) = store.connection.query_row(
        "SELECT state,message FROM outbox WHERE id=?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(saved, ("pending".into(), "exact queued payload".into()));
    let accepted: i64 = store.connection.query_row(
        "SELECT COUNT(*) FROM session_events WHERE json_extract(body,'$.submissionId')='atomic-id'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(
        accepted, 0,
        "no half-committed acceptance survives reopening"
    );
    store
        .connection
        .execute_batch("DROP TRIGGER fail_delivery_write")?;
    store.complete_delivered_prompt(id, "draft:atomic", Some(&session), "atomic-id", true)?;
    store.complete_delivered_prompt(id, "draft:atomic", Some(&session), "atomic-id", true)?;
    drop(store);

    let store = StateStore::open_at(&database)?;
    assert!(store.queued_prompts()?.is_empty());
    assert!(
        store.accepted_prompt_history(&session)?.is_empty(),
        "delivered input is not pending history"
    );
    let events: i64 = store.connection.query_row(
        "SELECT COUNT(*) FROM session_events WHERE json_extract(body,'$.submissionId')='atomic-id'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(events, 2, "one accepted payload and one delivery receipt");
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum DeliveryPath {
    Live,
    History,
    ReceiptWithOutbox,
    ReceiptFromDispatch,
}

impl DeliveryPath {
    fn complete(self, store: &mut StateStore, id: i64, session: &Path) -> Result<(), String> {
        match self {
            Self::Live => store.complete_delivered_prompt(
                id,
                "session:expanded",
                Some(session),
                "expanded-receipt",
                true,
            ),
            Self::History => store.reconcile_prompt_deliveries(
                session,
                &crate::sessions::PromptDeliveryReconciliation {
                    delivered: vec!["expanded-receipt".into()],
                    pending: Vec::new(),
                    absence_is_not_delivered: false,
                },
            ),
            Self::ReceiptWithOutbox => {
                store.record_prompt_receipt_delivered("expanded-receipt", Some(id))
            }
            Self::ReceiptFromDispatch => {
                store.record_prompt_receipt_delivered("expanded-receipt", None)
            }
        }
    }
}

#[test]
fn every_delivery_path_preserves_expanded_prompt_after_restart_and_repeated_completion()
-> Result<(), Box<dyn std::error::Error>> {
    for path in [
        DeliveryPath::Live,
        DeliveryPath::History,
        DeliveryPath::ReceiptWithOutbox,
        DeliveryPath::ReceiptFromDispatch,
    ] {
        for accepted_before_restart in [false, true] {
            let temp = tempfile::tempdir()?;
            let database = temp.path().join("state.sqlite3");
            let session = temp.path().join("session");
            let mut store = StateStore::open_at(&database)?;
            let image = PromptImage::new("aGVsbG8=".into(), "image/png".into());
            let enqueue = || {
                store.enqueue_prompt_with_presentation(
                    "session:expanded",
                    Backend::Codex,
                    temp.path(),
                    Some(&session),
                    PromptMode::FollowUp,
                    "Expanded instructions that should stay collapsed",
                    Some("$prompt:commit"),
                    Some("commit"),
                    std::slice::from_ref(&image),
                )
            };
            let id = enqueue()?;
            let other = enqueue()?;
            store.record_prompt_dispatch(id, "expanded-receipt")?;
            store.record_prompt_dispatch(other, "other-receipt")?;
            if accepted_before_restart {
                store.record_prompt_acceptance(
                    id,
                    "session:expanded",
                    Some(&session),
                    "expanded-receipt",
                    false,
                )?;
            }
            drop(store);

            let mut store = StateStore::open_at(&database)?;
            path.complete(&mut store, id, &session)?;
            drop(store);
            let mut store = StateStore::open_at(&database)?;
            assert!(!store.can_display_history_tail(&session)?);
            let presentations = store.prompt_presentations(&session)?;
            assert_eq!(
                presentations,
                vec![PromptPresentation {
                    submission_id: Some("expanded-receipt".into()),
                    resolved_message: "Expanded instructions that should stay collapsed".into(),
                    display_message: "$prompt:commit".into(),
                    invocation: "commit".into(),
                }],
                "{path:?}, previously accepted: {accepted_before_restart}"
            );
            let queued = store.queued_prompts()?;
            assert_eq!(queued.len(), 1);
            assert_eq!(queued[0].id, other);
            assert_eq!(queued[0].images[0].clone().into_inline()?, image);
            assert!(store.accepted_prompt_history(&session)?.is_empty());
            let accepted: String = store.connection.query_row(
                "SELECT body FROM session_events WHERE json_extract(body,'$.type')='accepted_prompt'",
                [],
                |row| row.get(0),
            )?;
            let accepted: serde_json::Value = serde_json::from_str(&accepted)?;
            assert_eq!(accepted["message"], presentations[0].resolved_message);
            assert_eq!(accepted["promptMode"], "follow_up");
            assert_eq!(accepted["deliveryTracked"], !accepted_before_restart);
            let images = store.decode_prompt_images(&accepted["images"].to_string())?;
            assert_eq!(images.len(), 1);
            assert_eq!(images[0].clone().into_inline()?, image);
            let submitted: bool = store.connection.query_row(
                "SELECT submitted FROM sessions WHERE id=(SELECT session_id FROM outbox WHERE id=?1)",
                [id],
                |row| row.get(0),
            )?;
            assert!(submitted);
            let events_before: i64 =
                store
                    .connection
                    .query_row("SELECT COUNT(*) FROM session_events", [], |row| row.get(0))?;
            path.complete(&mut store, id, &session)?;
            DeliveryPath::Live.complete(&mut store, id, &session)?;
            DeliveryPath::History.complete(&mut store, id, &session)?;
            DeliveryPath::ReceiptFromDispatch.complete(&mut store, id, &session)?;
            drop(store);
            let store = StateStore::open_at(&database)?;
            assert_eq!(store.prompt_presentations(&session)?, presentations);
            let events_after: i64 =
                store
                    .connection
                    .query_row("SELECT COUNT(*) FROM session_events", [], |row| row.get(0))?;
            assert_eq!(events_after, events_before, "{path:?} must be idempotent");
            let receipts: i64 = store.connection.query_row(
                "SELECT COUNT(*) FROM session_events WHERE json_extract(body,'$.type')='prompt_delivery_receipt'",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(receipts, 1);
        }
    }
    Ok(())
}

#[test]
fn every_delivery_path_rolls_back_if_presentation_write_fails()
-> Result<(), Box<dyn std::error::Error>> {
    for path in [
        DeliveryPath::Live,
        DeliveryPath::History,
        DeliveryPath::ReceiptWithOutbox,
        DeliveryPath::ReceiptFromDispatch,
    ] {
        let temp = tempfile::tempdir()?;
        let database = temp.path().join("state.sqlite3");
        let session = temp.path().join("session");
        let mut store = StateStore::open_at(&database)?;
        let id = store.enqueue_prompt_with_presentation(
            "session:expanded",
            Backend::Codex,
            temp.path(),
            Some(&session),
            PromptMode::Normal,
            "expanded",
            Some("display"),
            Some("invocation"),
            &[],
        )?;
        store.record_prompt_dispatch(id, "expanded-receipt")?;
        store.connection.execute_batch(
            "CREATE TRIGGER fail_presentation BEFORE INSERT ON session_events
              WHEN json_extract(NEW.body,'$.type')='prompt_presentation'
              BEGIN SELECT RAISE(ABORT, 'test presentation failure'); END;",
        )?;
        let error = path
            .complete(&mut store, id, &session)
            .expect_err("presentation write must fail");
        assert!(error.contains("test presentation failure"), "{path:?}");
        drop(store);
        let mut store = StateStore::open_at(&database)?;
        assert_eq!(store.queued_prompts()?.len(), 1);
        assert!(store.prompt_presentations(&session)?.is_empty());
        let events: i64 = store.connection.query_row(
            "SELECT COUNT(*) FROM session_events WHERE json_extract(body,'$.type')!='prompt_dispatch'",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(events, 0, "{path:?} must roll back all delivery effects");
        let submitted: bool = store.connection.query_row(
            "SELECT submitted FROM sessions WHERE id=(SELECT session_id FROM outbox WHERE id=?1)",
            [id],
            |row| row.get(0),
        )?;
        assert!(!submitted);
        store
            .connection
            .execute_batch("DROP TRIGGER fail_presentation")?;
        path.complete(&mut store, id, &session)?;
        assert!(store.queued_prompts()?.is_empty());
        assert_eq!(store.prompt_presentations(&session)?.len(), 1);
    }
    Ok(())
}

#[test]
fn delivery_evidence_does_not_restore_cancelled_outbox_payloads()
-> Result<(), Box<dyn std::error::Error>> {
    for path in [
        DeliveryPath::Live,
        DeliveryPath::History,
        DeliveryPath::ReceiptWithOutbox,
        DeliveryPath::ReceiptFromDispatch,
    ] {
        let temp = tempfile::tempdir()?;
        let session = temp.path().join("session");
        let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
        let id = store.enqueue_prompt_with_presentation(
            "session:expanded",
            Backend::Codex,
            temp.path(),
            Some(&session),
            PromptMode::Normal,
            "expanded",
            Some("display"),
            Some("invocation"),
            &[],
        )?;
        store.record_prompt_dispatch(id, "expanded-receipt")?;
        store.cancel_queued_prompts(&[id])?;
        path.complete(&mut store, id, &session)?;
        let state: String =
            store
                .connection
                .query_row("SELECT state FROM outbox WHERE id=?1", [id], |row| {
                    row.get(0)
                })?;
        assert_eq!(state, "cancelled", "{path:?}");
        assert!(store.prompt_presentations(&session)?.is_empty());
        assert!(store.accepted_prompt_history(&session)?.is_empty());
    }
    Ok(())
}

#[test]
fn late_receipt_resolves_accepted_history_without_an_outbox_row()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let session = temp.path().join("session");
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let id = store.enqueue_prompt(
        "session:expanded",
        Backend::Codex,
        temp.path(),
        Some(&session),
        PromptMode::Normal,
        "accepted payload",
        &[],
    )?;
    store.record_prompt_acceptance(
        id,
        "session:expanded",
        Some(&session),
        "expanded-receipt",
        true,
    )?;
    store
        .connection
        .execute("DELETE FROM outbox WHERE id=?1", [id])?;
    assert_eq!(store.accepted_prompt_history(&session)?.len(), 1);
    store.record_prompt_receipt_delivered("expanded-receipt", None)?;
    store.record_prompt_receipt_delivered("expanded-receipt", None)?;
    assert!(store.accepted_prompt_history(&session)?.is_empty());
    let receipts: i64 = store.connection.query_row(
        "SELECT COUNT(*) FROM session_events WHERE json_extract(body,'$.type')='prompt_delivery_receipt'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(receipts, 1);
    Ok(())
}

#[test]
fn transcript_prompt_overlay_scopes_deliveries_and_presentations_to_the_owner()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let repository = SharedStateStore::open_at(&root.path().join("state.sqlite3"))?;
    let path = root.path().join("shared");
    let session = |harness| TranscriptSession {
        harness,
        path: &path,
        project: root.path(),
        profile_id: None,
    };
    let image = PromptImage::new("YWJj".into(), "image/png".into());
    for (harness, display) in [(Backend::Pi, "$pi"), (Backend::Codex, "$codex")] {
        repository.with(|store| {
            let id = store.enqueue_prompt_with_presentation(
                "session:shared",
                harness,
                root.path(),
                Some(&path),
                PromptMode::FollowUp,
                "same input",
                Some(display),
                Some(display),
                std::slice::from_ref(&image),
            )?;
            store.record_prompt_dispatch(id, "shared-receipt")?;
            store.record_prompt_acceptance(
                id,
                "session:shared",
                Some(&path),
                "shared-receipt",
                true,
            )
        })?;
    }
    let evidence = sessions::PromptDeliveryReconciliation {
        delivered: vec!["shared-receipt".into()],
        pending: vec![],
        absence_is_not_delivered: true,
    };
    repository.with(|store| store.record_prompt_receipt_delivered("shared-receipt", None))?;
    assert_eq!(repository.with(|store| store.queued_prompts())?.len(), 2);
    let pi = repository.transcript_prompt_overlay(session(Backend::Pi), Some(&evidence))?;
    assert!(pi.accepted.is_empty());
    assert_eq!(pi.presentations[0].display_message, "$pi");
    assert_eq!(
        pi.presentations[0].submission_id.as_deref(),
        Some("shared-receipt")
    );
    repository.with(|store| {
        store.connection.execute(
            "UPDATE session_events SET body=json_remove(body,'$.submissionId') WHERE json_extract(body,'$.type')='prompt_presentation'",
            [],
        ).map_err(|error|error.to_string())?;
        Ok(())
    })?;
    assert_eq!(
        repository
            .transcript_prompt_overlay(session(Backend::Pi), None)?
            .presentations,
        pi.presentations
    );
    let codex = repository.transcript_prompt_overlay(session(Backend::Codex), None)?;
    assert!(codex.presentations.is_empty());
    assert_eq!(codex.accepted.len(), 1);
    assert_eq!(codex.accepted[0]["content"][1]["data"], image.data);
    let wrong = TranscriptSession {
        profile_id: Some("different"),
        ..session(Backend::Codex)
    };
    assert!(
        repository
            .transcript_prompt_overlay(wrong, Some(&evidence))?
            .accepted
            .is_empty()
    );
    assert!(repository.can_display_transcript_tail(wrong)?);
    assert!(!repository.can_display_transcript_tail(session(Backend::Codex))?);
    let pending = repository.with(|store| store.queued_prompts())?;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].harness, Backend::Codex);
    Ok(())
}

#[test]
fn mobile_retry_survives_reopen_rejection_and_outbox_pruning()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let database = root.path().join("state.sqlite3");
    let path = root.path().join("session.jsonl");
    let other = root.path().join("other.jsonl");
    let submit = |repo: &SharedStateStore, path: &Path, id: &str| {
        submit_client_prompt(repo, root.path(), Some(path), Some(id))
    };
    let id = "mobile-11111111111111111111111111111111:sender";
    let repo = SharedStateStore::open_at(&database)?;
    let first = submit(&repo, &path, id)?;
    assert_eq!(first.replay, None);
    let target = sessions::session_target(&path);
    repo.with(|s| {
        s.record_prompt_acceptance(first.outbox_id, &target, Some(&path), "admitted", true)
    })?;
    repo.with(|s| s.reject_queued_prompt(first.outbox_id))?;
    drop(repo);

    let repo = SharedStateStore::open_at(&database)?;
    let next = submit(&repo, &path, id)?;
    assert_ne!(first.outbox_id, next.outbox_id);
    assert_eq!(next.replay, None);
    repo.with(|s| s.record_prompt_acceptance(next.outbox_id, &target, Some(&path), "r", true))?;
    drop(repo);

    let repo = SharedStateStore::open_at(&database)?;
    let pending = submit(&repo, &path, id)?;
    assert_eq!(pending.outbox_id, next.outbox_id);
    assert_eq!(pending.replay, Some(PromptOutcome::DeliveryUnknown));
    repo.with(|s| s.complete_delivered_prompt(next.outbox_id, &target, Some(&path), "r", true))?;
    drop(repo);

    for prune in [false, true] {
        let repo = SharedStateStore::open_at(&database)?;
        if prune {
            repo.with(|s| {
                s.connection
                    .execute("DELETE FROM outbox WHERE state='acked'", [])
                    .map_err(|e| e.to_string())?;
                Ok(())
            })?;
        }
        let replay = submit(&repo, &path, id)?;
        assert_eq!(replay.outbox_id, next.outbox_id);
        assert_eq!(replay.replay, Some(PromptOutcome::Accepted));
        assert!(repo.with(|s| s.queued_prompts())?.is_empty());
    }
    let repo = SharedStateStore::open_at(&database)?;
    assert_eq!(submit(&repo, &other, id)?.replay, None);
    let second = "mobile-11111111111111111111111111111111:another";
    let unknown = submit(&repo, &path, second)?;
    assert_eq!(unknown.replay, None);
    repo.with(|s| {
        s.record_prompt_acceptance(unknown.outbox_id, &target, Some(&path), "dismissed", true)
    })?;
    repo.with(|s| s.cancel_queued_prompts(&[unknown.outbox_id]))?;
    assert_eq!(
        submit(&repo, &path, second)?.replay,
        Some(PromptOutcome::DeliveryUnknown)
    );
    let locator = TranscriptSession {
        harness: Backend::Codex,
        path: &path,
        project: root.path(),
        profile_id: None,
    };
    let (session_id, _) = repo.transcript_event_head(locator)?.unwrap();
    assert_eq!(
        repo.transcript_client_submission_ids(session_id, &["admitted", "dismissed", "r"])?,
        HashMap::from([("r".to_owned(), id.to_owned())])
    );
    repo.with(|s| s.record_prompt_receipt_delivered("dismissed", Some(unknown.outbox_id)))?;
    assert_eq!(
        submit(&repo, &path, second)?.replay,
        Some(PromptOutcome::Accepted)
    );
    // A late receipt can contradict a rejection even if admission was never recorded.
    for receipt in ["late", "history", "dismissed-live", "dismissed-history"] {
        let late = format!("mobile-{receipt}:sender");
        let attempt = submit(&repo, &path, &late)?;
        repo.with(|s| {
            s.record_prompt_dispatch(attempt.outbox_id, receipt)?;
            if receipt.starts_with("dismissed-") {
                s.cancel_queued_prompts(&[attempt.outbox_id])?;
            } else {
                s.reject_queued_prompt(attempt.outbox_id)?;
            }
            if receipt.ends_with("history") {
                s.reconcile_prompt_deliveries(
                    &path,
                    &sessions::PromptDeliveryReconciliation {
                        delivered: vec![receipt.into()],
                        pending: Vec::new(),
                        absence_is_not_delivered: false,
                    },
                )
            } else {
                s.record_prompt_receipt_delivered(receipt, None)
            }
        })?;
        assert_eq!(
            submit(&repo, &path, &late)?.replay,
            Some(PromptOutcome::Accepted),
            "{receipt}"
        );
        assert_eq!(
            repo.transcript_client_submission_ids(session_id, &[receipt])?
                .get(receipt),
            Some(&late)
        );
    }
    // Older desktops saved only the nonce. Don't repeat an acknowledged send on upgrade.
    let legacy = "mobile-22222222222222222222222222222222";
    let first = submit(&repo, &path, legacy)?;
    repo.with(|s| s.complete_delivered_prompt(first.outbox_id, &target, Some(&path), "old", true))?;
    drop(repo);
    let repo = SharedStateStore::open_at(&database)?;
    for key in [legacy.to_owned(), format!("{legacy}:sender")] {
        let replay = submit(&repo, &path, &key)?;
        assert_eq!(replay.outbox_id, first.outbox_id);
        assert_eq!(replay.replay, Some(PromptOutcome::Accepted));
    }
    Ok(())
}

#[test]
fn mobile_retry_race_and_bound_draft_rejection() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let database = root.path().join("state.sqlite3");
    let repo = SharedStateStore::open_at(&database)?;
    let other = SharedStateStore::open_at(&database)?;
    let client = "mobile-first:phone";
    let submit =
        |repo: &SharedStateStore| submit_client_prompt(repo, root.path(), None, Some(client));
    let barrier = std::sync::Barrier::new(2);
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| {
            barrier.wait();
            submit(&repo)
        });
        barrier.wait();
        let b = submit(&other);
        (a.join().unwrap(), b)
    });
    let (a, b) = (a?, b?);
    assert_eq!(a.outbox_id, b.outbox_id);
    assert_ne!(a.replay.is_none(), b.replay.is_none());
    let path = sessions::normalize_session_path(&root.path().join("bound"));
    let mut draft = repo.with(|s| s.load_drafts())?.remove(0);
    draft.session_path = Some(path.clone());
    repo.with(|s| s.save_draft_with_identity(draft))?;
    assert!(!repo.rejected_draft_prompt("chat", client, &path)?);
    repo.with(|s| s.reject_queued_prompt(a.outbox_id))?;
    assert!(other.rejected_draft_prompt("chat", client, &path)?);
    assert!(!other.rejected_draft_prompt("chat", client, root.path())?);
    assert!(!other.rejected_draft_prompt("chat", "mobile-first:other", &path)?);
    let retry = submit(&other)?;
    assert_eq!(retry.replay, None);
    assert_eq!(retry.bound_session.unwrap().path, path);
    assert!(!repo.rejected_draft_prompt("chat", client, &path)?);
    Ok(())
}
