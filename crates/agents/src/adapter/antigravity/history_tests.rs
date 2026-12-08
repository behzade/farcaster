use super::*;

fn text(role: &str, value: &str) -> Value {
    json!({"role":role,"content":[{"type":"text","text":value}]})
}

const LOG: &str = r#"{"step_index":0,"type":"USER_INPUT","status":"DONE","content":"<USER_REQUEST>\nhi\n</USER_REQUEST>\n<ADDITIONAL_METADATA>hidden</ADDITIONAL_METADATA>"}
{"step_index":1,"type":"PLANNER_RESPONSE","status":"DONE","content":"I’ll check."}
{"step_index":2,"type":"USER_INPUT","status":"DONE","content":"<USER_REQUEST>\nDid you finish?\n</USER_REQUEST>"}
{"step_index":3,"type":"PLANNER_RESPONSE","status":"DONE","thinking":"not chat text"}
{"step_index":4,"type":"PLANNER_RESPONSE","status":"DONE","content":"Here’s the report."}
"#;

#[test]
fn recovers_missing_turns_without_replacing_rich_replay() {
    let home = tempfile::tempdir().unwrap();
    let logs = home
        .path()
        .join("antigravity-cli/brain/session-1/.system_generated/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("transcript_full.jsonl"), LOG).unwrap();
    let tool = json!({"role":"assistant","content":[{"type":"toolCall","id":"one","name":"read"}]});
    let prefix = vec![text("user", "hi"), tool, text("assistant", "I’ll check.")];
    let mut replay = crate::DiscoveredHistory {
        messages: Arc::new(prefix.clone()),
        model: Some((crate::Backend::Antigravity.into(), "gemini".into())),
        thinking_level: None,
        prompt_deliveries: None,
    };
    recover_text_tail(home.path(), "antigravity-cli", "session-1", &mut replay);
    assert_eq!(replay.messages[..prefix.len()], prefix);
    assert_eq!(
        replay.messages[prefix.len()..],
        [
            text("user", "Did you finish?"),
            text("assistant", "Here’s the report.")
        ]
    );
    assert!(replay.model.is_some());
    let restored = Arc::clone(&replay.messages);
    recover_text_tail(home.path(), "antigravity-cli", "session-1", &mut replay);
    assert!(Arc::ptr_eq(&restored, &replay.messages));
}

#[test]
fn rejects_divergent_reordered_or_malformed_native_history() {
    let prefix = [text("user", "hi"), text("assistant", "I’ll check.")];
    assert!(missing_text_tail(LOG.as_bytes(), &[]).is_none());
    assert!(missing_text_tail(LOG.as_bytes(), &[text("user", "different branch")]).is_none());
    assert!(
        missing_text_tail(
            LOG.replacen("step_index\":4", "step_index\":2", 1)
                .as_bytes(),
            &prefix
        )
        .is_none()
    );
    assert!(missing_text_tail(format!("{LOG}{{\"unfinished\":").as_bytes(), &prefix).is_none());
    assert!(
        missing_text_tail(
            LOG.as_bytes(),
            &[
                prefix[0].clone(),
                prefix[1].clone(),
                text("user", "Did you finish?"),
                text("assistant", "Here’s the report."),
                text("user", "newer")
            ]
        )
        .is_none()
    );
}
