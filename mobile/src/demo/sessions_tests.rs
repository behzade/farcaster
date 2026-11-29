use farcaster_conversation::TranscriptKind;

use super::*;

#[test]
fn showcase_session_includes_thinking_tools_markdown_and_rtl() {
    let showcase = DemoSession::new_showcase();
    assert!(
        showcase
            .conversation
            .items
            .iter()
            .any(|item| item.kind == TranscriptKind::Thinking)
    );
    assert!(
        showcase
            .conversation
            .items
            .iter()
            .any(|item| item.kind == TranscriptKind::Tool)
    );
    assert!(
        showcase
            .conversation
            .items
            .iter()
            .any(|item| crate::rtl::is_rtl_paragraph(&item.complete_text()))
    );
}

#[test]
fn submitting_a_local_message_appends_user_and_streams_demo_reply() {
    let mut store = SessionStore::new(0, None);
    store.create_local_session();
    assert_eq!(store.active_session().conversation.items.len(), 0);

    store
        .active_session_mut()
        .submit_user_message("Show a Rust snippet");
    assert_eq!(store.active_session().title, "Show a Rust snippet");
    assert!(store.active_session().is_streaming());

    let mut steps = 0;
    while store.active_session().is_streaming() && steps < 200 {
        let (_, more) = store.active_session_mut().advance_stream();
        steps += 1;
        if !more {
            break;
        }
    }
    assert!(!store.active_session().is_streaming());
    assert!(store.active_session().conversation.items.len() >= 3);
    assert!(
        store
            .active_session()
            .conversation
            .items
            .last()
            .is_some_and(|item| item.complete_text().contains("```rust"))
    );
}
