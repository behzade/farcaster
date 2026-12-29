use super::*;
use TranscriptDisplay::{Document, Preview, Restore};
use farcaster_conversation::viewport_item_matches;
use serde_json::{Value, json};

fn chat(path: &Path, harness: Backend) -> TranscriptSession<'_> {
    TranscriptSession {
        harness,
        path,
        project: path.parent().expect("fixture directory"),
        profile_id: None,
    }
}

fn read_only_store(path: &Path) -> Result<StateStore, Error> {
    Ok(StateStore {
        connection: Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?,
        image_directory: path
            .parent()
            .ok_or("missing database directory")?
            .join("images"),
    })
}

impl StateStore {
    fn save_messages(
        &self,
        session: TranscriptSession<'_>,
        revision: i64,
        messages: &[Value],
    ) -> Result<TranscriptStamp, Error> {
        self.replace_conversation(session, revision, messages, &json!({}))?
            .ok_or_else(|| format!("stale fixture revision {revision}").into())
    }

    fn page(
        &self,
        session: TranscriptSession<'_>,
        mode: TranscriptDisplay,
    ) -> Result<StoredViewport, Error> {
        self.read_display(session, mode)?
            .ok_or_else(|| format!("no page for {}", session.path.display()).into())
    }
}

fn cached_bytes(store: &StateStore) -> rusqlite::Result<Vec<u8>> {
    store
        .connection
        .query_row("SELECT items FROM transcript_viewports", [], |r| r.get(0))
}

// A foreground read can rebuild a page without persisting it. Wait for the writer.
fn wait_for_complete_page(store: &StateStore) -> Result<(), Error> {
    let mut query = store.connection.prepare(
        "SELECT 1 FROM transcript_viewports WHERE from_beginning
         AND json_extract(CAST(items AS TEXT),'$.version')=?1",
    )?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !query.exists([VIEWPORT_VERSION])? {
        assert!(Instant::now() < deadline, "page was not prepared");
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn assert_matches_history(preview: &ConversationState, full: &ConversationState) -> usize {
    let offset = full
        .items
        .len()
        .checked_sub(preview.items.len())
        .expect("preview longer than document");
    assert!(!preview.items.is_empty());
    for (i, item) in preview.items.iter().enumerate() {
        assert!(
            viewport_item_matches(item, &full.items[offset + i]),
            "row {i} at offset {offset}"
        );
    }
    offset
}

fn messages_with_expanded_prefix(first: Value) -> Vec<Value> {
    let mut messages = vec![first];
    for index in 1..80 {
        let role = if index == 20 { "user" } else { "assistant" };
        messages.push(
            json!({"role":role, "content":[{"type":"text", "text":format!("line {index}")}]}),
        );
    }
    messages
}

fn assert_original_tail(page: StoredViewport) {
    assert!(!page.full_document);
    assert_eq!(page.coverage, agents::HistoryCoverage::Suffix);
    assert_eq!(page.content.items.len(), TAIL_MESSAGES);
    assert_eq!(page.content.items[0].text, "line 16");
    assert_eq!(page.content.items[TAIL_MESSAGES - 1].text, "line 79");
}

#[test]
fn oversized_earlier_turn_keeps_the_compact_tail() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let repo = SharedStateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let path = tmp.path().join("thread");
    let session = chat(&path, Backend::Pi);
    let messages = messages_with_expanded_prefix(
        json!({"role":"user", "content":"x".repeat(MAX_VIEWPORT_BYTES + 1)}),
    );
    repo.replace_transcript(session, 0, &messages, &json!({}))?;
    assert_original_tail(
        repo.load_transcript_display(session, Preview)?
            .ok_or("missing saved page")?,
    );
    Ok(())
}

#[test]
fn changed_prefix_images_recover_the_original_tail_before_and_after_preparation()
-> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let path = tmp.path().join("thread");
    let session = chat(&path, Backend::Codex);
    let image = json!({"type":"image","data":"AQID","mimeType":"image/png"});
    let messages = messages_with_expanded_prefix(json!({"role":"user","content":[image,image]}));
    let id = store.save_messages(session, 0, &messages)?.session_id;
    let cached = store.page(session, Preview)?;
    assert!(!cached.full_document);
    assert_eq!(cached.coverage, agents::HistoryCoverage::Complete);
    let attachment = std::fs::read_dir(&store.image_directory)?
        .next()
        .ok_or("missing attachment")??
        .path();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&attachment)?
        .set_len(MAX_INPUT_BYTES as u64 / 8 * 3)?;
    assert_original_tail(store.page(session, Preview)?);

    std::fs::remove_file(attachment)?;
    assert_original_tail(store.page(session, Preview)?);
    store
        .connection
        .execute("DELETE FROM transcript_viewports WHERE session_id=?1", [id])?;
    store.prepare_viewport(id, false)?;
    assert_original_tail(store.page(session, Preview)?);
    assert!(store.read_display(session, Document).is_err());
    Ok(())
}

