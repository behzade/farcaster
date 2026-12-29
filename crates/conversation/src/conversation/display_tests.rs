use super::*;

#[test]
fn mobile_invocation_marks_only_resolved_skills_and_omits_their_bodies() {
    let mut conversation = crate::ConversationState::default();
    let display = "Use $skill:review, then $other. Cost $100.";
    conversation.push_local_invocation(
        display.into(),
        0,
        r#"<skill name="review">private instructions</skill>"#.into(),
    );
    let row = Row::from_item(0, &conversation.items[0]);
    assert_eq!(row.text, display);
    assert_eq!(
        row.html.as_deref(),
        Some("<p>Use <code>$skill:review</code>, then $other. Cost $100.</p>")
    );
    assert!(row.output.is_empty());
}

#[test]
fn activity_tool_projects_review_state_and_the_presented_path() {
    let mut conversation = crate::ConversationState::default();
    conversation.reduce(&serde_json::json!({
        "type": "tool_execution_start", "toolCallId": "edit", "toolName": "edit",
        "args": {"file_path": "src/main.rs", "diff": "-old\n+one\n+two"},
    }));
    conversation.reduce(&serde_json::json!({
        "type": "tool_review_changed", "toolCallId": "edit", "state": "reviewing",
    }));
    let row = Row::from_item(0, &conversation.items[0]);
    let tool = row.tool.expect("tool");
    assert_eq!(tool.status, Some(ActivityToolStatus::AwaitingApproval));
    assert_eq!(tool.targets, ["src/main.rs"]);
    assert!(!row.text.contains("src/main.rs"));
    assert_eq!((tool.additions, tool.deletions), (Some(2), Some(1)));
    conversation.reduce(&serde_json::json!({
        "type": "tool_review_changed", "toolCallId": "edit", "state": "blocked",
        "detail": "Approval declined.",
    }));
    let row = Row::from_item(0, &conversation.items[0]);
    let tool = row.tool.as_ref().expect("tool");
    assert_eq!(tool.status, Some(ActivityToolStatus::Rejected));
    assert_eq!(tool.review_detail.as_deref(), Some("Approval declined."));
    let restored = TranscriptItem::from(row);
    assert_eq!(restored.tool_review, conversation.items[0].tool_review);
    assert_eq!(
        restored.tool_presentation,
        conversation.items[0].tool_presentation
    );
}
