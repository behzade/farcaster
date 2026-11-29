use super::*;
use farcaster_conversation::ConversationState;

fn recording() -> VoiceMessage {
    VoiceMessage {
        id: [42; 16],
        peer: "desktop".into(),
        session: 3,
        mode: Delivery::Queue,
        duration_ms: 1750,
        text: None,
        delivery: DeliveryState::Unsent,
        linked_row: None,
    }
}

#[test]
fn a_saved_recording_keeps_playback_and_the_right_action_after_restart() {
    let mut message = recording();
    let voice = VoiceMessages::default();
    let row = voice.row(&message);
    assert_eq!(row.duration_ms, 1750);
    assert!(row.text.is_none());
    assert!(matches!(row.action, Some(VoiceAction::Transcribe)));

    message.text = Some("A short recording".into());
    assert!(matches!(
        voice.row(&message).action,
        Some(VoiceAction::Send)
    ));
    message.delivery = DeliveryState::Sending;
    let data = serde_json::to_vec(&vec![message]).unwrap();
    let voice = VoiceMessages::restore(serde_json::from_slice(&data).unwrap());
    let row = voice.row(&voice.messages[0]);
    assert_eq!(row.id, [42; 16]);
    assert_eq!(row.duration_ms, 1750);
    assert_eq!(row.text.as_deref(), Some("A short recording"));
    assert!(row.action.is_none());
    assert!(row.delivery_note.is_some());
}

#[test]
fn a_voice_matches_its_submission_among_identical_user_messages() {
    let mut message = recording();
    message.text = Some("Same words".into());
    let mut chat = ConversationState::default();
    let item = chat.push_local_user_with_images("Same words".into(), Arc::default(), None);
    let mut echo = item.clone();
    let id = sessions::submission_key(message.id);
    Arc::make_mut(&mut echo).submission_id = Some(id.clone());
    let items = [item.clone(), echo];

    assert_eq!(linked_index(&message, 24, &items, &HashMap::new()), None);
    let submissions = HashMap::from([(id.as_str(), 25)]);
    assert_eq!(
        linked_index(&message, 24, &items, &submissions),
        Some((25, true))
    );

    message.linked_row = Some(25);
    let mut different_echo = item.clone();
    Arc::make_mut(&mut different_echo).submission_id = Some(sessions::submission_key([43; 16]));
    let changed = [item.clone(), different_echo];
    assert_eq!(linked_index(&message, 24, &changed, &HashMap::new()), None);
    let restored = [item.clone(), item];
    assert_eq!(
        linked_index(&message, 24, &restored, &HashMap::new()),
        Some((25, false))
    );
}

#[test]
fn a_swipe_can_remove_unsent_voice_or_an_unlinked_sent_row() {
    let mut voice = VoiceMessages::default();
    let mut message = recording();
    assert!(voice.row(&message).dismissible);
    voice.queued.push_back(message.id);
    assert!(!voice.row(&message).dismissible);
    voice.queued.clear();
    for state in [
        DeliveryState::Sending,
        DeliveryState::Sent,
        DeliveryState::Unknown,
    ] {
        message.delivery = state;
        assert!(!voice.row(&message).dismissible);
    }
    message.delivery = DeliveryState::Failed;
    assert!(voice.row(&message).dismissible);

    voice.tail.push(message.id);
    for state in [DeliveryState::Sending, DeliveryState::Unknown] {
        message.delivery = state;
        assert!(!voice.row(&message).dismissible);
    }
    message.delivery = DeliveryState::Sent;
    assert!(voice.row(&message).dismissible);
    voice.queued.push_back(message.id);
    assert!(!voice.row(&message).dismissible);
    voice.queued.clear();
    voice.tail.clear();
    voice.linked.insert(message.id, 25);
    assert!(!voice.row(&message).dismissible);
}