#[test]
fn inline_receipt_is_checked_against_remaining_body_budget_before_parsing() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let path = tmp.path().join("thread");
    let session = chat(&path, Backend::Pi);
    let half = MAX_VIEWPORT_BYTES / 2;
    let message = json!({"role":"user","submissionId":"oversize","content":"x".repeat(half)});
    let stamp = store.save_messages(session, 0, &[message])?;
    assert!(store.read_display(session, Restore)?.is_some());

    // The image itself fits. Only the JSON containing it exceeds the remaining budget.
    let receipt = json!({"type":"accepted_prompt","submissionId":"oversize","message":"saved","images":[
        {"type":"image","mimeType":"image/png","data":"AQID","extra":"x".repeat(half)}
    ]});
    store.connection.execute(
        "INSERT INTO session_events(session_id,seq,t,schema_version,body) VALUES(?1,1,0,1,?2)",
        params![stamp.session_id, receipt.to_string()],
    )?;
    assert!(store.read_display(session, Restore)?.is_none());
    let full = store.page(session, Document)?;
    assert_eq!(full.content.items[0].images.len(), 1);
    Ok(())
}

#[test]
fn oversized_cached_json_is_rejected_before_deserialization() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let error = store
        .decode_viewport(&vec![b'x'; MAX_VIEWPORT_BYTES + 1])
        .err()
        .ok_or("accepted oversized cached JSON")?;
    assert_eq!(
        error.downcast::<io::Error>()?.kind(),
        io::ErrorKind::FileTooLarge
    );
    Ok(())
}

#[test]
fn transcript_reads_reuse_an_idle_connection_and_allow_an_overlapping_read()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let repo = SharedStateStore::open_at(&tmp.path().join("state.sqlite"))?;
    repo.with_transcript_connection(|store| {
        store
            .connection
            .execute_batch("CREATE TEMP TABLE reused(value)")
            .map_err(|e| e.to_string())
    })?;
    repo.with_transcript_connection(|store| {
        let exists = |store: &StateStore| -> Result<bool, String> {
            store
                .connection
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM sqlite_temp_master WHERE name='reused')",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())
        };
        assert!(exists(store)?);
        assert!(
            repo.1
                .as_ref()
                .is_some_and(|reader| reader.idle_connection.try_lock().is_ok())
        );
        repo.with_transcript_connection(|other| {
            assert!(!exists(other)?);
            Ok(())
        })
    })?;
    Ok(())
}

#[test]
fn prepared_group_keeps_header_and_source_identity_and_omits_expanded_output()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("state.sqlite");
    let repo = SharedStateStore::open_at(&db)?;
    let path = tmp.path().join("thread");
    let s = chat(&path, Backend::Codex);
    let output = "lots of hidden output".repeat(2500);
    let mut msgs = vec![json!({"role":"user","content":"please run checks"})];
    for id in ["one", "two"] {
        msgs.push(json!({"role":"assistant","content":[{"type":"toolCall","name":"bash","id":id,"arguments":{"command":"pwd"},"toolMetadata":{"category":"execute"}}]}));
        msgs.push(
            json!({"role":"toolResult","toolCallId":id,"content":[{"type":"text","text":output}]}),
        );
    }
    msgs.push(json!({"role":"assistant","content":[{"type":"text","text":"all done"}]}));
    assert!(repo.replace_transcript(s, 0, &msgs, &json!({}))?);
    let original = repo.load_transcript(s, None)?.ok_or("missing transcript")?;
    let mut full = ConversationState::default();
    full.replace_history(&original.messages);
    assert!(cached_bytes(&*repo.lock()?)?.len() < 10_000);
    let viewport = repo
        .load_transcript_display(s, Preview)?
        .ok_or("missing saved page")?;
    assert_eq!(viewport.coverage, agents::HistoryCoverage::Complete);
    assert_eq!(viewport.content.items.len(), full.items.len());
    for (preview, source) in viewport.content.items.iter().zip(full.items.iter()) {
        assert!(viewport_item_matches(preview, source));
        assert_eq!(
            preview.tool_execution_state(),
            source.tool_execution_state()
        );
    }
    assert!(!viewport_item_matches(
        &viewport.content.items[1],
        &full.items[2]
    ));
    // A single oversized command still needs its heading.
    msgs.truncate(3);
    msgs[2]["content"][0]["text"] = json!("x".repeat(MAX_VIEWPORT_BYTES + 1));
    assert!(repo.replace_transcript(s, original.revision, &msgs, &json!({}))?);
    full.replace_history(&msgs);
    let viewport = repo
        .load_transcript_display(s, Preview)?
        .ok_or("missing saved page")?;
    let tool = &viewport.content.items[1];
    assert!(tool.tool_output.is_empty());
    let details = tool.tool_details.as_ref().ok_or("missing command")?;
    assert_eq!(details.execution_command().as_deref(), Some("pwd"));
    assert!(viewport_item_matches(tool, &full.items[1]));
    Ok(())
}

