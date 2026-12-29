use super::*;
use farcaster_conversation::ConversationState;

fn recording() -> VoiceMessage {
    VoiceMessage {
        capturing: false,
        audio_bytes: 56000,
        uploaded_parts: 0,
        id: [42; 16],
        session: MachineSessionId::new(farcaster_pairing::DeviceKey::generate().public(), 3),
        mode: Delivery::Queue,
        text: None,
        delivery: DeliveryState::Unsent,
        linked_row: None,
    }
}

#[test]
fn a_saved_recording_keeps_its_metadata_and_the_right_action_after_restart() {
    let mut message = recording();
    let voice = VoiceMessages::default();
    let row = voice.row(&message);
    assert!(row.text.is_none());
    assert!(matches!(row.action, Some(VoiceAction::Transcribe)));

    message.text = Some("A short recording".into());
    assert!(matches!(
        voice.row(&message).action,
        Some(VoiceAction::Send)
    ));
    message.delivery = DeliveryState::Sending;
    let data = minicbor::to_vec(&vec![message]).unwrap();
    let voice = VoiceMessages::restore(minicbor::decode(&data).unwrap());
    let row = voice.row(&voice.messages[0]);
    assert_eq!(row.id, [42; 16]);
    assert_eq!(voice.messages[0].audio_bytes, 56000);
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

#[test]
fn recovered_long_recording_resumes_at_missing_parts_and_preserves_the_tail() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let size = sessions::VOICE_PART_BYTES;
    for i in 0..5 {
        std::fs::write(
            dir.join(format!("{i}.wav")),
            sessions::pcm_wav(&vec![i as u8; size]),
        )
        .unwrap();
    }
    let mut tail = sessions::pcm_wav(&[6; 22]);
    tail[40..44].copy_from_slice(&(size as u32).to_le_bytes());
    tail.push(99);
    std::fs::write(dir.join("5.wav"), tail).unwrap();
    let bytes = finish_parts(dir).unwrap();
    assert_eq!(bytes, (5 * size + 22) as u64);
    let tail = std::fs::read(dir.join("5.wav")).unwrap();
    assert_eq!(tail, sessions::pcm_wav(&[6; 22]));
    let mut stored = 3u64;
    let text = farcaster_pairing::runtime()
        .unwrap()
        .block_on(transcribe_recording([8; 16], dir, bytes, |req| {
            std::future::ready(Ok(match req {
                Request::TranscribeVoicePart { index, .. } if index < stored => {
                    Response::Dictated {
                        text: index.to_string(),
                    }
                }
                Request::TranscribeVoicePart { .. } => Response::VoicePartMissing,
                Request::SaveVoicePart { index, pcm, .. } => {
                    assert_eq!(index, stored);
                    let expected = read_part(dir, index).unwrap();
                    assert_eq!(pcm, expected);
                    stored += 1;
                    Response::VoicePartSaved
                }
                _ => panic!("unexpected request"),
            }))
        }))
        .unwrap();
    assert_eq!(text, "0 1 2 3 4 5");
}

#[test]
fn later_transcription_error_never_returns_partial_text() {
    let runtime = farcaster_pairing::runtime().unwrap();
    let text = runtime.block_on(transcribe_recording(
        [2; 16],
        Path::new("unused"),
        2 * sessions::VOICE_PART_BYTES as u64,
        |request| {
            std::future::ready(Ok(match request {
                Request::TranscribeVoicePart { index: 0, .. } => Response::Dictated {
                    text: "first part".into(),
                },
                _ => Response::Rejected("Hex is offline".into()),
            }))
        },
    ));
    assert_eq!(text.unwrap_err(), "Hex is offline");
}

#[test]
fn sent_audio_is_removed_only_after_the_index_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let checkpoint = dir.path().join("replay.cbor");
    let index = dir.path().join("voice-messages.cbor");
    let mut messages = Vec::new();
    for (i, state) in [
        DeliveryState::Sent,
        DeliveryState::Sent,
        DeliveryState::Unsent,
        DeliveryState::Unknown,
        DeliveryState::Failed,
    ]
    .into_iter()
    .enumerate()
    {
        let mut m = recording();
        m.id = [i as u8; 16];
        m.delivery = state;
        m.text = Some("saved transcript".into());
        let path = recording_path(&checkpoint, m.id);
        let wav = path.join("0.wav");
        std::fs::create_dir_all(wav.parent().unwrap()).unwrap();
        std::fs::write(&wav, sessions::pcm_wav(&[10, 0])).unwrap();
        messages.push(m);
    }
    storage::write(&index, &messages).unwrap();
    let mut voice = VoiceMessages::load(Some(&checkpoint));
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime
        .block_on(voice.writer.as_ref().unwrap().flush().wait())
        .unwrap();
    for m in &messages {
        assert_eq!(
            recording_path(&checkpoint, m.id).exists(),
            m.delivery != DeliveryState::Sent
        );
    }
    assert_eq!(voice.messages[0].text.as_deref(), Some("saved transcript"));
    // Simulate an atomic replace failure just as the receipt arrives.
    let original = index.with_extension("before");
    std::fs::rename(&index, &original).unwrap();
    std::fs::create_dir(&index).unwrap();
    voice.messages[2].delivery = DeliveryState::Sent;
    assert!(runtime.block_on(voice.save().unwrap().wait()).is_err());
    let wav = recording_path(&checkpoint, messages[2].id).join("0.wav");
    assert!(wav.is_file());
    std::fs::remove_dir(&index).unwrap();
    std::fs::rename(original, &index).unwrap();
    runtime
        .block_on(voice.writer.as_ref().unwrap().flush().wait())
        .unwrap();
    assert!(!wav.exists());
    let restored = VoiceMessages::load(Some(&checkpoint));
    assert!(restored.messages[2].delivery == DeliveryState::Sent);
    runtime
        .block_on(restored.writer.as_ref().unwrap().flush().wait())
        .unwrap();
}
