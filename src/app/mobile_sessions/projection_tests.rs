use super::super::tests::chat;
use super::*;
use crate::{runtime::RunStatus, storage::SessionRepository};
use serde_json::json;

fn refresh(revision: u64) -> link::TranscriptQuery {
    link::TranscriptQuery::Refresh {
        revision,
        edit_last: false,
    }
}

#[track_caller]
fn page(response: Response) -> (u64, Transcript) {
    let Response::Transcript { revision, page } = response else {
        panic!("expected changed page")
    };
    (revision, page)
}

#[test]
fn paired_transcript_omits_only_the_pending_mobile_prompt() {
    let session = chat(Path::new("/project"), 42, false);
    let cache = SavedDisplay::default();
    let read = |snapshot: &RuntimeSnapshot, revision: Option<u64>| {
        cache
            .transcript(
                &session,
                Some(snapshot),
                None,
                RunStatus::Working,
                revision.map_or(link::TranscriptQuery::Latest, refresh),
            )
            .unwrap()
    };
    let mut snapshot = RuntimeSnapshot {
        document_ready: true,
        ..Default::default()
    };
    let conversation = Arc::make_mut(&mut snapshot.conversation);
    conversation.push_local_user("repeat".into(), 0, false);
    let pending = conversation.push_local_user("repeat".into(), 0, false);
    conversation.push_extension_notice("notice".into());
    conversation.begin_run();
    snapshot.pending_user = Some(("desktop".into(), pending.clone()));
    assert!(matches!(read(&snapshot, None), Response::Transcript { page, .. } if page.total == 3));
    let client = link::submission_key([7; 16]);
    snapshot.pending_user = Some((client.clone(), pending));
    let Response::Transcript { revision, page } = read(&snapshot, None) else {
        panic!("expected initial page")
    };
    assert!(page.running);
    assert_eq!((page.total, page.rows.len()), (2, 2));
    assert_eq!(page.rows[0].text, "repeat");
    assert_eq!(page.rows[1].text, "notice");

    // Acknowledgement changes the desktop row but not the phone's page.
    let conversation = Arc::make_mut(&mut snapshot.conversation);
    conversation.reduce(&serde_json::json!({
        "type":"prompt_delivery","submissionId":"receipt","status":"accepted"
    }));
    snapshot.pending_user = Some((client, conversation.items[1].clone()));
    assert!(matches!(read(&snapshot, Some(revision)), Response::Current));

    let mut saved = ConversationState::default();
    saved.replace_history(&[
        serde_json::json!({"role":"user","content":"repeat","submissionId":"receipt"}),
        serde_json::json!({"role":"user","content":"repeat","submissionId":"other"}),
    ]);
    assert_eq!(pending_mobile_row(&snapshot, &saved), Some(0));
    snapshot.pending_user = None;
    assert_eq!(pending_mobile_row(&snapshot, &saved), None);
}

#[test]
fn refresh_skips_assembly_but_tracks_live_text_questions_pending_and_controls() {
    let session = chat(Path::new("/project"), 42, false);
    let cache = SavedDisplay::default();
    let mut snapshot = RuntimeSnapshot {
        document_ready: true,
        ..Default::default()
    };
    let pending =
        Arc::make_mut(&mut snapshot.conversation).push_local_user("first".into(), 0, false);
    let read = |snapshot: &RuntimeSnapshot, question, status, query| {
        cache
            .transcript(&session, Some(snapshot), question, status, query)
            .unwrap()
    };
    let status = RunStatus::Working;
    let (revision, _) = page(read(&snapshot, None, status, link::TranscriptQuery::Latest));
    let inputs = Inputs::new(&session, Some(&snapshot), None, None, status);
    assert!(matches!(
        cache
            .respond(
                42,
                locator(&session),
                inputs,
                refresh(revision),
                |_| panic!("unchanged refresh assembled a page")
            )
            .unwrap(),
        Response::Current
    ));

    let request = link::QuestionRequest {
        id: "q".into(),
        blocking: true,
        questions: vec![],
    };
    let (asked, answer) = page(read(
        &snapshot,
        Some(request.clone()),
        status,
        refresh(revision),
    ));
    assert_eq!(answer.question, Some(request));
    assert!(answer.rows.is_empty());
    let (cleared, answer) = page(read(&snapshot, None, status, refresh(asked)));
    assert!(answer.question.is_none());
    snapshot.pending_user = Some((link::submission_key([7; 16]), pending));
    let (hidden, answer) = page(read(&snapshot, None, status, refresh(cleared)));
    assert_eq!(answer.total, 0);
    snapshot.pending_user = None;
    let (shown, answer) = page(read(&snapshot, None, status, refresh(hidden)));
    assert_eq!(answer.rows[0].text, "first");
    snapshot.prompt_queue = Some(Arc::new(farcaster_conversation::QueueState {
        follow_up: vec!["later".into()],
        steering: vec!["now".into()],
        ..Default::default()
    }));
    let (queued, answer) = page(read(&snapshot, None, status, refresh(shown)));
    assert_eq!((answer.queued, answer.steering), (1, 1));
    snapshot.stats = json!({"contextUsage":{"percent":37}});
    let (usage, answer) = page(read(&snapshot, None, status, refresh(queued)));
    assert_eq!(answer.context_percent, Some(37));
    let (done, answer) = page(read(&snapshot, None, RunStatus::Done, refresh(usage)));
    assert_eq!(answer.status, Some(RunStatus::Done));
    let conversation = Arc::make_mut(&mut snapshot.conversation);
    let mut item = conversation.items[0].clone();
    Arc::make_mut(&mut item).text = "other".into();
    conversation.items.set(0, item);
    let (_, answer) = page(read(&snapshot, None, RunStatus::Done, refresh(done)));
    assert_eq!(answer.rows[0].text, "other");
}