#[test]
fn saved_image_rows_share_attachment_files_and_restore_their_original_items()
-> Result<(), Box<dyn std::error::Error>> {
    use base64::Engine as _;
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("state.sqlite");
    let path = tmp.path().join("session");
    let session = chat(&path, Backend::Pi);
    let repo = SharedStateStore::open_at(&db)?;
    let png = include_bytes!("../../../assets/icons/app/icon_128x128.png");
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let image = json!({"type":"image","data":data,"mimeType":"image/png"});
    let messages = [
        json!({"role":"user","content":[{"type":"text","text":"first"},image]}),
        json!({"role":"assistant","content":[{"type":"text","text":"saw it"}]}),
        json!({"role":"user","content":[{"type":"text","text":"same"},image]}),
    ];
    repo.replace_transcript(session, 0, &messages, &json!({}))?;
    let store = repo.lock()?;
    assert!(cached_bytes(&store)?.len() < 3000);
    let images = std::fs::read_dir(&store.image_directory)?.count();
    assert_eq!(images, 1);
    drop(store);
    drop(repo);
    let repo = SharedStateStore::open_at(&db)?;
    let compact = repo
        .load_transcript_display(session, Preview)?
        .ok_or("missing saved page")?;
    let full = repo
        .load_transcript_display(session, Document)?
        .ok_or("missing saved page")?;
    assert!(!compact.full_document);
    assert!(full.full_document);
    assert_eq!(compact.content.items, full.content.items);
    let first = &compact.content.items[0].images[0];
    let last = &compact.content.items[2].images[0];
    assert!(Arc::ptr_eq(first, last));
    assert_eq!(first.bytes(), png);
    Ok(())
}

