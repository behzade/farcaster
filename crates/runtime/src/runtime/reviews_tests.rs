use super::*;

fn review_arguments() -> Value {
    json!({
        "title": "Review README",
        "items": [
            {"path": "README.md", "start_line": 1, "end_line": 8, "note": "Title and icon"},
            {"path": "README.md", "start_line": 35, "end_line": 46, "note": "Docs range"}
        ]
    })
}

fn snapshot(project: &std::path::Path, state: ConversationState) -> RuntimeSnapshot {
    RuntimeSnapshot {
        harness: Some(Backend::Cursor),
        project: project.into(),
        selected_session: Some(project.join("session-locators/cursor-cli/native")),
        conversation: Arc::new(state),
        ..Default::default()
    }
}

fn cards(snapshot: &RuntimeSnapshot) -> usize {
    snapshot
        .transcript_presentation()
        .items
        .iter()
        .filter(|item| artifact::from_item(item).is_some())
        .count()
}

fn replayed_review_history(arguments: &Value) -> ConversationState {
    let mut state = ConversationState::default();
    state.replace_history(&[
        json!({"role":"user","content":[{"type":"text","text":"use submit review on readme"}]}),
        json!({
            "role":"assistant",
            "content":[{"type":"toolCall","id":"replay-0-5","name":"farcaster: submit_review","arguments":arguments}]
        }),
        json!({"role":"toolResult","toolCallId":"replay-0-5","isError":false,
            "content":[{"type":"text","text":"The review was submitted successfully."}]}),
        json!({"role":"assistant","content":[{"type":"text","text":"Submitted the review card."}]}),
    ]);
    state
}

fn apply_snapshot(snapshot: &mut RuntimeSnapshot) {
    ReviewProjection::default().apply(snapshot);
}

#[test]
fn replayed_submit_rows_render_the_review_from_their_own_arguments() -> Result<(), String> {
    let temp = tempfile::tempdir().expect("project");
    let mut snapshot = snapshot(temp.path(), replayed_review_history(&review_arguments()));
    apply_snapshot(&mut snapshot);
    assert_eq!(cards(&snapshot), 1, "the replayed row renders the card");
    let document = snapshot.transcript_presentation();
    let item = document
        .items
        .iter()
        .find(|item| artifact::from_item(item).is_some())
        .expect("hydrated review row");
    let artifact = artifact::from_item(item).expect("hydrated artifact");
    assert_eq!(artifact.review.title, "Review README");
    assert_eq!(artifact.review.items.len(), 2);
    assert_eq!(artifact.project, temp.path());
    Ok(())
}

#[test]
fn nested_farcaster_proxy_arguments_render_the_review() -> Result<(), String> {
    let temp = tempfile::tempdir().expect("project");
    let nested = json!({
        "providerIdentifier": "farcaster",
        "toolName": "submit_review",
        "args": review_arguments()
    });
    let mut snapshot = snapshot(temp.path(), replayed_review_history(&nested));
    apply_snapshot(&mut snapshot);
    assert_eq!(cards(&snapshot), 1);
    Ok(())
}

#[test]
fn live_rows_with_their_own_artifact_render_without_hydration() -> Result<(), String> {
    let temp = tempfile::tempdir().expect("project");
    let mut state = ConversationState::default();
    state.reduce(&json!({
        "type":"tool_execution_start","toolCallId":"live","toolName":"submit_review",
        "args":{"title":"Review README","items":[{"path":"README.md","note":"Inspect"}]}
    }));
    state.reduce(&json!({
        "type":"tool_execution_end","toolCallId":"live","isError":false,
        "result":{"farcaster_review":{"id":"live","version":1,"project":temp.path(),
            "review":{"title":"Review README","items":[{"path":"README.md","note":"Inspect"}]}}}
    }));
    let mut snapshot = snapshot(temp.path(), state);
    apply_snapshot(&mut snapshot);
    assert_eq!(cards(&snapshot), 1);
    assert!(Arc::ptr_eq(
        snapshot.conversation.items.get(0).expect("tool row"),
        snapshot
            .transcript_presentation()
            .items
            .get(0)
            .expect("presentation tool row")
    ));
    Ok(())
}

