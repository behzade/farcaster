use super::*;

#[test]
fn interrupted_send_restores_a_visible_prompt_without_resending_it() {
    let machine = farcaster_pairing::DeviceKey::generate().public();
    let key = MachineSessionId::new(machine, 19);
    let saved = SavedPrompt {
        id: [8; 16],
        session: SavedSession::Legacy(19),
        text: "Keep this message".into(),
        attachment: None,
        error: None,
        first_new_row: Some(70),
    };
    let bytes = serde_json::to_vec(&vec![saved]).unwrap();
    let restored = Remote::new(
        Some(machine),
        Some(key),
        false,
        serde_json::from_slice(&bytes).unwrap(),
    );
    let prompt = &restored.pending[0];
    assert_eq!(prompt.session, key);
    assert_eq!(prompt.submission, sessions::submission_key([8; 16]));
    assert_eq!(prompt.item.complete_text(), "Keep this message");
    assert!(prompt.error.is_some());
    assert!(restored.sending_session.is_none());
    assert!(restored.outbox.is_empty());
    assert!(restored.send.is_none());
}

#[test]
fn legacy_backend_echo_only_hides_a_duplicate_after_the_send_boundary() {
    let key = MachineSessionId::new(farcaster_pairing::DeviceKey::generate().public(), 19);
    let prompt = SavedPrompt {
        id: [8; 16],
        session: SavedSession::Legacy(19),
        text: "Same text".into(),
        attachment: None,
        error: None,
        first_new_row: Some(70),
    }
    .into_pending(key.machine)
    .unwrap();
    let mut chat = ConversationState::default();
    let original = chat.push_local_user_with_images("Same text".into(), Arc::default(), None);
    let mut received = original.clone();
    Arc::make_mut(&mut received).submission_id = Some("codex-cli-echo".into());
    assert!(!prompt.shadowed_by_transcript(69, std::slice::from_ref(&original)));
    assert!(prompt.shadowed_by_transcript(69, &[original, received]));
}

#[test]
fn saved_outbox_refuses_a_different_owner_with_the_same_session_number() {
    let a = farcaster_pairing::DeviceKey::generate().public();
    let b = farcaster_pairing::DeviceKey::generate().public();
    let key = MachineSessionId::new(a, -7);
    let saved = SavedPrompt {
        id: [1; 16],
        session: SavedSession::Qualified(key),
        text: "local draft".into(),
        attachment: None,
        error: None,
        first_new_row: None,
    };
    let data = serde_json::to_vec(&vec![saved]).unwrap();
    let restore = |owner| {
        Remote::new(
            Some(owner),
            Some(key),
            true,
            serde_json::from_slice(&data).unwrap(),
        )
    };
    let wrong_owner = restore(b);
    assert!(wrong_owner.restore_id.is_none());
    assert!(wrong_owner.pending.is_empty());
    assert_eq!(restore(a).pending[0].session, key);
}