#[test]
fn saved_presentations_match_full_history_after_upgrade() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("state.sqlite");
    let path = tmp.path().join("thread");
    let session = chat(&path, Backend::Codex);
    let store = StateStore::open_at(&db)?;
    let mut messages: Vec<_> = (0..100)
        .map(|i| json!({"role":"assistant","content":[{"type":"text","text":format!("message {i}")}]}))
        .collect();
    for (ordinal, id) in [(0, "older"), (34, "boundary"), (95, "recent")] {
        messages[ordinal] = json!({"role":"user","submissionId":id,"content":"expanded"});
    }
    messages[96] = json!({"role":"assistant","content":[{"type":"text","text":r#"::browser-complete{title="Checked the window"}"#}]});
    messages[97] = json!({"role":"assistant","content":[{"type":"text","text":"Done at abc1234\n::git-commit{cwd=\"/example\"}"}]});
    messages[98] = json!({"role":"user","content":"expanded"});
    messages[99] = json!({"role":"user","content":"message 99"});
    let id = store.save_messages(session, 0, &messages)?.session_id;
    for (seq, submission, title) in [(1, "older", "$old"), (2, "recent", "$new")] {
        let event = json!({"type":"prompt_presentation","submissionId":submission,
                           "resolved":"expanded","display":title,"invocation":"command"});
        store.connection.execute(
            "INSERT INTO session_events VALUES(?1,?2,0,1,?3)",
            params![id, seq, event.to_string()],
        )?;
    }
    let check = |store: &StateStore| -> Result<(), Error> {
        let page = store.page(session, Preview)?;
        let full = store.page(session, Document)?;
        assert!(!page.full_document);
        assert_eq!(page.coverage, agents::HistoryCoverage::Suffix);
        let offset = assert_matches_history(&page.content, &full.content);
        assert!(offset > 0 && offset < 95);
        assert_eq!(page.content.items[95 - offset].text, "$new");
        assert_eq!(page.content.items[96 - offset].label, "Checked the window");
        let reply = &page.content.items[97 - offset];
        assert_eq!(reply.text, "Done at abc1234");
        let git = reply.git.as_ref().ok_or("Git controls")?;
        assert_eq!(git.commits.as_ref().ok_or("commit link")?, &["abc1234"]);
        assert_eq!(page.content.items[98 - offset].text, "expanded");
        Ok(())
    };
    store.connection.execute_batch(
        "UPDATE transcript_viewports SET items=NULL,event_seq=2;
                                    UPDATE meta SET value='28' WHERE key='schema_version'",
    )?;
    drop(store);
    let store = StateStore::open_at(&db)?;
    check(&store)?;
    store.prepare_viewport(id, false)?;
    check(&store)?;
    let saved = store
        .read_conversation(session, None, false)?
        .ok_or("missing transcript")?;
    assert_eq!(saved.messages[97], messages[97]);
    assert_eq!(
        store.page(session, Restore)?.content.items[97].text,
        "Done at abc1234"
    );
    assert!(!store.can_display_history_tail(&path)?);
    let legacy = json!({"type":"prompt_presentation","resolved":"expanded","display":"legacy","invocation":"command"});
    store.connection.execute(
        "INSERT INTO session_events VALUES(?1,3,0,1,?2)",
        params![id, legacy.to_string()],
    )?;
    let suffix = store.page(session, Preview)?;
    assert_eq!(suffix.coverage, agents::HistoryCoverage::Suffix);
    assert_eq!(suffix.content.items.len(), 1);
    assert_eq!(suffix.content.items[0].text, "message 99");
    let full = store.page(session, Document)?;
    assert_eq!(full.content.items[98].text, "legacy");
    Ok(())
}

#[test]
fn v26_upgrade_rebuilds_the_short_page_without_changing_the_document()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("state.sqlite");
    let path = tmp.path().join("thread");
    let session = chat(&path, Backend::Pi);
    let repo = SharedStateStore::open_at(&db)?;
    let messages: Vec<_> = (0..100)
        .map(|i| {
            json!({
                "role": if i == 0 || i == 82 { "user" } else { "assistant" },
                "content": [{"type":"text","text":format!("message {i}")}],
            })
        })
        .collect();
    repo.replace_transcript(session, 0, &messages, &json!({}))?;
    let original = repo.transcript_stamp(session)?;
    repo.with(|db| db.connection.execute_batch(
        "UPDATE transcript_viewports SET from_beginning=0; UPDATE meta SET value='26' WHERE key='schema_version';"
    ).map_err(|e|e.to_string()))?;
    drop(repo);
    let repo = SharedStateStore::open_at(&db)?;
    wait_for_complete_page(&*repo.lock()?)?;
    let page = repo
        .load_transcript_display(session, Preview)?
        .ok_or("missing saved page")?;
    assert_eq!(page.coverage, agents::HistoryCoverage::Complete);
    assert_eq!(page.content.items.len(), messages.len());
    assert_eq!(repo.transcript_stamp(session)?, original);
    Ok(())
}

#[test]
fn migration_backfills_existing_transcript_and_late_receipt_invalidates_its_viewport()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("state.sqlite");
    let path = tmp.path().join("session");
    let session = chat(&path, Backend::Pi);
    let repo = SharedStateStore::open_at(&db)?;
    repo.replace_transcript(
        session,
        0,
        &[json!({"role":"user","content":"saved before upgrade"})],
        &json!({}),
    )?;
    repo.with(|store|store.connection.execute_batch("DROP TABLE transcript_viewports; UPDATE meta SET value='25' WHERE key='schema_version';").map_err(|e|e.to_string()))?;
    drop(repo);
    let reopened = SharedStateStore::open_at(&db)?;
    let store = reopened.lock()?;
    wait_for_complete_page(&store)?;
    let id = session.find(&store.connection)?.ok_or("missing session")?;
    store.connection.execute(
        "INSERT INTO session_events VALUES(?1,1,0,1,?2)",
        params![id, json!({"type":"session_metrics"}).to_string()],
    )?;
    drop(store);
    assert!(
        !reopened
            .load_transcript_display(session, Preview)?
            .ok_or("missing saved page")?
            .full_document
    );
    let store = reopened.lock()?;
    store.connection.execute(
        "INSERT INTO session_events VALUES(?1,2,0,1,?2)",
        params![
            id,
            json!({"type":"accepted_prompt","submissionId":"new","deliveryTracked":true,"message":"sent locally","images":[]})
                .to_string()
        ],
    )?;
    drop(store);
    assert!(
        reopened
            .load_transcript_display(session, Preview)?
            .is_none()
    );
    let display = reopened
        .load_transcript_display(session, Document)?
        .ok_or("missing saved page")?;
    assert!(display.full_document);
    assert_eq!(
        display.content.items.last().ok_or("missing prompt")?.text,
        "sent locally"
    );
    Ok(())
}

#[test]
fn review_cards_stay_on_compact_viewport_and_v32_upgrade_rebuilds_null_rows()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("state.sqlite");
    let path = tmp.path().join("thread");
    let project = tmp.path();
    let session = chat(&path, Backend::Codex);
    let large_output = "hidden grouped output ".repeat(2_000);
    let solo_output = "solo tool output";
    let native_review = json!({
        "farcaster_review": {
            "version": 1,
            "id": "review-1",
            "project": project,
            "review": {
                "title": "Review title",
                "items": [{"path": "src/main.rs", "note": "Check this"}]
            }
        }
    });
    let hydrated_args = json!({
        "title": "Hydrated review",
        "items": [{"path": "src/lib.rs", "note": "Check hydrated"}]
    });

    let mut messages: Vec<Value> = (0..80)
        .map(|index| {
            json!({
                "role": if index % 2 == 0 { "user" } else { "assistant" },
                "content": [{"type": "text", "text": format!("earlier {index}")}],
            })
        })
        .collect();
    messages.push(json!({"role": "user", "content": "review my changes"}));
    for id in ["g1", "g2"] {
        messages.push(json!({"role": "assistant", "content": [{"type": "toolCall", "name": "bash", "id": id, "arguments": {"command": "ls"}, "toolMetadata": {"category": "execute"}}]}));
        messages.push(json!({"role": "toolResult", "toolCallId": id, "content": [{"type": "text", "text": large_output}]}));
    }
    messages.push(json!({"role": "assistant", "content": [{"type": "toolCall", "name": "mcp__farcaster__submit_review", "id": "rev-native", "arguments": {}}]}));
    messages.push(json!({"role": "toolResult", "toolCallId": "rev-native", "content": [{"type": "text", "text": native_review.to_string()}]}));
    messages.push(json!({"role": "assistant", "content": [{"type": "toolCall", "name": "bash", "id": "solo", "arguments": {"command": "pwd"}, "toolMetadata": {"category": "execute"}}]}));
    messages.push(json!({"role": "toolResult", "toolCallId": "solo", "content": [{"type": "text", "text": solo_output}]}));
    messages.push(json!({"role": "assistant", "content": [{"type": "toolCall", "name": "mcp__farcaster__submit_review", "id": "rev-hydrated", "arguments": hydrated_args}]}));
    messages.push(json!({"role": "toolResult", "toolCallId": "rev-hydrated", "content": [{"type": "text", "text": "ok"}]}));
    messages.push(
        json!({"role": "assistant", "content": [{"type": "text", "text": "Done reviewing."}]}),
    );

    let repo = SharedStateStore::open_at(&db)?;
    assert!(repo.replace_transcript(session, 0, &messages, &json!({}))?);
    let check_compact = |store: &StateStore| -> Result<(), Box<dyn std::error::Error>> {
        let compact = store.page(session, Preview)?;
        let full = store.page(session, Document)?;
        assert!(!compact.full_document);
        assert_eq!(compact.coverage, agents::HistoryCoverage::Suffix);
        assert!(assert_matches_history(&compact.content, &full.content) > 0);
        let by_call = |call_id: &str| {
            compact
                .content
                .items
                .iter()
                .find(|item| item.tool_call_id.as_deref() == Some(call_id))
                .expect("tool item in compact viewport")
        };
        assert!(by_call("g1").tool_output.is_empty());
        assert!(by_call("g2").tool_output.is_empty());
        assert!(farcaster_reviews::artifact::from_item(by_call("rev-native")).is_some());
        assert_eq!(by_call("solo").tool_output, solo_output);
        assert!(
            farcaster_reviews::artifact::hydration_result(by_call("rev-hydrated"), project)
                .is_some()
        );
        Ok(())
    };
    {
        let store = repo.lock()?;
        assert!(cached_bytes(&store)?.len() < large_output.len());
        check_compact(&store)?;
        store.connection.execute_batch(
            "UPDATE transcript_viewports SET items=NULL;
             UPDATE meta SET value='32' WHERE key='schema_version';",
        )?;
    }
    drop(repo);

    let upgraded = StateStore::open_at(&db)?;
    let id = session
        .find(&upgraded.connection)?
        .ok_or("missing upgraded session")?;
    check_compact(&upgraded)?;
    upgraded.prepare_viewport(id, false)?;
    assert!(cached_bytes(&upgraded)?.len() < large_output.len());
    check_compact(&upgraded)?;
    Ok(())
}

