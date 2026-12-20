use super::*;

fn key() -> MachineSessionId {
    MachineSessionId::new(farcaster_pairing::DeviceKey::generate().public(), 11)
}

fn page(first: usize, total: usize, rows: &[&str]) -> sessions::Transcript {
    let rows = rows
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let mut conversation = farcaster_conversation::ConversationState::default();
            conversation.push_extension_notice((*text).to_owned());
            Arc::new(Row::from_item(
                total - rows.len() + i,
                &conversation.items[0],
            ))
        })
        .collect();
    sessions::Transcript {
        first,
        total,
        rows,
        question: None,
        context_percent: Some(21),
        status: Some(RunStatus::Done),
        running: false,
        queued: 0,
        steering: 0,
    }
}

#[test]
fn restart_restores_a_contiguous_tail_without_stale_actions() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    let session = key();
    let mut live = page(7, 10, &["first", "second", "partial"]);
    live.running = true;
    live.queued = 2;
    live.status = Some(RunStatus::NeedsInput);
    live.question = Some(sessions::QuestionRequest {
        id: "request".into(),
        blocking: true,
        questions: vec![],
    });
    cache.update(session, 0, None, 100, &live).unwrap();
    let saved = Cache::new(dir.path()).history(session).unwrap();
    assert_eq!(saved.rows.len(), 3);
    assert!(saved.revision.is_none() && saved.questions.is_none() && saved.status.is_none());
    assert!(!saved.running && saved.queued == 0);

    let previous = cache.resident(session, Some(100)).unwrap();
    let finished = page(8, 11, &["complete", "new"]);
    cache
        .update(session, 0, Some(&previous), 101, &finished)
        .unwrap();
    let restarted = Cache::new(dir.path());
    let restored = restarted.history(session).unwrap();
    assert_eq!(
        (restored.first, restored.total, restored.revision),
        (8, 11, Some(101))
    );
    assert_eq!(
        restored
            .rows
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>(),
        ["second", "complete", "new"]
    );
    assert!(restarted.resident(session, Some(101)).is_some());
    assert!(restarted.resident(session, Some(100)).is_none());
    assert!(restarted.history(key()).is_none());
}

#[test]
fn late_responses_cannot_revive_archived_or_forgotten_chats() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    let session = key();
    let other = session.with_local(12);
    let response = page(0, 1, &["saved"]);
    for key in [session, other] {
        cache.update(key, 0, None, 1, &response).unwrap();
    }
    cache.invalidate(session.machine, Some(session.local));
    cache.update(session, 0, None, 2, &response).unwrap();
    assert!(cache.history(session).is_none());
    assert!(cache.history(other).is_some());
    let generation = cache.generation();
    cache.invalidate(session.machine, None);
    cache.update(other, generation, None, 3, &response).unwrap();
    assert!(cache.history(other).is_none());
    assert!(!cache.directory(session.machine).exists());
}

#[test]
fn damaged_or_misplaced_cache_files_are_misses() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    let session = key();
    cache
        .update(session, 0, None, 10, &page(0, 2, &["a", "b"]))
        .unwrap();
    let other = session.with_local(12);
    fs::copy(cache.path(session), cache.path(other)).unwrap();
    assert!(cache.history(other).is_none());
    fs::write(cache.path(session), b"{").unwrap();
    assert!(Cache::new(dir.path()).history(session).is_none());
}
