use super::*;
use crate::{
    Error,
    sessions::{decode_response, encode_response},
};
use farcaster_conversation::TranscriptKind;

fn history_page(first: usize, messages: &[&str]) -> Transcript<TranscriptItem> {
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

fn query(revision: Option<u64>) -> TranscriptQuery {
    revision.map_or(TranscriptQuery::Latest, |revision| {
        TranscriptQuery::Refresh {
            revision,
            edit_last: false,
        }
    })
}

fn follow(revision: u64) -> TranscriptQuery {
    TranscriptQuery::Refresh {
        revision,
        edit_last: true,
    }
}

#[test]
fn streamed_edits_reconstruct_the_exact_display_row_and_controls() {
    let cache = TranscriptCache::default();
    let mut previous: Option<(u64, Arc<Row>)> = None;
    for (i, text) in [
        "سلام 🙂",
        "سلام 🚀",
        "سلام 🚀 **bold**",
        "سلام 🚀 **edit**",
        "سلام",
    ]
    .into_iter()
    .enumerate()
    {
        let mut source = history_page(17, &["unchanged", text]);
        let item = Arc::make_mut(&mut source.rows[1]);
        item.kind = TranscriptKind::Assistant;
        item.streaming = i != 4;
        source.running = item.streaming;
        source.status = Some(if source.running {
            RunStatus::Working
        } else {
            RunStatus::Done
        });
        source.queued = i as u32;
        source.steering = 1;
        source.context_percent = Some(42);
        let expected = Row::from_item(18, item);
        let read = previous
            .as_ref()
            .map_or_else(TranscriptQuery::default, |(stamp, _)| follow(*stamp));
        let reply = cache.respond(7, source, read).expect("respond");
        let (revision, page) = match (previous.take(), decode_response(&encode_response(&reply))) {
            (None, Ok(Response::Transcript { revision, page })) => (revision, page),
            (Some((stamp, row)), Ok(Response::TranscriptDelta(edit))) => {
                let (revision, page) = edit.expand(stamp, &row).expect("apply edit");
                assert_eq!(page.rows.len(), 1);
                (revision, page)
            }
            _ => panic!("expected one initial page and then compact edits"),
        };
        assert_eq!((page.first, page.total), (17, 19));
        assert_eq!(page.running, i != 4);
        assert_eq!(
            page.status,
            Some(if i != 4 {
                RunStatus::Working
            } else {
                RunStatus::Done
            })
        );
        assert_eq!(
            (page.queued, page.steering, page.context_percent),
            (i as u32, 1, Some(42))
        );
        let row = page.rows.last().expect("last row");
        assert_eq!(row.as_ref(), &expected);
        previous = Some((revision, row.clone()));
    }
}

#[test]
fn a_growing_tool_log_sends_only_the_new_bytes_and_checks_its_base() {
    let cache = TranscriptCache::default();
    let source = |output: &str| {
        let mut page = history_page(8, &["cargo test"]);
        let item = Arc::make_mut(&mut page.rows[0]);
        item.kind = TranscriptKind::Tool;
        item.streaming = true;
        item.tool_output = output.into();
        page
    };
    let log = (0..1000)
        .map(|i| format!("test case_{i} ... ok\n"))
        .collect::<String>();
    let Response::Transcript { revision, page } =
        cache.respond(1, source(&log), query(None)).expect("seed")
    else {
        panic!("initial page")
    };
    let row = &page.rows[0];
    let updated = format!("{log}end\n");
    let full = cache
        .respond(2, source(&updated), query(None))
        .expect("full row");
    let reply = cache
        .respond(1, source(&updated), follow(revision))
        .expect("edit");
    let frame = encode_response(&reply);
    assert!(frame.len() * 10 < encode_response(&full).len());
    let decode = || {
        let Response::TranscriptDelta(edit) = decode_response(&frame).expect("decode") else {
            panic!("expected edit")
        };
        edit
    };
    let (_, page) = decode().expand(revision, row).expect("apply");
    assert_eq!(page.rows[0].output, updated);
    assert!(decode().expand(revision.wrapping_add(1), row).is_err());
    let mut wrong = row.as_ref().clone();
    wrong.output.replace_range(..4, "oops");
    assert!(decode().expand(revision, &wrong).is_err());
    let mut edit = decode();
    edit.output.keep = usize::MAX;
    assert!(edit.expand(revision, row).is_err());
    let mut trailing = frame;
    trailing.push(0);
    assert!(decode_response(&trailing).is_err());
}

#[test]
fn compressed_edits_must_fit_the_page_budget_after_joining_the_prefix() {
    let cache = TranscriptCache::default();
    let prefix = "الف".repeat(256);
    let Response::Transcript { revision, page } = cache
        .respond(1, history_page(0, &[&prefix]), query(None))
        .expect("seed")
    else {
        panic!("initial page")
    };
    let old = &page.rows[0];
    let text = format!("{prefix}{}", "xyz".repeat(512));
    let reply = cache
        .respond(1, history_page(0, &[&text]), follow(revision))
        .expect("edit");
    let frame = encode_response(&reply);
    assert_eq!(frame[0], 0);
    let Response::TranscriptDelta(edit) = decode_response(&frame).expect("compressed edit") else {
        panic!("expected edit")
    };
    let (_, updated) = edit.expand(revision, old).expect("reconstruct");
    assert_eq!(updated.rows[0].text, text);

    let Response::TranscriptDelta(mut edit) = reply else {
        unreachable!()
    };
    edit.text.suffix = "x".repeat(MAX_RESPONSE_BYTES - 512);
    let mut oversized = old.as_ref().clone();
    oversized.text.push_str(&edit.text.suffix);
    edit.checksum = measure_row(&oversized).expect("measure").1;
    assert!(matches!(edit.expand(revision, old), Err(Error::Protocol)));
}

#[test]
fn edits_require_opt_in_and_a_matching_latest_page_without_questions() {
    for case in [
        "no last row",
        "stale",
        "earlier",
        "question",
        "changed label",
    ] {
        let cache = TranscriptCache::default();
        let Response::Transcript { revision, .. } = cache
            .respond(7, history_page(0, &["a"]), query(None))
            .expect("seed")
        else {
            panic!("expected page")
        };
        let mut read = follow(revision);
        let mut source = history_page(0, &["ab"]);
        match case {
            "no last row" => read = query(Some(revision)),
            "stale" => read = follow(revision.wrapping_add(1)),
            "earlier" => {
                read = TranscriptQuery::Before(1);
                source.total = 2;
            }
            "question" => {
                source.question = Some(QuestionRequest {
                    id: "prompt".into(),
                    blocking: true,
                    questions: vec![],
                })
            }
            _ => Arc::make_mut(&mut source.rows[0]).label = "new".into(),
        }
        let Response::Transcript { page, .. } = cache.respond(7, source, read).expect("respond")
        else {
            panic!("expected a regular page for {case}")
        };
        assert_eq!(page.rows[0].text, "ab");
        assert_eq!(page.question.is_some(), case == "question");
    }
}

#[test]
fn cbor_preserves_status_tags_across_releases() {
    use RunStatus::*;
    for (tag, status) in [
        Draft, Done, Working, Compacting, Retrying, NeedsInput, Waiting, Stopped, Failed, Invalid,
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            minicbor::to_vec(status).expect("status tag"),
            [0x82, tag as u8, 0x80]
        );
    }
}