#[test]
fn live_changes_do_not_flush_unrelated_repairs_during_rapid_switches() {
    let now = Instant::now();
    let mut pending = Preparation {
        changed: HashSet::from([1, 2]),
        repairs: HashSet::from([2, 3]),
        repair_after: Some(now + REPAIR_QUIET_PERIOD),
        ..Preparation::default()
    };
    let live = pending.take_ready(now).expect("live work is ready");
    assert_eq!(live.changed, HashSet::from([1, 2]));
    assert_eq!(live.repairs, HashSet::from([2]));
    assert_eq!(pending.take_ready(now).err(), Some(REPAIR_QUIET_PERIOD));
    let quiet = pending
        .take_ready(now + REPAIR_QUIET_PERIOD)
        .expect("repairs are ready");
    assert!(quiet.changed.is_empty());
    assert_eq!(quiet.repairs, HashSet::from([3]));
}

#[test]
fn tool_images_keep_attachments_and_identity_on_cached_and_rebuilt_pages() -> Result<(), Error> {
    use base64::Engine as _;
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("chat");
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let session = chat(&path, Backend::Codex);
    let png = include_bytes!("../../../assets/icons/app/icon_128x128.png");
    let data = base64::engine::general_purpose::STANDARD.encode(png);
    let mut messages = messages_with_expanded_prefix(json!({"role":"user","content":"start"}));
    messages.truncate(TAIL_MESSAGES);
    for name in ["first", "second", "solo"] {
        if name == "solo" {
            messages.push(json!({"role":"user","content":"another screenshot"}));
        }
        messages.push(json!({"role":"assistant","content":[
            {"type":"toolCall","id":name,"name":"bash","arguments":{"command":"ls"}}
        ]}));
        messages.push(json!({"role":"toolResult","toolCallId":name,"content":[
            {"type":"image","mimeType":"image/png","data":data}
        ]}));
    }
    store.save_messages(session, 0, &messages)?;
    let full = store.page(session, Document)?;
    assert!(!std::str::from_utf8(&cached_bytes(&store)?)?.contains(&data));
    // Keep asynchronous repair from racing the next corrupt input.
    let reader = read_only_store(&tmp.path().join("state.sqlite"))?;
    for state in [
        "",
        "UPDATE transcript_viewports SET revision=revision-1",
        "UPDATE transcript_viewports SET revision=revision+1,items=NULL",
        "UPDATE transcript_viewports SET items=x'00'",
        "UPDATE transcript_viewports SET items=zeroblob(1048577)",
        "DELETE FROM transcript_viewports",
    ] {
        store.connection.execute_batch(state)?;
        let page = reader.page(session, Preview)?;
        assert!(!page.full_document);
        assert_eq!(page.stamp, full.stamp);
        let offset = assert_matches_history(&page.content, &full.content);
        // Only the current cache contains the expanded prefix.
        assert_eq!(offset == 0, state.is_empty(), "{state}");
        let last = page.content.items.last().ok_or("missing screenshot")?;
        let details = last.tool_details.as_ref().ok_or("missing command")?;
        assert_eq!(last.images[0].bytes(), png);
        assert_eq!(details.execution_command().as_deref(), Some("ls"));
    }
    Ok(())
}

