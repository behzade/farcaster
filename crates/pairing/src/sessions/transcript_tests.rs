use super::*;
use crate::{
    Error,
    sessions::{decode_response, encode_response},
};
use farcaster_conversation::TranscriptKind;

fn history_page(first: usize, messages: &[&str]) -> Transcript<Arc<TranscriptItem>> {
    // Consecutive notices in one conversation merge into a single row.
    let rows = messages
        .iter()
        .map(|message| {
            let mut conversation = farcaster_conversation::ConversationState::default();
            conversation.push_extension_notice((*message).to_owned());
            conversation.items[0].clone()
        })
        .collect();
    Transcript {
        first,
        total: first + messages.len(),
        rows,
        question: None,
        context_percent: None,
        running: true,
        status: None,
        queued: 0,
        steering: 0,
    }
}

fn bounded_page(mut source: Transcript<Arc<TranscriptItem>>) -> Transcript {
    // A window from the middle of a longer transcript.
    source.total = 26;
    let response = TranscriptCache::default()
        .respond(7, source, None)
        .expect("project transcript");
    assert!(
        serde_json::to_vec(&response)
            .expect("serialize response")
            .len()
            <= MAX_RESPONSE_BYTES
    );
    let Response::Transcript { page, .. } = response else {
        panic!("expected transcript")
    };
    page
}

#[test]
fn oversized_history_pages_keep_a_contiguous_suffix() {
    let half = MAX_RESPONSE_BYTES / 2;
    let page = bounded_page(history_page(18, &[&"X".repeat(half), &"Y".repeat(half)]));
    assert_eq!((page.first, page.total, page.rows.len()), (19, 26, 1));
    assert!(page.rows[0].text.starts_with('Y'));
}

#[test]
fn an_individually_oversized_row_preserves_the_history_index() {
    let mut source = history_page(18, &[&"X".repeat(MAX_RESPONSE_BYTES)]);
    let item = Arc::make_mut(&mut source.rows[0]);
    item.kind = TranscriptKind::User;
    item.submission_id = Some("mobile-receipt".into());
    let page = bounded_page(source);
    assert_eq!((page.first, page.total, page.rows.len()), (18, 26, 1));
    assert_eq!(
        page.rows[0].submission_id.as_deref(),
        Some("mobile-receipt")
    );
    assert!(page.rows[0].text.len() < 1024);
}

#[test]
fn oversized_permission_keeps_history_and_defers_to_desktop() {
    let mut source = history_page(0, &["history"]);
    source.status = Some(RunStatus::Working);
    source.question = Some(QuestionRequest {
        id: "permission".into(),
        blocking: true,
        questions: vec![farcaster_agent_protocol::Question {
            id: "choice".into(),
            header: "Allow write?".into(),
            // JSON escaping takes the prompt over the limit.
            prompt: "\n".repeat(MAX_RESPONSE_BYTES / 2),
            options: vec![],
            allow_free_text: false,
            secret: false,
        }],
    });
    let page = bounded_page(source);
    assert!(page.question.is_none());
    assert_eq!(page.status, Some(RunStatus::NeedsInput));
    assert_eq!(page.rows[0].text, "history");
}

#[test]
fn compressed_transcripts_round_trip_with_bounded_expansion() {
    let output = "test output".repeat(4_000);
    let response = TranscriptCache::default()
        .respond(3, history_page(0, &[&output]), None)
        .expect("project");
    let bytes = encode_response(&response);
    assert!(bytes.len() < output.len());
    let Response::Transcript { page, .. } = decode_response(&bytes).expect("decode") else {
        panic!("expected transcript")
    };
    assert_eq!(page.rows[0].text, output);
    let mut expanded = serde_json::to_vec(&Response::Current).expect("valid response");
    expanded.resize(MAX_RESPONSE_BYTES + 1, b' ');
    let mut oversized = miniz_oxide::deflate::compress_to_vec(&expanded, 1);
    oversized.insert(0, 0);
    assert!(matches!(decode_response(&oversized), Err(Error::Protocol)));
}

#[test]
fn transcript_updates_keep_only_a_verified_contiguous_prefix() {
    let cache = TranscriptCache::default();
    let read = |first, rows: &[&str], revision| {
        let response = cache
            .respond(7, history_page(first, rows), revision)
            .expect("respond");
        let Response::Transcript { revision, page } = response else {
            panic!("expected update")
        };
        (
            revision,
            page.rows
                .into_iter()
                .map(|row| (row.index, row.text.clone()))
                .collect::<Vec<_>>(),
        )
    };
    let Response::Transcript { revision: a, .. } = TranscriptCache::default()
        .respond(7, history_page(8, &["a", "b", "c"]), None)
        .expect("first desktop")
    else {
        panic!("expected full page")
    };
    assert!(matches!(
        cache.respond(7, history_page(8, &["a", "b", "c"]), Some(a)),
        Ok(Response::Current)
    ));
    let (b, streamed) = read(8, &["a", "b", "cc"], Some(a));
    assert_eq!(streamed, [(10, "cc".to_owned())]);
    let (c, appended) = read(9, &["b", "cc", "d"], Some(b));
    assert_eq!(appended, [(11, "d".to_owned())]);
    let (d, rewritten) = read(9, &["b", "new", "d"], Some(c));
    assert_eq!(rewritten, [(10, "new".to_owned()), (11, "d".to_owned())]);
    let (_, stale) = read(9, &["b", "new", "d"], Some(b));
    assert_eq!(stale.len(), 3);
    let (_, shorter) = read(9, &["b", "new"], Some(d));
    assert_eq!(shorter.len(), 2);
}

#[test]
fn metadata_changes_arrive_without_resending_messages() {
    let cache = TranscriptCache::default();
    let mut revision = None;
    for (context, pending, running, queued) in [
        (42, false, true, 0),
        (43, false, true, 0),
        (43, true, true, 0),
        (43, false, true, 0),
        (43, false, true, 2),
        (43, false, false, 2),
    ] {
        let mut source = history_page(0, &["a"]);
        source.context_percent = Some(context);
        source.running = running;
        source.queued = queued;
        source.question = pending.then(|| QuestionRequest {
            id: "request".into(),
            blocking: false,
            questions: vec![],
        });
        let Response::Transcript {
            revision: next,
            page,
        } = cache.respond(7, source, revision).expect("respond")
        else {
            panic!("expected update")
        };
        assert_eq!(page.rows.is_empty(), revision.is_some());
        assert_eq!((page.running, page.queued), (running, queued));
        assert_eq!(page.context_percent, Some(context));
        assert_eq!(page.question.is_some(), pending);
        revision = Some(next);
    }
}