fn bounded_page(mut source: Transcript<TranscriptItem>) -> Transcript {
    // A window from the middle of a longer transcript.
    source.total = 26;
    let response = TranscriptCache::default()
        .respond(7, source, query(None))
        .expect("project transcript");
    assert!(
        minicbor::to_vec(&response)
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
            prompt: "x".repeat(MAX_RESPONSE_BYTES),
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
        .respond(3, history_page(0, &[&output]), query(None))
        .expect("project");
    let bytes = encode_response(&response);
    assert!(bytes.len() < output.len());
    let Response::Transcript { page, .. } = decode_response(&bytes).expect("decode") else {
        panic!("expected transcript")
    };
    assert_eq!(page.rows[0].text, output);
    let mut trailing = bytes.clone();
    trailing.push(42);
    assert!(matches!(decode_response(&trailing), Err(Error::Protocol)));
    let mut wrong_size = bytes;
    wrong_size[1..5].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(matches!(decode_response(&wrong_size), Err(Error::Protocol)));
    let mut expanded = minicbor::to_vec(&Response::Current).expect("valid response");
    expanded.resize(MAX_RESPONSE_BYTES + 1, b' ');
    let mut oversized = miniz_oxide::deflate::compress_to_vec(&expanded, 1);
    oversized.splice(
        ..0,
        std::iter::once(0).chain((MAX_RESPONSE_BYTES as u32).to_be_bytes()),
    );
    assert!(matches!(decode_response(&oversized), Err(Error::Protocol)));
}

#[test]
fn transcript_updates_keep_only_a_verified_contiguous_prefix() {
    let cache = TranscriptCache::default();
    let read = |first, rows: &[&str], revision| {
        let response = cache
            .respond(7, history_page(first, rows), query(revision))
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
        .respond(7, history_page(8, &["a", "b", "c"]), query(None))
        .expect("first desktop")
    else {
        panic!("expected full page")
    };
    assert!(matches!(
        cache.respond(7, history_page(8, &["a", "b", "c"]), query(Some(a))),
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
        } = cache.respond(7, source, query(revision)).expect("respond")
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

#[test]
fn mobile_receipt_projection_reuses_the_row_until_its_mapping_changes() {
    let cache = TranscriptCache::default();
    let mut source = history_page(0, &["sent"]);
    let item = Arc::make_mut(&mut source.rows[0]);
    item.kind = TranscriptKind::User;
    item.submission_id = Some("receipt".into());
    let original = source.rows[0].clone();
    let read = |client: &str, revision| {
        let mut page = history_page(0, &[]);
        page.total = 1;
        page.rows.push(original.clone());
        let clients = HashMap::from([("receipt".to_owned(), client.to_owned())]);
        let (revision, Response::Transcript { page, .. }) = cache
            .respond_with_receipts(7, page, query(revision), &clients)
            .unwrap()
        else {
            panic!("expected page")
        };
        (revision, page.rows[0].clone())
    };
    let (revision, first) = read("mobile-a", None);
    assert_eq!(first.submission_id.as_deref(), Some("mobile-a"));
    assert!(Arc::ptr_eq(&first, &read("mobile-a", None).1));
    let (next, changed) = read("mobile-b", Some(revision));
    assert_ne!(revision, next);
    assert_eq!(changed.submission_id.as_deref(), Some("mobile-b"));
    assert_eq!(
        read("desktop", Some(next)).1.submission_id.as_deref(),
        Some("receipt")
    );
    assert_eq!(original.submission_id.as_deref(), Some("receipt"));
}