#[test]
fn preview_shrinks_for_large_input_or_output_and_never_skips_the_latest() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("chat");
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let session = chat(&path, Backend::Pi);
    let mut messages = messages_with_expanded_prefix(json!({"role":"user","content":"start"}));
    for (revision, bytes) in [MAX_VIEWPORT_BYTES + 1, MAX_INPUT_BYTES + 1]
        .into_iter()
        .enumerate()
    {
        messages[70]["content"][0]["text"] = json!("x".repeat(bytes));
        store.save_messages(session, revision as i64, &messages)?;
        let page = store.page(session, Preview)?;
        assert_eq!(page.coverage, agents::HistoryCoverage::Suffix);
        assert!(page.content.items.len() <= 9);
        assert!(store.read_display(session, Restore)?.is_none());
        assert_eq!(
            page.content.items.last().ok_or("missing reply")?.text,
            "line 79"
        );
    }
    messages.truncate(71);
    store.save_messages(session, 2, &messages)?;
    assert!(store.read_display(session, Preview)?.is_none());
    let full = store.page(session, Document)?;
    assert_eq!(full.content.items.len(), 71);
    Ok(())
}

#[test]
fn old_pages_repair_in_place_without_orphaning_a_tool_at_the_cut() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("chat");
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let session = chat(&path, Backend::Codex);
    let mut messages = messages_with_expanded_prefix(json!({"role":"user","content":"start"}));
    messages[15] = json!({"role":"assistant","content":[{"type":"toolCall","id":"call","name":"read","arguments":{"path":"file"}}]});
    messages[16] = json!({"role":"toolResult","toolCallId":"call","content":[{"type":"text","text":"read"}],
               "farcasterToolCall":{"type":"toolCall","id":"call"}});
    // A standalone result with its own call belongs in the suffix.
    messages[18] = json!({"role":"toolResult","toolCallId":"solo","content":"done",
        "farcasterToolCall":{"type":"toolCall","id":"solo","name":"read","arguments":{"path":"other"}}});
    let stamp = store.save_messages(session, 0, &messages)?;
    let full = store.page(session, Document)?;
    let restore = store.page(session, Restore)?;
    assert_eq!(restore.content.items, full.content.items);
    // Previous versions included the whole turn but lacked the version field.
    let mut legacy: Value = serde_json::from_slice(&cached_bytes(&store)?)?;
    legacy
        .as_object_mut()
        .ok_or("invalid page")?
        .remove("version");
    store.connection.execute(
        "UPDATE transcript_viewports SET items=?1",
        [serde_json::to_vec(&legacy)?],
    )?;
    let cold = store.page(session, Preview)?;
    assert_eq!(cold.stamp, stamp);
    assert_eq!(cold.coverage, agents::HistoryCoverage::Suffix);
    assert_eq!(cold.content.items[0].text, "line 17");
    assert_eq!(cold.content.items[1].tool_call_id.as_deref(), Some("solo"));
    assert_matches_history(&cold.content, &full.content);
    wait_for_complete_page(&store)?;
    let warm = store.page(session, Preview)?;
    assert_eq!(warm.stamp, stamp);
    assert_eq!(warm.coverage, agents::HistoryCoverage::Complete);
    assert_eq!(assert_matches_history(&warm.content, &full.content), 0);
    Ok(())
}