#[test]
fn failed_review_rows_render_as_plain_tool_rows() -> Result<(), String> {
    let temp = tempfile::tempdir().expect("project");
    let mut state = ConversationState::default();
    state.reduce(&json!({
        "type":"tool_execution_start","toolCallId":"failed","toolName":"submit_review",
        "args":{"title":"Review README","items":[{"path":"README.md","note":"Inspect"}]}
    }));
    state.reduce(&json!({
        "type":"tool_execution_end","toolCallId":"failed","result":{"error":"no caller"},"isError":true
    }));
    let mut snapshot = snapshot(temp.path(), state);
    apply_snapshot(&mut snapshot);
    assert_eq!(cards(&snapshot), 0);
    Ok(())
}

#[test]
fn streaming_rebuilds_only_the_changed_suffix_and_keeps_runs() -> Result<(), String> {
    let temp = tempfile::tempdir().expect("project");
    let mut state = ConversationState::default();
    let prompt = state.push_local_user("Review".into(), 0, false);
    state.bind_submitted_prompt("turn", &prompt);
    state.begin_run();
    message(&mut state, "Streaming");
    let mut snapshot = snapshot(temp.path(), state);
    let mut projection = ReviewProjection::default();
    projection.apply(&mut snapshot);
    let previous = snapshot.transcript_presentation();
    let last = snapshot.conversation.items.len() - 1;
    let mut tail = snapshot.conversation.items[last].as_ref().clone();
    tail.text.push_str(" delta");
    Arc::make_mut(&mut snapshot.conversation)
        .items
        .set(last, Arc::new(tail));
    projection.apply(&mut snapshot);
    let active = snapshot.transcript_presentation();
    assert_eq!(active.items.changed_since(&previous.items), Some(last));
    assert!(Arc::ptr_eq(&previous.items[0], &active.items[0]));
    assert_eq!(cards(&snapshot), 0);
    projection.apply(&mut snapshot);
    assert!(Arc::ptr_eq(&active, &snapshot.transcript_presentation()));
    Arc::make_mut(&mut snapshot.conversation).settle_run();
    projection.apply(&mut snapshot);
    let settled = snapshot.transcript_presentation();
    assert!(active.items.shares_storage(&settled.items));
    assert_eq!(active.active_start, Some(1));
    assert_eq!(settled.active_start, None);
    assert_eq!(settled.completed_runs.last(), Some(&(1..last + 1)));
    assert!(Arc::ptr_eq(
        &settled.completed_runs,
        &snapshot.conversation.completed_runs
    ));
    Ok(())
}

#[test]
fn edits_keep_hydrated_rows_until_the_project_or_source_changes() {
    let mut snapshot = snapshot(
        std::path::Path::new("/first"),
        replayed_review_history(&review_arguments()),
    );
    let mut projection = ReviewProjection::default();
    projection.apply(&mut snapshot);
    let before = snapshot.transcript_presentation();
    let index = before
        .items
        .position(|row| artifact::from_item(row).is_some())
        .expect("hydrated review in the original project");
    let last = before.items.len() - 1;
    assert!(last > index);
    Arc::make_mut(&mut snapshot.conversation).items.remove(last);
    projection.apply(&mut snapshot);
    let shorter = snapshot.transcript_presentation();
    assert_eq!(shorter.items.len(), last);
    assert!(Arc::ptr_eq(&before.items[index], &shorter.items[index]));

    snapshot.project = "/second".into();
    projection.apply(&mut snapshot);
    let moved = snapshot.transcript_presentation();
    assert_eq!(
        artifact::from_item(&moved.items[index])
            .expect("hydrated review in the new project")
            .project,
        snapshot.project
    );

    let mut replacement = ConversationState::default();
    for i in 0..last {
        replacement.push_local_user(format!("new {i}"), 0, false);
    }
    snapshot.conversation = Arc::new(replacement);
    projection.apply(&mut snapshot);
    assert_eq!(
        snapshot.transcript_presentation().items,
        snapshot.conversation.items
    );
}

