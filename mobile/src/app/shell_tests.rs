use super::TranscriptBody;

#[test]
fn existing_chat_waits_for_history_even_with_local_rows() {
    assert_eq!(
        TranscriptBody::for_session(false, None, 3),
        TranscriptBody::Status { ready: false }
    );
    assert_eq!(
        TranscriptBody::for_session(false, Some(1), 3),
        TranscriptBody::Rows
    );
    assert_eq!(
        TranscriptBody::for_session(false, Some(1), 0),
        TranscriptBody::Status { ready: true }
    );
}

#[test]
fn draft_can_show_its_first_local_message_immediately() {
    assert_eq!(
        TranscriptBody::for_session(true, None, 0),
        TranscriptBody::BlankDraft
    );
    assert_eq!(
        TranscriptBody::for_session(true, None, 1),
        TranscriptBody::Rows
    );
}