#[test]
fn activity_groups_keep_their_prompt_when_shrinking_or_extending_a_page() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("chat");
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let session = chat(&path, Backend::Codex);
    let mut messages = vec![
        json!({"role":"user","content":"x".repeat(MAX_VIEWPORT_BYTES + 1)}),
        json!({"role":"user","content":"start"}),
    ];
    for index in 0..TAIL_MESSAGES {
        messages.push(json!({"role":"assistant","content":[{"type":"toolCall","id":index.to_string(),"name":"read"}]}));
    }
    // Dropping the large prompt should keep the next turn intact.
    store.save_messages(session, 0, &messages[..TAIL_MESSAGES])?;
    let page = store.page(session, Preview)?;
    assert_eq!(page.coverage, agents::HistoryCoverage::Suffix);
    assert_eq!(page.content.items[0].text, "start");
    assert_eq!(page.content.items.len(), TAIL_MESSAGES - 1);

    // On a miss, the late result needs its call just outside the cold window.
    messages.push(json!({"role":"toolResult","toolCallId":"0","content":"done"}));
    store.save_messages(session, 1, &messages[1..])?;
    store
        .connection
        .execute_batch("DELETE FROM transcript_viewports")?;
    let page = store.page(session, Preview)?;
    assert_eq!(page.coverage, agents::HistoryCoverage::Complete);
    let full = store.page(session, Document)?;
    assert_eq!(assert_matches_history(&page.content, &full.content), 0);
    Ok(())
}

#[test]
fn stored_file_deletions_match_across_preview_restore_and_document() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("chat");
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let session = chat(&path, Backend::Codex);
    let changes = json!([
        {"path":"fix.patch","kind":{"type":"delete"},"diff":"@@ -1 +1 @@\n-old\n+new\n"},
        {"path":"old.rs","kind":{"type":"delete"},"diff":"last line"}
    ]);
    let mut call = json!({
        "type":"toolCall","id":"patch","name":"edit",
        "arguments":{"path":"fix.patch","changes":changes},
        "toolMetadata":{"category":"change","targets":["fix.patch","old.rs"],
                        "native":{"type":"fileChange","changes":changes}}
    });
    // The second file already has a patch. Only the first needs conversion.
    call["arguments"]["changes"][1]["diff"] =
        json!("@@ -1,1 +0,0 @@\n-last line\n\\ No newline at end of file\n");
    let messages = [
        json!({"role":"user","content":"remove files"}),
        json!({"role":"toolResult","toolCallId":"patch","toolName":"edit",
               "content":"Applied patch","farcasterToolCall":call}),
    ];
    store.save_messages(session, 0, &messages)?;
    wait_for_complete_page(&store)?;
    let full = store.page(session, Document)?;
    let item = &full.content.items[1];
    let presentation = item.tool_presentation.as_ref().ok_or("missing counts")?;
    assert_eq!(presentation.counts(), (0, 4));
    let details = item.tool_details.as_ref().ok_or("missing edit details")?;
    assert_eq!(
        details.metadata.native.as_ref(),
        Some(&call["toolMetadata"]["native"])
    );
    for mode in [Preview, Restore] {
        let page = store.page(session, mode)?;
        assert_eq!(assert_matches_history(&page.content, &full.content), 0);
    }
    Ok(())
}