#[test]
fn refresh_detects_late_receipt_without_a_saved_document_and_saved_edits() {
    if crate::app::test_support::isolated_test_output(
        concat!(
            module_path!(),
            "::refresh_detects_late_receipt_without_a_saved_document_and_saved_edits"
        ),
        &[],
    )
    .is_some()
    {
        return;
    }
    let project = tempfile::tempdir().unwrap();
    let session = chat(project.path(), 42, false);
    let cache = SavedDisplay::default();
    let store = persistence::shared().unwrap();
    let target = crate::sessions::session_target(&session.path);
    let client = link::submission_key([8; 16]);
    let prompt = store
        .submit_prompt(persistence::PromptSubmission {
            client_submission_id: Some(&client),
            target: &target,
            harness: session.harness,
            project: project.path(),
            session: Some(&session.path),
            profile_id: None,
            provisional_title: None,
            mode: PromptMode::Normal,
            message: "same",
            display_message: None,
            invocation: None,
            images: &[],
        })
        .unwrap();
    let mut snapshot = RuntimeSnapshot {
        document_ready: true,
        ..Default::default()
    };
    Arc::make_mut(&mut snapshot.conversation)
        .replace_history(&[json!({"role":"user","content":"same","submissionId":"receipt"})]);
    let read = |resident, query| {
        cache
            .transcript(&session, resident, None, RunStatus::Done, query)
            .unwrap()
    };
    let (first, original) = page(read(Some(&snapshot), link::TranscriptQuery::Latest));
    assert_eq!(original.rows[0].submission_id.as_deref(), Some("receipt"));
    store
        .with(|store| {
            store.complete_delivered_prompt(
                prompt.outbox_id,
                &target,
                Some(&session.path),
                "receipt",
                true,
            )
        })
        .unwrap();
    let (second, changed) = page(read(Some(&snapshot), refresh(first)));
    assert_eq!(changed.rows[0].submission_id.as_ref(), Some(&client));
    let inputs = Inputs::new(&session, Some(&snapshot), None, None, RunStatus::Done);
    assert!(matches!(
        cache
            .respond(42, locator(&session), inputs, refresh(second), |_| panic!(
                "reassembled page after mapping receipt"
            ))
            .unwrap(),
        Response::Current
    ));

    let saved = chat(project.path(), 43, false);
    let save = |revision, text| {
        store
            .replace_transcript_with_stamp(
                locator(&saved),
                revision,
                &[json!({"role":"assistant","content":[{"type":"text","text":text}]})],
                &serde_json::Value::Null,
            )
            .unwrap()
            .unwrap()
    };
    let load = |query| {
        cache
            .transcript(&saved, None, None, RunStatus::Done, query)
            .unwrap()
    };
    let stamp = save(0, "old");
    let (revision, original) = page(load(link::TranscriptQuery::Latest));
    assert_eq!(original.rows[0].text, "old");
    assert!(matches!(load(refresh(revision)), Response::Current));
    save(stamp.revision, "new");
    assert_eq!(page(load(refresh(revision))).1.rows[0].text, "new");
}