#[test]
fn a_replay_that_later_regains_its_result_rehydrates_away() -> Result<(), String> {
    let temp = tempfile::tempdir().expect("project");
    let arguments = review_arguments();
    let state = replayed_review_history(&arguments);
    let mut snapshot = snapshot(temp.path(), state);
    apply_snapshot(&mut snapshot);
    assert_eq!(cards(&snapshot), 1);
    let tool_index = snapshot
        .conversation
        .items
        .position(|item| item.tool_details.is_some())
        .expect("tool row");
    let mut row = snapshot.conversation.items[tool_index].as_ref().clone();
    let details = Arc::make_mut(row.tool_details.as_mut().expect("details"));
    details.result = Some(
        json!({"content":[{"type":"text","text":serde_json::to_string(&json!({
        "farcaster_review":{"id":"late","version":1,"project":temp.path(),"review":{"title":"Review README","items":[{"path":"README.md","note":"Inspect"}]}}
    })).unwrap()}]}),
    );
    details.state = crate::conversation::ToolExecutionState::Succeeded;
    Arc::make_mut(&mut snapshot.conversation)
        .items
        .set(tool_index, Arc::new(row));
    apply_snapshot(&mut snapshot);
    assert_eq!(cards(&snapshot), 1, "no duplicate review rows");
    Ok(())
}

#[test]
fn the_real_cursor_replay_payload_renders_the_review() -> Result<(), String> {
    let temp = tempfile::tempdir().expect("project");
    let spec = json!({
        "title": "README review debug",
        "items": [
            {"path": "README.md", "start_line": 1, "end_line": 8, "note": "Title, icon, and hero screenshot."},
            {"path": "README.md", "start_line": 35, "end_line": 46, "note": "submit_review docs."}
        ]
    });
    let mut call = json!({
        "type": "toolCall",
        "id": "replay-0-5",
        "name": "farcaster: submit_review",
        "arguments": {
            "providerIdentifier": "farcaster",
            "toolName": "submit_review",
            "args": spec
        }
    });
    call["toolMetadata"] = json!({
        "category": "other",
        "native": {
            "sessionUpdate": "tool_call",
            "toolCallId": "replay-0-5",
            "title": "farcaster: submit_review",
            "kind": "other",
            "status": "pending",
            "rawInput": {
                "providerIdentifier": "farcaster",
                "toolName": "submit_review",
                "args": spec
            }
        }
    });
    let mut state = ConversationState::default();
    state.replace_history(&[
        json!({"role":"user","content":[{"type":"text","text":"use submit review on readme, I wanna debug sth"}]}),
        json!({"role":"assistant","content":[call]}),
        json!({"role":"toolResult","toolCallId":"replay-0-5","isError":false,
            "content":[{"type":"text","text":"{\"success\":true}"}]}),
        json!({"role":"assistant","content":[{"type":"text","text":"Submitted a review."}]}),
    ]);
    let mut snapshot = snapshot(temp.path(), state);
    ReviewProjection::default().apply(&mut snapshot);
    assert_eq!(
        cards(&snapshot),
        1,
        "the real replayed payload renders the review"
    );
    Ok(())
}

#[test]
fn the_prompt_wrapped_update_arguments_render_the_review() -> Result<(), String> {
    let temp = tempfile::tempdir().expect("project");
    let mut state = ConversationState::default();
    state.replace_history(&[
        json!({
            "role":"assistant",
            "content":[{"type":"toolCall","id":"tool-1","name":"farcaster: submit_review",
                "arguments":{"arguments":{"title":"Review README.md","items":[
                    {"path":"README.md","start_line":1,"end_line":25,
                     "note":"Review project overview and features in README.md"}]},
                    "prompt":"Submitting review on README.md"}
            }]
        }),
        json!({"role":"toolResult","toolCallId":"tool-1","isError":false,
            "content":[{"type":"text","text":"The review was submitted successfully."}]}),
    ]);
    let mut snapshot = snapshot(temp.path(), state);
    ReviewProjection::default().apply(&mut snapshot);
    assert_eq!(cards(&snapshot), 1, "prompt-wrapped arguments render");
    Ok(())
}

fn message(state: &mut ConversationState, text: &str) {
    let message = json!({"role":"assistant","content":[{"type":"text","text":text}]});
    state.reduce(&json!({"type":"message_start","message":message}));
    state.reduce(&json!({"type":"message_end","message":message}));
}
