use super::*;
use crate::agents::DeliveryStatus;
use crate::sessions::{ComposerSnapshot, HistoryNavigation};
use std::sync::Arc;

fn previous_prompt(sessions: &mut ComposerSessions) -> String {
    sessions
        .previous_history(Default::default())
        .expect("previous prompt")
        .text
}

#[test]
fn streaming_and_late_receipts_preserve_the_queued_prompt_and_draft() {
    let mut sessions = ComposerSessions::for_test("a".into());
    let mut history = PromptHistory::default();
    let mut conversation = ConversationState::default();
    let first = conversation.push_local_user("first".into(), 0, false);
    conversation.bind_submitted_prompt_with_evidence("one", &first, true);
    conversation.begin_run();
    assert_eq!(
        conversation.record_prompt_delivery("one", None, DeliveryStatus::Accepted),
        Some(0)
    );
    history.sync(&mut sessions, &conversation);
    sessions.record_submission("a", "queued");
    let draft = ComposerSnapshot::new("unsent".into(), 2, 2..5);
    let recalled = sessions
        .previous_history(draft.clone())
        .expect("queued follow-up");
    assert_eq!(recalled.text, "queued");

    conversation.push_extension_notice("working".into());
    history.sync(&mut sessions, &conversation);
    assert_eq!(
        conversation.record_prompt_delivery("one", None, DeliveryStatus::Delivered),
        Some(0)
    );
    history.sync(&mut sessions, &conversation);

    // Missing a publication forces a full history read.
    conversation.push_extension_notice("more".into());
    let _skipped = conversation.clone();
    conversation.push_extension_notice("done".into());
    history.sync(&mut sessions, &conversation);
    assert_eq!(
        sessions.navigate_history("down", recalled),
        HistoryNavigation::Handled(Some(draft))
    );
    assert_eq!(previous_prompt(&mut sessions), "queued");
    assert_eq!(previous_prompt(&mut sessions), "first");

    conversation.push_local_user("next".into(), 0, false);
    history.sync(&mut sessions, &conversation);
    assert_eq!(previous_prompt(&mut sessions), "next");
}

#[test]
fn replacing_an_earlier_prompt_and_removing_the_latest_refresh_history() {
    let mut sessions = ComposerSessions::for_test("a".into());
    let mut history = PromptHistory::default();
    let mut conversation = ConversationState::default();
    let original = conversation.push_local_user("first".into(), 0, false);
    conversation.push_local_user("last".into(), 0, false);
    history.sync(&mut sessions, &conversation);
    let mut edited = (*original).clone();
    edited.text = "edited".into();
    conversation.items.set(0, Arc::new(edited));
    history.sync(&mut sessions, &conversation);
    assert_eq!(previous_prompt(&mut sessions), "last");
    assert_eq!(previous_prompt(&mut sessions), "edited");
    conversation.items.remove(1);
    history.sync(&mut sessions, &conversation);
    assert_eq!(previous_prompt(&mut sessions), "edited");
    assert!(sessions.previous_history(Default::default()).is_none());
}

#[test]
fn a_new_buffer_reads_the_same_snapshot_and_skips_errors() {
    let mut sessions = ComposerSessions::for_test("a".into());
    let mut history = PromptHistory::default();
    let mut conversation = ConversationState::default();
    conversation.push_local_user("first".into(), 0, false);
    let mut failed = (*conversation.push_local_user("failed".into(), 0, false)).clone();
    failed.is_error = true;
    conversation.items.set(1, Arc::new(failed));
    history.sync(&mut sessions, &conversation);
    sessions.switch_to("b".into(), Default::default());
    history.sync(&mut sessions, &conversation);
    assert_eq!(previous_prompt(&mut sessions), "first");
    assert!(sessions.previous_history(Default::default()).is_none());
}
