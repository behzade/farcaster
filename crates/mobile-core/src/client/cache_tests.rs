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

fn cached_chat(id: MachineSessionId) -> Chat {
    Chat {
        id: id.local,
        title: "Saved".into(),
        backend: "test".into(),
        project: "Project".into(),
        preview: String::new(),
        draft: false,
        running: true,
        status: Some("Working".into()),
        drawer: crate::catalog::DrawerSession {
            pin: Some(0),
            working: Some(0),
            position: Some(7),
            ..Default::default()
        },
    }
}

#[test]
fn archived_selection_outside_page_one_stays_read_only_until_restored() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    let id = key();
    let generation = cache.generation();
    let mut chat = cached_chat(id);
    chat.drawer.archived = true;
    cache.save_selection(id.machine, generation, &chat);
    cache.save_catalog(
        id.machine,
        generation,
        &CatalogPage {
            chats: vec![cached_chat(id.with_local(12))],
            next_offset: Some(100),
            ..Default::default()
        },
    );
    let restarted = Cache::new(dir.path());
    let offline = || restarted.catalog(id.machine, Some(id.local)).unwrap().chats;
    let rows = offline();
    assert_eq!(rows.len(), 2);
    assert!(rows[1].drawer.archived && rows[1].id == id.local);
    assert_eq!(
        restarted.catalog(id.machine, Some(12)).unwrap().chats.len(),
        1
    );
    restarted.set_archived(id, false);
    restarted.save_selection(id.machine, generation, &chat);
    assert_eq!(offline().len(), 1);
}

#[test]
fn archive_and_restore_keep_history_and_outlast_a_late_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    let id = key();
    let generation = cache.generation();
    let mut catalog = CatalogPage {
        chats: vec![cached_chat(id)],
        next_offset: Some(100),
        counts: Some(crate::catalog::DrawerCounts {
            pinned: 1,
            ..Default::default()
        }),
    };
    cache.save_catalog(id.machine, generation, &catalog);
    cache
        .update(id, generation, None, 1, &page(0, 1, &["Saved chat"]))
        .unwrap();
    for archived in [true, false] {
        cache.set_archived(id, archived);
        cache.save_catalog(id.machine, generation, &catalog);
        let restarted = Cache::new(dir.path());
        let current = restarted.catalog(id.machine, Some(id.local)).unwrap();
        let chat = &current.chats[0];
        assert_eq!(chat.drawer.archived, archived);
        assert_eq!(current.next_offset, None);
        assert_eq!(chat.drawer.pin, Some(0));
        assert!(!chat.running && chat.status.is_none() && chat.drawer.working.is_none());
        let counts = current.counts.unwrap();
        assert_eq!(
            (counts.archived, counts.pinned),
            if archived { (1, 0) } else { (0, 1) }
        );
        assert_eq!(restarted.history(id).unwrap().rows[0].text, "Saved chat");
    }
    let before_move = cache.generation();
    cache.order_changed();
    catalog.chats.clear();
    cache.save_catalog(id.machine, before_move, &catalog);
    // Archiving a result outside the first page must not remove that page.
    cache.set_archived(id.with_local(id.local + 1), true);
    let saved = Cache::new(dir.path())
        .catalog(id.machine, None)
        .expect("offline drawer");
    assert_eq!(saved.chats[0].id, id.local);
    assert!(saved.counts.is_none() && saved.next_offset.is_none());
}

#[test]
fn late_responses_cannot_revive_deleted_or_forgotten_chats() {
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
fn projects_expire_with_the_machine_and_ignore_late_responses() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::new(dir.path());
    let owner = key().machine;
    let projects = [Project {
        id: vec![1; 16],
        name: "test".into(),
        locations: ProjectLocations {
            uid: vec![2; 16],
            new_directory: false,
            revision: 1,
            directories: Vec::new(),
        },
        updated_ms: None,
    }];
    let generation = cache.generation();
    cache.save_projects(owner, generation, &projects);
    assert_eq!(cache.projects(owner)[0].name, "test");
    fs::write(cache.directory(owner).join("projects"), [0xff]).unwrap();
    assert!(cache.projects(owner).is_empty());
    cache.invalidate(owner, None);
    cache.save_projects(owner, generation, &projects);
    assert!(!cache.directory(owner).exists());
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