#[test]
fn prepared_edits_keep_the_whole_group_without_repeating_file_contents() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("chat");
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let session = chat(&path, Backend::Pi);
    let mut messages = vec![json!({"role":"user","content":"update the files"})];
    let file = "x".repeat(MAX_INPUT_BYTES / 9);
    for i in 0..10 {
        messages.push(json!({"role":"assistant","content":[
            {"type":"toolCall","id":i.to_string(),"name":"write","arguments":{"path":"src/main.rs","content":file}}
        ]}));
        messages.push(
            json!({"role":"toolResult","toolCallId":i.to_string(),"content":"ok",
            "details":{"diff":"@@ -1 +1 @@\n-old\n+new","firstChangedLine":1}}),
        );
    }
    // The last result refers to a call beyond the foreground byte budget.
    let delayed = messages.remove(2);
    messages.push(delayed);
    store.save_messages(session, 0, &messages)?;
    store
        .connection
        .execute_batch("UPDATE transcript_viewports SET items=NULL")?;
    assert!(store.read_display(session, Preview)?.is_none());
    wait_for_complete_page(&store)?;
    assert!(cached_bytes(&store)?.len() < 32 * 1024);
    let preview = store.page(session, Preview)?;
    assert_eq!(preview.coverage, agents::HistoryCoverage::Complete);
    assert_eq!(preview.content.items.len(), 11);
    let full = store.page(session, Document)?;
    assert_eq!(assert_matches_history(&preview.content, &full.content), 0);
    let item = &preview.content.items[1];
    assert_eq!(
        item.tool_presentation,
        full.content.items[1].tool_presentation
    );
    let details = item.tool_details.as_ref().ok_or("missing edit details")?;
    assert_eq!(details.metadata.targets, ["src/main.rs"]);
    assert_eq!(
        details.result.as_ref().ok_or("missing edit result")?["details"]["diff"],
        "@@ -1 +1 @@\n-old\n+new"
    );
    Ok(())
}

#[test]
fn a_single_message_can_exceed_the_item_limit() -> Result<(), Error> {
    let tmp = tempfile::tempdir()?;
    let path = tmp.path().join("chat");
    let store = StateStore::open_at(&tmp.path().join("state.sqlite"))?;
    let session = chat(&path, Backend::Pi);
    let blocks = (0..=MAX_VIEWPORT_ITEMS)
        .map(|i| json!({"type":"text","text":i.to_string()}))
        .collect::<Vec<_>>();
    let messages = [json!({"role":"assistant","content":blocks})];
    store.save_messages(session, 0, &messages)?;
    assert!(store.read_display(session, Restore)?.is_none());
    let page = store.page(session, Preview)?;
    assert_eq!(page.coverage, agents::HistoryCoverage::Suffix);
    assert_eq!(page.content.items.len(), MAX_VIEWPORT_ITEMS);
    assert_eq!(page.content.items[0].text, "1");
    Ok(())
}

#[test]
#[ignore = "measures existing isolated transcripts from FARCASTER_TRANSCRIPT_BENCH_DB"]
fn measure_stored_viewport_decode_on_isolated_transcripts() -> Result<(), Box<dyn std::error::Error>>
{
    let path = PathBuf::from(std::env::var("FARCASTER_TRANSCRIPT_BENCH_DB")?);
    let store = read_only_store(&path)?;
    for row in StateStore::read_cached_sessions(&store.connection, None)?
        .into_iter()
        .filter(|row| row.has_local_transcript)
    {
        let session = TranscriptSession {
            harness: row.harness,
            path: &row.path,
            project: &row.project,
            profile_id: row.profile_id.as_deref(),
        };
        let id = row.app_session_id;
        let tx = store.connection.unchecked_transaction()?;
        let total = store.transcript_head(id)?.ok_or("missing document")?.total;
        let before = Instant::now();
        let page = store.prepare_page(
            &tx,
            id,
            total,
            ViewportInput::Cache,
            &row.project,
            Some(row.harness),
        )?;
        let build = before.elapsed();
        tx.commit()?;
        let mut elapsed = Vec::new();
        let mut displayed = None;
        for _ in 0..5 {
            let before = Instant::now();
            let display = store.read_display(session, Preview)?;
            elapsed.push(before.elapsed());
            displayed = display;
        }
        elapsed.sort();
        let bytes = page.as_ref().map_or(0, |p| p.bytes.len());
        let before = Instant::now();
        let prepared = page.map(|p| store.decode_viewport(&p.bytes)).transpose()?;
        let decode = prepared.as_ref().map(|_| before.elapsed());
        let items = displayed.as_ref().map_or(0, |d| d.content.items.len());
        // Include misses in the report. Compare both paths outside the timed section.
        let full = store.page(session, Document)?;
        if let Some(page) = displayed {
            assert!(!page.full_document, "unbounded preview for {id}");
            assert_matches_history(&page.content, &full.content);
        }
        if let Some(body) = prepared {
            assert_matches_history(&body.into_content().0, &full.content);
        }
        use std::io::Write as _;
        writeln!(
            std::io::stdout().lock(),
            "viewport bench id={id} messages={total} page={items} cache_bytes={bytes} build={build:?} display={:?} prepared_decode={decode:?}",
            elapsed[2],
        )?;
    }
    Ok(())
}
