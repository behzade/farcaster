use super::*;
use crate::agents::Backend;

#[test]
fn session_metadata_waits_for_a_concurrent_writer_before_reading_its_profile()
-> Result<(), Box<dyn std::error::Error>> {
    thread_local! {
        static BLOCKER: std::cell::RefCell<Option<rusqlite::Connection>> = const { std::cell::RefCell::new(None) };
    }
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("state.sqlite3");
    let mut store = StateStore::open_at(&db)?;
    let mut update = metadata("busy");
    let original = store.update_session_metadata(&update)?;
    let other = rusqlite::Connection::open(&db)?;
    other.execute_batch("BEGIN IMMEDIATE; UPDATE projects SET added_ms=added_ms+1")?;
    BLOCKER.set(Some(other));
    store.connection.busy_handler(Some(|_| {
        BLOCKER
            .take()
            .is_some_and(|writer| writer.execute_batch("COMMIT").is_ok())
    }))?;
    update.title = Some("Updated".into());
    let saved = store.update_session_metadata(&update)?;
    assert_eq!(saved.app_session_id, original.app_session_id);
    assert_eq!(saved.title, "Updated");
    Ok(())
}

#[cfg(unix)]
use std::{fs, os::unix::fs::symlink};

#[cfg(unix)]
#[test]
fn catalog_paths_resolve_links_per_read_and_share_missing_locator_parents() -> std::io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let nested = root.join("first/nested");
    let other = root.join("other");
    let alias = root.join("alias");
    fs::create_dir_all(&nested)?;
    fs::create_dir_all(&other)?;
    symlink(&nested, &alias)?;
    let mut paths = CatalogPaths::default();
    let parent = alias.join("../missing");
    for name in ["one", "two"] {
        let file = parent.join(name);
        assert_eq!(
            paths.locator(&file),
            crate::sessions::normalize_session_path(&file)
        );
    }
    assert_eq!(paths.directories.len(), 1);
    assert_eq!(paths.directory(&alias), nested);
    let link = alias.join("saved");
    fs::write(other.join("chat"), "saved")?;
    symlink(other.join("chat"), &link)?;
    assert_eq!(paths.locator(&link), other.join("chat"));
    fs::remove_file(&alias)?;
    symlink(&other, &alias)?;
    assert_eq!(CatalogPaths::default().directory(&alias), other);
    Ok(())
}

fn metadata(id: &str) -> crate::agents::SessionMetadata {
    crate::agents::SessionMetadata {
        harness: Backend::Codex,
        profile_id: None,
        id: id.into(),
        path: PathBuf::from(format!("/locators/codex-cli/{id}")),
        project: PathBuf::from("/project"),
        title: Some(id.into()),
        first_user_message: None,
        parent_session: None,
        forked_from: None,
        message_count: Some(1),
        model: None,
        thinking_level: None,
        service_tier: None,
        access_mode: None,
        usage: None,
        is_running: true,
    }
}

#[test]
fn detaching_discovered_forks_preserves_archive_visibility()
-> Result<(), Box<dyn std::error::Error>> {
    for archived in [false, true] {
        for discovery in [false, true] {
            let temp = tempfile::tempdir()?;
            let database = temp.path().join("state.sqlite3");
            let mut store = StateStore::open_at(&database)?;
            let source = store.update_session_metadata(&metadata("source"))?;
            let mut updates = ["fork", "nested", "own-archive", "worker", "unknown"].map(|id| {
                let mut update = metadata(id);
                update.parent_session = Some(if id == "nested" { "fork" } else { "source" }.into());
                update
            });
            for update in &updates {
                store.update_session_metadata(update)?;
            }
            store.connection.execute(
                "UPDATE sessions SET archived_at=?1 WHERE backend_id='source'",
                [archived.then_some(123_i64)],
            )?;
            store.connection.execute_batch(
                "UPDATE sessions SET archived_at=456 WHERE backend_id='own-archive';
                 INSERT INTO worker_families(child_id) SELECT id FROM sessions WHERE backend_id='worker';
                 ALTER TABLE sessions DROP COLUMN forked_from_backend_id;
                 UPDATE meta SET value='21' WHERE key='schema_version';",
            )?;
            drop(store);
            let mut store = StateStore::open_at(&database)?;
            let stale = store.cached_sessions("")?;
            assert!(
                stale
                    .iter()
                    .filter(|s| s.id != "source")
                    .all(|s| s.parent_app_session_id.is_some())
            );
            for update in &mut updates[..4] {
                update.forked_from = update.parent_session.take();
                if discovery {
                    let mut summary = stale
                        .iter()
                        .find(|s| s.id == update.id)
                        .expect("session")
                        .clone();
                    summary.parent_session = None;
                    summary.forked_from = update.forked_from.clone();
                    store.index_sessions(&[summary], false)?;
                } else {
                    store.update_session_metadata(update)?;
                }
            }
            let saved_archive: i64 = store.connection.query_row(
                "SELECT archived_at FROM sessions WHERE backend_id='own-archive'",
                [],
                |row| row.get(0),
            )?;
            assert_eq!(saved_archive, 456);
            drop(store);
            let mut store = StateStore::open_at(&database)?;
            let cached = store.cached_sessions("")?;
            for id in ["fork", "nested"] {
                let fork = cached.iter().find(|s| s.id == id).expect("session");
                assert_eq!(fork.archived, archived, "{id}, discovery={discovery}");
                assert!(fork.parent_app_session_id.is_none());
                assert!(fork.parent_session.is_none());
            }
            for id in ["worker", "unknown"] {
                let worker = cached.iter().find(|s| s.id == id).expect("session");
                assert_eq!(worker.parent_app_session_id, Some(source.app_session_id));
            }
            store.connection.execute_batch(
                "UPDATE sessions SET archived_at=NULL WHERE backend_id='fork';
                 UPDATE sessions SET archived_at=789 WHERE backend_id='source';",
            )?;
            let mut stale_update = metadata("fork");
            stale_update.parent_session = Some("source".into());
            store.update_session_metadata(&stale_update)?;
            let fork = store
                .cached_sessions("")?
                .into_iter()
                .find(|s| s.id == "fork")
                .expect("session");
            assert!(!fork.archived);
            assert!(fork.parent_app_session_id.is_none());
        }
    }
    Ok(())
}

#[test]
fn fork_ancestry_stays_separate_after_stale_discovery_and_reopen() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    let source = store.update_session_metadata(&metadata("source"))?;
    let mut fork_update = metadata("fork");
    fork_update.parent_session = Some(source.id.clone());
    let stale_fork = store.update_session_metadata(&fork_update)?;
    assert_eq!(
        stale_fork.parent_app_session_id,
        Some(source.app_session_id)
    );
    fork_update.parent_session = None;
    fork_update.forked_from = Some(source.id.clone());
    store.update_session_metadata(&fork_update)?;
    store.index_sessions(std::slice::from_ref(&stale_fork), false)?;
    assert!(
        store
            .cached_sessions("")?
            .iter()
            .all(|s| s.parent_session.is_none())
    );
    fork_update.forked_from = None;
    fork_update.parent_session = Some(source.id.clone());
    store.update_session_metadata(&fork_update)?;
    assert!(
        store
            .cached_sessions("")?
            .iter()
            .all(|s| s.parent_session.is_none())
    );
    let tx = store.connection.transaction().map_err(|e| e.to_string())?;
    tx.execute(
        "UPDATE sessions SET archived_at=123 WHERE backend_id='source'",
        [],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO sessions(project_id,harness,locator,backend_id,parent_id,parent_backend_id,modified_ms,created_ms)
         SELECT project_id,harness,'/stale-fork',backend_id,?2,'source',modified_ms,created_ms
           FROM sessions WHERE id=?1",
        params![stale_fork.app_session_id, source.app_session_id],
    ).map_err(|e| e.to_string())?;
    let duplicate = tx.last_insert_rowid();
    super::super::identity::merge_session(&tx, stale_fork.app_session_id, duplicate)?;
    tx.commit().map_err(|e| e.to_string())?;
    drop(store);
    let mut store = StateStore::open_at(&database)?;
    let cached = store.cached_sessions("")?;
    let fork = cached.iter().find(|s| s.id == "fork").expect("fork");
    assert!(
        !fork.archived,
        "a stale duplicate must not inherit the old parent's archive state"
    );
    assert_eq!(fork.forked_from.as_deref(), Some("source"));
    assert!(fork.parent_session.is_none());
    assert!(fork.parent_app_session_id.is_none());
    assert_eq!(crate::sessions::root_sessions(&cached).len(), 2);
    let family =
        crate::sessions::session_family_for_path(&cached, &source.path).expect("source family");
    assert_eq!(
        family.iter().map(|s| &s.path).collect::<Vec<_>>(),
        [&source.path]
    );
    let targets = family
        .into_iter()
        .map(|s| s.path.clone())
        .collect::<Vec<_>>();
    store.delete_session_state(&targets)?;
    assert_eq!(
        store
            .cached_sessions("")?
            .iter()
            .map(|s| s.id.as_str())
            .collect::<Vec<_>>(),
        ["fork"]
    );
    Ok(())
}

#[test]
fn merging_stale_fork_duplicates_preserves_independence_in_either_order()
-> Result<(), Box<dyn std::error::Error>> {
    for keep_stale in [false, true] {
        let temp = tempfile::tempdir()?;
        let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
        let source = store.update_session_metadata(&metadata("source"))?;
        let mut update = metadata("fork");
        update.forked_from = Some(source.id.clone());
        let fork = store.update_session_metadata(&update)?;
        let tx = store.connection.transaction()?;
        tx.execute(
            "UPDATE sessions SET archived_at=123 WHERE id=?1",
            [source.app_session_id],
        )?;
        tx.execute(
            "INSERT INTO sessions(project_id,harness,locator,backend_id,parent_id,parent_backend_id,modified_ms,created_ms)
             SELECT project_id,harness,'/stale-fork',backend_id,?2,'source',modified_ms,created_ms
               FROM sessions WHERE id=?1",
            params![fork.app_session_id, source.app_session_id],
        )?;
        let stale = tx.last_insert_rowid();
        let (keep, other) = if keep_stale {
            (stale, fork.app_session_id)
        } else {
            (fork.app_session_id, stale)
        };
        super::super::identity::merge_session(&tx, keep, other)?;
        tx.commit()?;
        let cached = store.cached_sessions("")?;
        let fork = cached.iter().find(|s| s.id == "fork").expect("merged fork");
        assert_eq!(fork.forked_from.as_deref(), Some("source"));
        assert!(fork.parent_app_session_id.is_none());
        assert!(fork.parent_session.is_none());
        assert!(!fork.archived, "keep_stale={keep_stale}");
    }
    Ok(())
}

#[test]
fn native_session_profile_survives_binding_refresh_discovery_and_reopen() -> Result<(), String> {
    for discovered_before_binding in [false, true] {
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        let database = temp.path().join("state.sqlite3");
        let mut store = StateStore::open_at(&database)?;
        let profile = "11111111-1111-4111-8111-111111111111";
        let mut draft =
            DraftSession::with_id(Some(Backend::Pi), "custom-pi".into(), temp.path().into());
        draft.profile_id = Some(profile.into());
        draft.submitted = true;
        let app_id = store.allocate_app_session_id(&draft)?;
        let mut update = metadata("native-session");
        update.harness = Backend::Pi;
        update.path = temp.path().join("native-session.jsonl");
        update.project = temp.path().into();
        if discovered_before_binding {
            store.update_session_metadata(&update)?;
        }
        let tx = store
            .connection
            .transaction()
            .map_err(|error| error.to_string())?;
        bind_locator(
            &tx,
            &draft.id,
            &sessions::normalize_session_path(&update.path),
        )?;
        tx.commit().map_err(|error| error.to_string())?;

        let refreshed = store.update_session_metadata(&update)?;
        assert_eq!(refreshed.app_session_id, app_id);
        assert_eq!(refreshed.profile_id.as_deref(), Some(profile));
        assert_eq!(
            store.session_profile_id(&update.path)?.as_deref(),
            Some(profile)
        );
        assert_eq!(store.draft_profile_id(&draft.id)?.as_deref(), Some(profile));
        let mut discovered = refreshed;
        discovered.profile_id = None;
        discovered.app_session_id = 0;
        store.index_sessions(&[discovered], false)?;
        store.remove_draft(&draft.id)?;
        drop(store);

        let store = StateStore::open_at(&database)?;
        let cached = store.cached_sessions("")?;
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].app_session_id, app_id);
        assert_eq!(cached[0].profile_id.as_deref(), Some(profile));
        assert_eq!(
            store.session_profile_id(&update.path)?.as_deref(),
            Some(profile)
        );
        assert!(store.harness_profile_in_use(profile)?);
    }
    Ok(())
}

#[test]
fn explicit_native_metadata_profile_is_persisted_without_a_draft() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    for harness in Backend::ALL {
        let mut update = metadata("same-native-id");
        update.harness = harness;
        update.path = temp.path().join(format!("{}.jsonl", harness.as_str()));
        let discovered = store.update_session_metadata(&update)?;
        update.profile_id = Some("11111111-1111-4111-8111-111111111111".into());
        let stored = store.update_session_metadata(&update)?;
        assert_eq!(stored.app_session_id, discovered.app_session_id);
        assert_eq!(stored.profile_id, update.profile_id);
        update.profile_id = None;
        assert_eq!(
            store.update_session_metadata(&update)?.profile_id,
            stored.profile_id
        );
    }
    assert_eq!(store.cached_sessions("")?.len(), Backend::ALL.len());
    Ok(())
}

#[test]
fn profile_conflict_cannot_retarget_an_existing_native_session() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let mut update = metadata("native-session");
    update.harness = Backend::Pi;
    update.path = temp.path().join("session.jsonl");
    update.profile_id = Some("11111111-1111-4111-8111-111111111111".into());
    let original = store.update_session_metadata(&update)?;
    update.profile_id = Some("22222222-2222-4222-8222-222222222222".into());
    assert!(store.update_session_metadata(&update).is_err());
    assert_eq!(
        store.cached_sessions("")?[0].profile_id,
        original.profile_id
    );
    Ok(())
}

#[test]
fn stored_profile_precedes_locator_fallback() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let profile = "11111111-1111-4111-8111-111111111111";
    let mut update = metadata("synthetic");
    update.path = temp
        .path()
        .join(format!("profiles/{profile}/codex-cli/synthetic"));
    assert_eq!(
        store.session_profile_id(&update.path)?.as_deref(),
        Some(profile)
    );
    store.update_session_metadata(&update)?;
    store
        .connection
        .execute("UPDATE sessions SET profile_id=NULL", [])
        .map_err(|error| error.to_string())?;
    assert_eq!(store.session_profile_id(&update.path)?, None);
    assert_eq!(
        store.session_profile_id(&temp.path().join("unknown-native.jsonl"))?,
        None
    );
    Ok(())
}

#[test]
fn creation_time_uses_persisted_fallback_without_following_activity() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let update = metadata("worker");
    let created = store.update_session_metadata(&update)?;
    store
        .connection
        .execute(
            "UPDATE sessions SET created_ms=1000 WHERE id=?1",
            [created.app_session_id],
        )
        .map_err(|error| error.to_string())?;
    let fallback = UNIX_EPOCH + Duration::from_secs(1);
    let refreshed = store.update_session_metadata(&update)?;
    assert_eq!(refreshed.created_at, Some(fallback));
    assert!(refreshed.modified > fallback);

    for (timestamp, seconds) in [("", 1), ("invalid", 1), ("1970-01-01T00:00:02Z", 2)] {
        store
            .connection
            .execute(
                "UPDATE sessions SET timestamp=?1 WHERE id=?2",
                params![timestamp, created.app_session_id],
            )
            .map_err(|error| error.to_string())?;
        let cached = store.cached_sessions("")?;
        assert_eq!(
            cached[0].created_at,
            Some(UNIX_EPOCH + Duration::from_secs(seconds))
        );
    }
    Ok(())
}

#[test]
fn session_access_mode_round_trips_by_locator() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let session = metadata("sandbox-session");
    store.update_session_metadata(&session)?;

    assert_eq!(store.session_access_mode(&session.path)?, None);
    store.set_session_access_mode(
        &session.path,
        session.harness,
        crate::agents::HarnessAccessMode::Sandboxed,
    )?;
    assert_eq!(
        store.session_access_mode(&session.path)?,
        Some(crate::agents::HarnessAccessMode::Sandboxed)
    );

    drop(store);
    let store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    assert_eq!(
        store.session_access_mode(&session.path)?,
        Some(crate::agents::HarnessAccessMode::Sandboxed)
    );
    Ok(())
}

#[test]
fn imported_orphan_child_is_exposed_as_a_root() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let unrelated_parent = SessionSummary::from_cached_for_harness(
        "not-imported-parent".into(),
        Backend::Pi,
        temp.path().join("session-locators/pi/not-imported-parent"),
        temp.path().to_path_buf(),
        "Same native ID, other backend".into(),
        "unrelated".into(),
        String::new(),
        None,
        std::time::SystemTime::now(),
        1,
        Default::default(),
        false,
        false,
        "unrelated".into(),
    );
    store.index_sessions(&[unrelated_parent], false)?;
    let child = SessionSummary::from_cached_for_harness(
        "child".into(),
        Backend::Codex,
        temp.path().join("session-locators/codex-cli/child"),
        temp.path().to_path_buf(),
        "Imported child".into(),
        "work".into(),
        String::new(),
        Some("not-imported-parent".into()),
        std::time::SystemTime::now(),
        1,
        Default::default(),
        false,
        false,
        "work".into(),
    );
    store.index_sessions(&[child], false)?;

    let cached = store.cached_sessions("")?;
    assert_eq!(cached.len(), 2);
    let roots = crate::sessions::root_sessions(&cached);
    assert_eq!(roots.len(), 2);
    assert!(roots.iter().any(|session| session.id == "child"));

    let parent = SessionSummary::from_cached_for_harness(
        "not-imported-parent".into(),
        Backend::Codex,
        temp.path()
            .join("session-locators/codex-cli/not-imported-parent"),
        temp.path().to_path_buf(),
        "Imported parent".into(),
        "parent work".into(),
        String::new(),
        None,
        std::time::SystemTime::now(),
        1,
        Default::default(),
        false,
        false,
        "parent work".into(),
    );
    store.index_sessions(&[parent], false)?;
    let cached = store.cached_sessions("")?;
    let roots = crate::sessions::root_sessions(&cached);
    assert_eq!(cached.len(), 3);
    assert_eq!(roots.len(), 2);
    assert!(roots.iter().any(|session| {
        session.id == "not-imported-parent"
            && session.project == crate::sessions::normalize_session_path(temp.path())
    }));
    let imported_parent = roots
        .iter()
        .find(|session| session.harness == Backend::Codex)
        .ok_or("missing same-backend parent")?;
    assert_eq!(
        crate::sessions::descendant_sessions_for_root(&cached, imported_parent).len(),
        1
    );
    assert_eq!(
        crate::sessions::descendant_sessions_for_root(&cached, imported_parent)[0]
            .0
            .id,
        "child"
    );
    store.save_worker_family(&crate::agents::WorkerFamilyLink {
        child_key: None,
        parent_key: None,
        project: temp.path().to_path_buf(),
        parent_backend: Backend::Codex,
        parent_session: "not-imported-parent".into(),
        child_backend: Backend::OpenCode,
        child_session: "cross-backend-child".into(),
        execution: None,
        routing: None,
    })?;
    let cached = store.cached_sessions("")?;
    let cross_backend_child = cached
        .iter()
        .find(|session| session.id == "cross-backend-child")
        .ok_or("missing explicit cross-backend child")?;
    assert_eq!(
        cross_backend_child.parent_harness.map(Backend::as_str),
        Some("codex-cli")
    );
    assert!(
        !crate::sessions::root_sessions(&cached)
            .iter()
            .any(|session| session.id == "cross-backend-child")
    );
    Ok(())
}

#[test]
fn unsupported_cached_backends_do_not_block_supported_sessions() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let parent = store.update_session_metadata(&metadata("legacy"))?;
    let mut child = metadata("supported-child");
    child.parent_session = Some("legacy".into());
    let child = store.update_session_metadata(&child)?;
    store.update_session_metadata(&metadata("unrelated"))?;
    for harness in ["claude-acp", "future-backend"] {
        store
            .connection
            .execute(
                "UPDATE sessions SET harness=?1 WHERE id=?2",
                params![harness, parent.app_session_id],
            )
            .map_err(|error| error.to_string())?;
        let sessions = store.cached_sessions("")?;
        assert_eq!(sessions.len(), 2);
        let restored = sessions
            .iter()
            .find(|session| session.id == child.id)
            .expect("supported child remains visible");
        assert_eq!(
            store.cached_session(child.app_session_id)?.as_ref(),
            Some(restored)
        );
        assert!(store.cached_session(parent.app_session_id)?.is_none());
        assert_eq!(restored.parent_app_session_id, Some(parent.app_session_id));
        assert_eq!(restored.parent_harness, None);
        let saved: String = store
            .connection
            .query_row(
                "SELECT harness FROM sessions WHERE id=?1",
                [parent.app_session_id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())?;
        assert_eq!(saved, harness);
    }
    Ok(())
}

#[test]
fn metadata_readback_failure_rolls_back_the_update() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let mut update = metadata("readback");
    let original = store.update_session_metadata(&update)?;
    store
        .connection
        .execute_batch(
            "CREATE TRIGGER invalid_summary AFTER UPDATE OF title ON sessions
             BEGIN UPDATE sessions SET message_count=-1 WHERE id=NEW.id; END;",
        )
        .map_err(|error| error.to_string())?;
    update.title = Some("Must not commit".into());
    let error = store
        .update_session_metadata(&update)
        .expect_err("invalid metadata must not commit");
    assert!(error.contains("decode cached session"), "{error}");
    let restored = store.cached_sessions("")?;
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].title, original.title);
    assert_eq!(restored[0].message_count, original.message_count);
    Ok(())
}

#[test]
fn exact_metadata_match_preserves_a_separate_legacy_record()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempfile::tempdir()?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let mut update = metadata("active");
    update.project = temp.path().canonicalize()?;
    update.path = update.project.join("active.jsonl");
    let active = store.update_session_metadata(&update)?.app_session_id;
    let mut other = update.clone();
    other.id = "older".into();
    other.path = update.project.join("older.jsonl");
    let older = store.update_session_metadata(&other)?.app_session_id;
    let legacy = update.project.join("missing/../active.jsonl");
    store.connection.execute(
        "UPDATE sessions SET locator=?1 WHERE id=?2",
        params![legacy.to_string_lossy(), older],
    )?;
    update.title = Some("Updated".into());
    assert_eq!(
        store.update_session_metadata(&update)?.app_session_id,
        active
    );
    let (title, locator): (String, String) = store.connection.query_row(
        "SELECT title,locator FROM sessions WHERE id=?1",
        [older],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(title, other.title.unwrap());
    assert_eq!(locator, legacy.to_string_lossy());
    Ok(())
}

#[test]
fn live_metadata_preserves_archive_identity_and_other_sessions() {
    let temp = tempfile::tempdir().expect("test operation should succeed");
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))
        .expect("test operation should succeed");
    let mut update = metadata("parent");
    let parent = store
        .update_session_metadata(&update)
        .expect("test operation should succeed");
    store
        .set_session_archived(&parent.path, true)
        .expect("test operation should succeed");
    let other = store
        .update_session_metadata(&metadata("other"))
        .expect("test operation should succeed");
    update.title = Some("Renamed".into());
    update.first_user_message = Some("First prompt".into());
    update.model = Some(("provider".into(), "model".into()));
    update.thinking_level = Some("high".into());
    update.service_tier = Some("priority".into());
    update.usage = Some(crate::agents::DiscoveredUsage {
        input: 12,
        total: 12,
        ..Default::default()
    });
    let updated = store
        .update_session_metadata(&update)
        .expect("test operation should succeed");
    assert!(updated.archived);
    assert_eq!(updated.app_session_id, parent.app_session_id);
    assert_eq!(updated.title, "Renamed");
    assert_eq!(updated.usage.total, 12);
    assert_eq!(updated.model, update.model);
    let saved: (String, Option<String>) = store
        .connection
        .query_row(
            "SELECT model,service_tier FROM session_models WHERE session_id=?1",
            [updated.app_session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("test operation should succeed");
    assert_eq!(saved, ("model".into(), Some("priority".into())));
    let cached = store
        .cached_sessions("")
        .expect("test operation should succeed");
    assert_eq!(cached.len(), 2);
    let unchanged = cached
        .iter()
        .find(|s| s.id == "other")
        .expect("test operation should succeed");
    assert_eq!(unchanged.modified, other.modified);
    assert_eq!(unchanged.title, other.title);
}

#[test]
fn child_events_preserve_family_and_metadata_on_completion() {
    let temp = tempfile::tempdir().expect("test operation should succeed");
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))
        .expect("test operation should succeed");
    store
        .update_session_metadata(&metadata("parent"))
        .expect("test operation should succeed");
    let mut child = metadata("child");
    child.parent_session = Some("parent".into());
    let started = store
        .update_session_metadata(&child)
        .expect("test operation should succeed");
    assert!(started.is_running);
    child.is_running = false;
    child.title = None;
    child.message_count = None;
    let ended = store
        .update_session_metadata(&child)
        .expect("test operation should succeed");
    assert!(!ended.is_running);
    assert_eq!(ended.app_session_id, started.app_session_id);
    assert_eq!(ended.title, "child");
    assert_eq!(ended.message_count, 1);
    assert_eq!(ended.parent_session.as_deref(), Some("parent"));
}

#[test]
fn failed_live_update_rolls_back_without_changing_archive_state() {
    let temp = tempfile::tempdir().expect("test operation should succeed");
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))
        .expect("test operation should succeed");
    let update = metadata("archived");
    store
        .update_session_metadata(&update)
        .expect("test operation should succeed");
    store
        .set_session_archived(&update.path, true)
        .expect("test operation should succeed");
    let before = store
        .cached_sessions("")
        .expect("test operation should succeed");
    store
        .connection
        .execute_batch(
            "CREATE TRIGGER fail_update BEFORE UPDATE ON sessions
        BEGIN SELECT RAISE(ABORT, 'test write failure'); END;",
        )
        .expect("test operation should succeed");
    assert!(store.update_session_metadata(&update).is_err());
    assert_eq!(
        store
            .cached_sessions("")
            .expect("test operation should succeed"),
        before
    );
}

#[cfg(unix)]
#[test]
fn live_metadata_rekeys_a_legacy_project_alias() {
    let temp = tempfile::tempdir().expect("test operation should succeed");
    let database = temp.path().join("state.sqlite3");
    let project = temp.path().join("project");
    let alias = temp.path().join("project-alias");
    let session_path = temp.path().join("session.jsonl");
    let raw_locator = temp.path().join("synthetic/../session.jsonl");
    fs::create_dir(&project).expect("test operation should succeed");
    fs::write(&session_path, "{}").expect("test operation should succeed");
    symlink(&project, &alias).expect("test operation should succeed");
    let project = project
        .canonicalize()
        .expect("test operation should succeed");
    let mut update = metadata("legacy");
    update.project = project.clone();
    update.path = session_path
        .canonicalize()
        .expect("test operation should succeed");
    let mut store = StateStore::open_at(&database).expect("test operation should succeed");
    store
        .update_session_metadata(&update)
        .expect("test operation should succeed");
    store
        .connection
        .execute(
            "UPDATE sessions SET locator=?1",
            [raw_locator.to_string_lossy()],
        )
        .expect("test operation should succeed");
    store
        .connection
        .execute(
            "UPDATE projects SET path=?1 WHERE path=?2",
            params![alias.to_string_lossy(), project.to_string_lossy()],
        )
        .expect("test operation should succeed");

    assert_eq!(
        store
            .cached_sessions("")
            .expect("test operation should succeed")[0]
            .project,
        project
    );
    store
        .update_session_metadata(&update)
        .expect("test operation should succeed");
    let stored_project: String = store
        .connection
        .query_row(
            "SELECT p.path FROM sessions s JOIN projects p ON p.id=s.project_id",
            [],
            |row| row.get(0),
        )
        .expect("test operation should succeed");
    assert_eq!(stored_project, project.to_string_lossy());
    let stored_locator: String = store
        .connection
        .query_row("SELECT locator FROM sessions", [], |row| row.get(0))
        .expect("test operation should succeed");
    assert_eq!(stored_locator, update.path.to_string_lossy());
}

#[test]
fn legacy_synthetic_locator_mutators_use_canonical_identity() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let project = temp.path().join("project");
    std::fs::create_dir(&project).map_err(|error| error.to_string())?;
    let project = project.canonicalize().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let normal = ["archive", "relocate", "delete", "queued"].map(|id| {
        (
            id,
            temp.path().join(format!("{id}.jsonl")),
            temp.path().join(format!("legacy/../{id}.jsonl")),
        )
    });
    for (id, path, raw_locator) in &normal {
        let mut update = metadata(id);
        update.path = path.clone();
        update.project = project.clone();
        store.update_session_metadata(&update)?;
        store
            .connection
            .execute(
                "UPDATE sessions SET locator=?1 WHERE backend_id=?2",
                params![raw_locator.to_string_lossy(), id],
            )
            .map_err(|error| error.to_string())?;
    }

    let archive = &normal[0].1;
    let relocate_source = &normal[1].1;
    let delete = &normal[2].1;
    let queued = &normal[3].1;
    store.enqueue_prompt(
        &format!("session:{}", queued.display()),
        Backend::Codex,
        &project,
        Some(queued),
        crate::protocol::PromptMode::Normal,
        "queued",
        &[],
    )?;
    let queued_row = store
        .cached_sessions("")?
        .into_iter()
        .find(|row| row.id == "queued")
        .expect("queued session");
    assert!(store.session_family_has_pending(&[queued_row])?);

    store.set_session_archived(archive, true)?;
    let archived: (String, bool) = store
        .connection
        .query_row(
            "SELECT locator, archived_at IS NOT NULL FROM sessions WHERE backend_id='archive'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(
        archived,
        (
            crate::sessions::normalize_session_path(archive)
                .to_string_lossy()
                .into_owned(),
            true
        )
    );

    let relocated = temp.path().join("relocated.jsonl");
    store.relocate_session_paths(&[(relocate_source.clone(), relocated.clone())], &project)?;
    let moved: String = store
        .connection
        .query_row(
            "SELECT locator FROM sessions WHERE backend_id='relocate'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(
        moved,
        crate::sessions::normalize_session_path(&relocated).to_string_lossy()
    );

    store.delete_session_state(std::slice::from_ref(delete))?;
    let deleted: bool = store
        .connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE backend_id='delete')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert!(!deleted);
    Ok(())
}

#[test]
fn ambiguous_legacy_synthetic_locator_does_not_mutate_a_session() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let locator = temp.path().join("session.jsonl");
    for id in ["first", "second"] {
        let mut update = metadata(id);
        update.path = temp.path().join(format!("seed-{id}.jsonl"));
        update.project = temp.path().to_path_buf();
        store.update_session_metadata(&update)?;
        store
            .connection
            .execute(
                "UPDATE sessions SET locator=?1 WHERE backend_id=?2",
                params![
                    temp.path()
                        .join(format!("legacy/{id}/../../session.jsonl"))
                        .to_string_lossy(),
                    id
                ],
            )
            .map_err(|error| error.to_string())?;
    }

    assert!(store.set_session_archived(&locator, true).is_err());
    let archived: i64 = store
        .connection
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE archived_at IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(archived, 0);
    Ok(())
}

#[test]
fn unavailable_project_round_trip_preserves_draft_composer_and_outbox() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let project = temp.path().join("project");
    let offline = temp.path().join("project-offline");
    std::fs::create_dir(&project).map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    let draft = crate::sessions::DraftSession::new(
        Some(Backend::Pi),
        "saved-work".into(),
        0,
        project.clone(),
        1,
    );
    store.save_registry(&crate::projects::Registry {
        projects: vec![project.clone()],
        excluded_projects: Vec::new(),
        drafts: vec![draft],
    })?;
    store.save_composer_session(&ComposerRecord {
        target: "draft:saved-work".into(),
        text: "unsent text".into(),
        cursor: 4,
        selection_start: 2,
        selection_end: 4,
        history: vec!["previous draft".into()].into(),
        ..Default::default()
    })?;
    store.enqueue_prompt(
        "draft:saved-work",
        Backend::Pi,
        &project,
        None,
        crate::protocol::PromptMode::Normal,
        "queued work",
        &[],
    )?;
    let before_registry = store.load_registry()?;
    let before_composer = store.load_composer_sessions()?;
    let before_queue = store.queued_prompts()?;
    drop(store);

    std::fs::rename(&project, &offline).map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&database)?;
    let projects = store.load_project_list()?;
    store.save_project_list(&projects)?;
    drop(store);
    std::fs::rename(&offline, &project).map_err(|error| error.to_string())?;

    let mut store = StateStore::open_at(&database)?;
    let restored = store.load_registry()?;
    assert_eq!(
        restored.projects,
        vec![project.canonicalize().map_err(|e| e.to_string())?]
    );
    assert_eq!(restored.drafts, before_registry.drafts);
    assert_eq!(store.load_composer_sessions()?, before_composer);
    assert_eq!(store.queued_prompts()?, before_queue);

    store.remove_draft("saved-work")?;
    drop(store);
    let reopened = StateStore::open_at(&database)?;
    assert!(reopened.load_registry()?.drafts.is_empty());
    assert!(reopened.load_composer_sessions()?.is_empty());
    assert!(reopened.queued_prompts()?.is_empty());
    Ok(())
}

#[test]
fn worker_family_native_ids_get_loadable_unique_locators() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    let mut parent = metadata("parent");
    parent.project = temp.path().to_path_buf();
    parent.path = temp.path().join("session-locators/codex-cli/parent");
    store.update_session_metadata(&parent)?;
    store.save_worker_family(&crate::agents::WorkerFamilyLink {
        child_key: None,
        parent_key: None,
        project: temp.path().to_path_buf(),
        parent_backend: Backend::Codex,
        parent_session: "parent".into(),
        child_backend: Backend::Codex,
        child_session: "new-child-id".into(),
        execution: None,
        routing: None,
    })?;

    let rows = store.cached_sessions("")?;
    let child = rows
        .iter()
        .find(|session| session.id == "new-child-id")
        .ok_or("missing child")?;
    assert_eq!(
        crate::agents::external_session_identity(&child.path),
        Some((Backend::Codex, "new-child-id".into()))
    );
    crate::agents::validate_session_move(std::slice::from_ref(child))?;
    let other_project = temp.path().join("other-project");
    store.save_worker_family(&crate::agents::WorkerFamilyLink {
        child_key: None,
        parent_key: None,
        project: other_project.clone(),
        parent_backend: Backend::Codex,
        parent_session: "parent".into(),
        child_backend: Backend::Codex,
        child_session: "new-child-id".into(),
        execution: None,
        routing: None,
    })?;
    store.save_worker_family(&crate::agents::WorkerFamilyLink {
        child_key: None,
        parent_key: None,
        project: temp.path().to_path_buf(),
        parent_backend: Backend::Codex,
        parent_session: "parent".into(),
        child_backend: Backend::OpenCode,
        child_session: "new-child-id".into(),
        execution: None,
        routing: None,
    })?;
    let identities: i64 = store
        .connection
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE harness='codex-cli' AND project_id=(SELECT id FROM projects WHERE path=?1) AND backend_id='parent'",
            [crate::sessions::normalize_session_path(temp.path()).to_string_lossy()],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(identities, 1);
    let scoped: Vec<(String, String)> = {
        let mut statement = store
            .connection
            .prepare(
                "SELECT p.path,s.locator FROM sessions s JOIN projects p ON p.id=s.project_id
                  WHERE s.harness='codex-cli' AND s.backend_id='new-child-id' ORDER BY p.path",
            )
            .map_err(|error| error.to_string())?;
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(|error| error.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| error.to_string())?
    };
    assert_eq!(scoped.len(), 2);
    assert_ne!(scoped[0].1, scoped[1].1);
    let families = store.load_worker_families()?;
    assert_eq!(families.len(), 3);
    assert!(
        families
            .iter()
            .any(|family| family.project == crate::sessions::normalize_session_path(&other_project))
    );
    assert!(families.iter().any(|family| {
        family.project == crate::sessions::normalize_session_path(temp.path())
            && family.parent_backend == Backend::Codex
            && family.child_backend == Backend::OpenCode
            && family.child_session == "new-child-id"
    }));
    let backend_isolation: i64 = store
        .connection
        .query_row(
            "SELECT COUNT(*) FROM sessions s JOIN projects p ON p.id=s.project_id
              WHERE p.path=?1 AND s.backend_id='new-child-id'",
            [crate::sessions::normalize_session_path(temp.path()).to_string_lossy()],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(backend_isolation, 2);
    Ok(())
}

#[test]
fn live_metadata_merges_family_placeholder_without_losing_related_state() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let mut store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let project = temp.path().to_path_buf();
    store.save_worker_family(&crate::agents::WorkerFamilyLink {
        child_key: None,
        parent_key: None,
        project: project.clone(),
        parent_backend: Backend::Codex,
        parent_session: "parent".into(),
        child_backend: Backend::Codex,
        child_session: "child".into(),
        execution: None,
        routing: Some(crate::agents::WorkerRouting {
            name: "research".into(),
            assignment: crate::agents::WorkerAssignment {
                harness_profile_id: None,
                profile: "fast".into(),
                execution: crate::agents::WorkerExecution {
                    harness: Backend::Codex,
                    provider: "openai".into(),
                    model: "saved-model".into(),
                    effort: None,
                    service_tier: None,
                },
            },
            access_mode: crate::agents::HarnessAccessMode::Auto,
        }),
    })?;
    store
        .connection
        .execute(
            "UPDATE sessions SET locator='parent',client_key='legacy-draft',
                    submitted=1,rail_order=42,created_ms=1
              WHERE harness='codex-cli' AND backend_id='parent'",
            [],
        )
        .map_err(|error| error.to_string())?;
    let placeholder_id: i64 = store
        .connection
        .query_row(
            "SELECT id FROM sessions WHERE harness='codex-cli' AND backend_id='parent'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    store
        .connection
        .execute(
            "INSERT INTO session_events(session_id,seq,t,schema_version,body)
             VALUES(?1,1,11,1,'{\"type\":\"legacy_event\",\"value\":\"kept\"}')",
            [placeholder_id],
        )
        .map_err(|error| error.to_string())?;
    store
        .connection
        .execute(
            "INSERT INTO session_models(session_id,provider,model,effort,service_tier)
             VALUES(?1,'legacy-provider','legacy-model','high','priority')",
            [placeholder_id],
        )
        .map_err(|error| error.to_string())?;
    let placeholders = store.cached_sessions("")?;
    let placeholder_parent = placeholders
        .iter()
        .find(|session| session.id == "parent")
        .ok_or("missing parent placeholder")?;
    store.save_composer_session(&ComposerRecord {
        target: format!("session:{}", placeholder_parent.path.display()),
        text: "kept draft".into(),
        ..Default::default()
    })?;
    store.enqueue_prompt(
        &format!("session:{}", placeholder_parent.path.display()),
        Backend::Codex,
        &project,
        Some(&placeholder_parent.path),
        crate::protocol::PromptMode::Normal,
        "kept prompt",
        &[],
    )?;
    let parent_path = temp.path().join("session-locators/codex-cli/parent");
    let child_path = temp.path().join("session-locators/codex-cli/child");
    let project_id: i64 = store
        .connection
        .query_row(
            "SELECT id FROM projects WHERE path=?1",
            [crate::sessions::normalize_session_path(&project).to_string_lossy()],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    store
        .connection
        .execute(
            "INSERT INTO sessions(
               project_id,harness,locator,backend_id,title,modified_ms,archived_at,created_ms
             ) VALUES(?1,'codex-cli',?2,'parent','discovered title',2,5,2)",
            params![
                project_id,
                crate::sessions::normalize_session_path(&parent_path).to_string_lossy()
            ],
        )
        .map_err(|error| error.to_string())?;
    let mut parent = metadata("parent");
    parent.project = project.clone();
    parent.path = parent_path.clone();
    let merged_parent = store.update_session_metadata(&parent)?;
    assert!(merged_parent.archived);
    let mut child = metadata("child");
    child.project = project.clone();
    child.path = child_path.clone();
    child.parent_session = Some("parent".into());
    store.update_session_metadata(&child)?;

    let parents: i64 = store
        .connection
        .query_row(
            "SELECT COUNT(*) FROM sessions WHERE harness='codex-cli' AND backend_id='parent'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(parents, 1);
    let composer = store.load_composer_sessions()?;
    assert_eq!(composer.len(), 1);
    assert_eq!(composer[0].text, "kept draft");
    assert_eq!(
        composer[0].target,
        format!("session:{}", merged_parent.path.display())
    );
    let queued = store.queued_prompts()?;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].message, "kept prompt");
    assert_eq!(
        queued[0].session.as_deref(),
        Some(merged_parent.path.as_path())
    );
    let cached = store.cached_sessions("")?;
    let saved_child = cached
        .iter()
        .find(|session| session.id == "child")
        .ok_or("missing child")?;
    assert_eq!(saved_child.parent_session.as_deref(), Some("parent"));
    assert_eq!(
        cached
            .iter()
            .find(|session| session.id == "parent")
            .ok_or("missing canonical parent")?
            .path,
        crate::sessions::normalize_session_path(&parent_path)
    );
    let family = store.load_worker_families()?;
    assert_eq!(family.len(), 1);
    assert_eq!(family[0].parent_session, "parent");
    assert_eq!(family[0].child_session, "child");
    assert_eq!(
        family[0]
            .routing
            .as_ref()
            .map(|routing| routing.name.as_str()),
        Some("research")
    );
    let draft = store
        .load_registry()?
        .drafts
        .into_iter()
        .find(|draft| draft.id == "legacy-draft")
        .ok_or("merged draft identity was lost")?;
    assert_eq!(draft.app_session_id, merged_parent.app_session_id);
    let draft_state: (bool, i64, i64) = store
        .connection
        .query_row(
            "SELECT submitted,rail_order,created_ms FROM sessions WHERE id=?1",
            [merged_parent.app_session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(draft_state, (true, 42, 1));
    let event_body: String = store
        .connection
        .query_row(
            "SELECT body FROM session_events WHERE session_id=?1 AND json_extract(body,'$.type')='legacy_event'",
            [merged_parent.app_session_id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&event_body).map_err(|error| error.to_string())?,
        serde_json::json!({"type":"legacy_event","value":"kept"})
    );
    let model: (String, String, Option<String>, Option<String>) = store
        .connection
        .query_row(
            "SELECT provider,model,effort,service_tier FROM session_models WHERE session_id=?1",
            [merged_parent.app_session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(
        model,
        (
            "legacy-provider".into(),
            "legacy-model".into(),
            Some("high".into()),
            Some("priority".into()),
        )
    );
    let foreign_key_errors: i64 = store
        .connection
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .map_err(|error| error.to_string())?;
    assert_eq!(foreign_key_errors, 0);
    Ok(())
}

#[test]
fn interrupted_prompts_remain_pending_and_retryable() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    let mut update = metadata("interrupted");
    update.project = temp.path().to_path_buf();
    update.path = temp.path().join("session-locators/codex-cli/interrupted");
    let session = store.update_session_metadata(&update)?;
    let ids = ["delivered", "discarded"]
        .map(|message| {
            store.enqueue_prompt(
                &format!("session:{}", session.path.display()),
                Backend::Codex,
                &session.project,
                Some(&session.path),
                crate::protocol::PromptMode::Normal,
                message,
                &[],
            )
        })
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    for id in &ids {
        store.begin_prompt(*id)?;
    }
    drop(store);

    let reopened = StateStore::open_at(&database)?;
    assert_eq!(reopened.queued_prompts()?.len(), 2);
    assert!(reopened.session_family_has_pending(std::slice::from_ref(&session))?);
    assert!(reopened.begin_prompt(ids[0]).is_ok());
    reopened.cancel_queued_prompts(&[ids[1]])?;
    assert_eq!(reopened.queued_prompts()?.len(), 1);
    assert!(reopened.session_family_has_pending(std::slice::from_ref(&session))?);
    Ok(())
}

#[test]
fn cancelling_pending_prompts_is_idempotent_and_scoped_to_exact_rows() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let store = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    let project = temp.path();
    let ids = ["first queued", "second queued", "already sending"]
        .map(|message| {
            store.enqueue_prompt(
                "draft:cancel-scope",
                Backend::Codex,
                project,
                None,
                crate::protocol::PromptMode::Normal,
                message,
                &[],
            )
        })
        .into_iter()
        .collect::<Result<Vec<_>, _>>()?;
    store.begin_prompt(ids[2])?;
    store.cancel_queued_prompts(&ids[..2])?;

    let later = store.enqueue_prompt(
        "draft:cancel-scope",
        Backend::Codex,
        project,
        None,
        crate::protocol::PromptMode::Normal,
        "must roll back",
        &[],
    )?;
    store.cancel_queued_prompts(&[ids[0], later])?;

    let mut statement = store
        .connection
        .prepare("SELECT id,message,state,error FROM outbox ORDER BY id")
        .map_err(|error| error.to_string())?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|error| error.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| error.to_string())?;
    assert_eq!(
        rows,
        vec![
            (ids[0], "first queued".into(), "cancelled".into(), None),
            (ids[1], "second queued".into(), "cancelled".into(), None),
            (ids[2], "already sending".into(), "pending".into(), None),
            (later, "must roll back".into(), "cancelled".into(), None),
        ]
    );
    Ok(())
}

#[test]
fn v12_migration_preserves_native_id_worker_family_links() -> Result<(), String> {
    let mut connection = Connection::open_in_memory().map_err(|error| error.to_string())?;
    let tx = connection
        .transaction()
        .map_err(|error| error.to_string())?;
    super::super::migrate_legacy::migrate_to_v11(&tx, 1)?;
    for (harness, id, locator, project) in [
        ("pi", "native-parent", "/sessions/parent.jsonl", "/project"),
        (
            "codex-cli",
            "native-child",
            "/locators/codex-cli/native-child",
            "/project",
        ),
        (
            "codex-cli",
            "native-child",
            "/other-project/codex-cli/native-child",
            "/other-project",
        ),
        (
            "opencode",
            "native-child",
            "/locators/opencode/native-child",
            "/project",
        ),
        (
            "pi",
            "native-parent",
            "/other-project/parent.jsonl",
            "/other-project",
        ),
    ] {
        tx.execute(
            "INSERT INTO sessions(path,id,project,title,first_user_message,timestamp,modified_ms,
             file_size,message_count,input_tokens,output_tokens,cache_read_tokens,cache_write_tokens,
             total_tokens,cost_micros,search_text,harness)
             VALUES(?1,?2,?3,'title','','',1,0,0,0,0,0,0,0,0,'',?4)",
            params![locator, id, project, harness],
        )
        .map_err(|error| error.to_string())?;
    }
    let link = crate::agents::WorkerFamilyLink {
        child_key: None,
        parent_key: None,
        project: "/project".into(),
        parent_backend: Backend::Pi,
        parent_session: "/sessions/parent.jsonl".into(),
        child_backend: Backend::Codex,
        child_session: "native-child".into(),
        execution: None,
        routing: None,
    };
    tx.execute(
        "INSERT INTO meta(key,value) VALUES('worker_family:child',?1)",
        [serde_json::to_string(&link).map_err(|error| error.to_string())?],
    )
    .map_err(|error| error.to_string())?;
    let unresolved = crate::agents::WorkerFamilyLink {
        child_session: "missing-child".into(),
        ..link.clone()
    };
    tx.execute(
        "INSERT INTO meta(key,value) VALUES('worker_family:missing',?1)",
        [serde_json::to_string(&unresolved).map_err(|error| error.to_string())?],
    )
    .map_err(|error| error.to_string())?;

    super::super::migrate_v12::migrate_v11_to_v12(&tx)?;

    let family: (String, String, String, String, String) = tx
        .query_row(
            "SELECT child.backend_id,child.harness,parent.backend_id,parent.harness,p.path
             FROM worker_families f
             JOIN sessions child ON child.id=f.child_id
             JOIN sessions parent ON parent.id=child.parent_id
             JOIN projects p ON p.id=child.project_id",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(
        family,
        (
            "native-child".into(),
            "codex-cli".into(),
            "native-parent".into(),
            "pi".into(),
            "/project".into()
        )
    );
    let legacy_link: bool = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='worker_family:child')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert!(!legacy_link);
    let unresolved_json: String = tx
        .query_row(
            "SELECT value FROM meta WHERE key='worker_family:missing'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(
        serde_json::from_str::<crate::agents::WorkerFamilyLink>(&unresolved_json)
            .map_err(|error| error.to_string())?,
        unresolved
    );
    Ok(())
}

#[test]
fn schema_v14_upgrade_preserves_retryable_outbox_rows() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    let mut update = metadata("v14-outbox");
    update.project = temp.path().to_path_buf();
    update.path = temp.path().join("session-locators/codex-cli/v14-outbox");
    let session = store.update_session_metadata(&update)?;
    let queued_id = store.enqueue_prompt(
        &format!("session:{}", session.path.display()),
        Backend::Codex,
        &session.project,
        Some(&session.path),
        crate::protocol::PromptMode::Normal,
        "still queued",
        &[],
    )?;
    let image = PromptImage::new("aGVsbG8=".into(), "image/png".into());
    let id = store.enqueue_prompt_with_presentation(
        &format!("session:{}", session.path.display()),
        Backend::Codex,
        &session.project,
        Some(&session.path),
        crate::protocol::PromptMode::FollowUp,
        "possibly delivered",
        Some("shown text"),
        Some("expanded text"),
        std::slice::from_ref(&image),
    )?;
    store.begin_prompt(id)?;
    let failed_id = store.enqueue_prompt(
        &format!("session:{}", session.path.display()),
        Backend::Codex,
        &session.project,
        Some(&session.path),
        crate::protocol::PromptMode::Normal,
        "already failed",
        &[],
    )?;
    store
        .connection
        .execute_batch(&format!(
            "UPDATE outbox SET created_ms=101,provider='queued-provider' WHERE id={queued_id};
                 UPDATE outbox SET submission_event_seq=7,provider='provider',model='model',
                        effort='high',service_tier='priority',error='old error',created_ms=102
                  WHERE id={id};
                 UPDATE outbox SET created_ms=103,model='failed-model' WHERE id={failed_id};"
        ))
        .map_err(|error| error.to_string())?;
    let persisted_images: String = store
        .connection
        .query_row("SELECT images_json FROM outbox WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .map_err(|error| error.to_string())?;
    drop(store);

    let connection = Connection::open(&database).map_err(|error| error.to_string())?;
    connection
        .execute_batch(&format!(
            "ALTER TABLE outbox RENAME TO outbox_v15;
             CREATE TABLE outbox (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               session_id INTEGER NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
               submission_event_seq INTEGER,
               mode TEXT NOT NULL,
               message TEXT NOT NULL,
               display_message TEXT,
               invocation TEXT,
               images_json TEXT NOT NULL DEFAULT '[]',
               provider TEXT,
               model TEXT,
               effort TEXT,
               service_tier TEXT,
               state TEXT NOT NULL DEFAULT 'queued'
                 CHECK (state IN ('queued', 'sending', 'failed', 'unknown', 'pending')),
               error TEXT,
               created_ms INTEGER NOT NULL
             );
             INSERT INTO outbox SELECT * FROM outbox_v15;
             UPDATE outbox SET state='queued' WHERE id={queued_id};
             UPDATE outbox SET state='sending' WHERE id={id};
             UPDATE outbox SET state='failed' WHERE id={failed_id};
             DROP TABLE outbox_v15;
             CREATE INDEX outbox_session_state ON outbox(session_id, state, id);
             UPDATE meta SET value='14' WHERE key='schema_version';",
        ))
        .map_err(|error| error.to_string())?;
    drop(connection);

    let reopened = StateStore::open_at(&database)?;
    assert_eq!(
        reopened
            .queued_prompts()?
            .iter()
            .map(|prompt| (prompt.id, prompt.message.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (queued_id, "still queued"),
            (id, "possibly delivered"),
            (failed_id, "already failed"),
        ]
    );
    let pending = reopened.queued_prompts()?;
    assert_eq!(pending[1].id, id);
    assert_eq!(pending[1].mode, crate::protocol::PromptMode::FollowUp);
    assert_eq!(pending[1].message, "possibly delivered");
    assert_eq!(pending[1].display_message.as_deref(), Some("shown text"));
    assert_eq!(pending[1].invocation.as_deref(), Some("expanded text"));
    assert_eq!(pending[1].images[0].clone().into_inline()?, image);
    let migrated_images: String = reopened
        .connection
        .query_row("SELECT images_json FROM outbox WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .map_err(|error| error.to_string())?;
    assert_eq!(migrated_images, persisted_images);
    let preserved: (i64, String, String, String, String, String, String, i64) = reopened
        .connection
        .query_row(
            "SELECT submission_event_seq,provider,model,effort,service_tier,state,error,created_ms
               FROM outbox WHERE id=?1",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            },
        )
        .map_err(|error| error.to_string())?;
    assert_eq!(
        preserved.0, 7,
        "submission event link must survive the table rebuild"
    );
    assert_eq!(
        (
            preserved.1.as_str(),
            preserved.2.as_str(),
            preserved.3.as_str(),
            preserved.4.as_str(),
            preserved.5.as_str(),
            preserved.6.as_str(),
        ),
        (
            "provider",
            "model",
            "high",
            "priority",
            "pending",
            "old error",
        )
    );
    assert_eq!(preserved.7, 102);
    let states: Vec<(i64, i64, String, String, Option<String>, i64)> = {
        let mut statement = reopened
            .connection
            .prepare("SELECT id,session_id,message,state,error,created_ms FROM outbox ORDER BY id")
            .map_err(|error| error.to_string())?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| error.to_string())?
    };
    assert_eq!(
        states,
        vec![
            (
                queued_id,
                session.app_session_id,
                "still queued".into(),
                "pending".into(),
                None,
                101,
            ),
            (
                id,
                session.app_session_id,
                "possibly delivered".into(),
                "pending".into(),
                Some("old error".into()),
                102,
            ),
            (
                failed_id,
                session.app_session_id,
                "already failed".into(),
                "pending".into(),
                None,
                103,
            ),
        ]
    );
    let failed_model: Option<String> = reopened
        .connection
        .query_row("SELECT model FROM outbox WHERE id=?1", [failed_id], |row| {
            row.get(0)
        })
        .map_err(|error| error.to_string())?;
    assert_eq!(failed_model.as_deref(), Some("failed-model"));
    let index_exists: bool = reopened
        .connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name='outbox_session_state')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    assert!(index_exists);
    let foreign_key_errors: i64 = reopened
        .connection
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .map_err(|error| error.to_string())?;
    assert_eq!(foreign_key_errors, 0);
    Ok(())
}

#[test]
fn worker_family_keys_keep_equal_native_ids_in_separate_profiles() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    let mut expected = Vec::new();
    for profile in [
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
    ] {
        let mut indexed = Vec::new();
        for id in ["same-parent", "same-child"] {
            let mut update = metadata(id);
            update.profile_id = Some(profile.into());
            update.project = temp.path().into();
            update.path = temp
                .path()
                .join("session-locators/profiles")
                .join(profile)
                .join("codex-cli")
                .join(id);
            indexed.push(store.update_session_metadata(&update)?);
        }
        let execution = crate::agents::WorkerExecution {
            harness: Backend::Codex,
            provider: "openai".into(),
            model: "test".into(),
            effort: None,
            service_tier: None,
        };
        let link = crate::agents::WorkerFamilyLink {
            project: temp.path().into(),
            child_backend: Backend::Codex,
            child_session: "same-child".into(),
            parent_backend: Backend::Codex,
            parent_session: "same-parent".into(),
            child_key: Some(indexed[1].key()),
            parent_key: Some(indexed[0].key()),
            execution: Some(execution.clone()),
            routing: Some(crate::agents::WorkerRouting {
                name: "review".into(),
                assignment: crate::agents::WorkerAssignment {
                    profile: "inherit".into(),
                    harness_profile_id: Some(profile.into()),
                    execution,
                },
                access_mode: crate::agents::HarnessAccessMode::Sandboxed,
            }),
        };
        store.save_worker_family(&link)?;
        expected.push((indexed[0].key(), indexed[1].key()));
    }
    drop(store);
    let restored = StateStore::open_at(&database)?.load_worker_routes()?;
    assert_eq!(restored.len(), 2);
    for (parent, child) in expected {
        assert!(
            restored
                .iter()
                .any(|link| link.parent_key.as_ref() == Some(&parent)
                    && link.child_key.as_ref() == Some(&child))
        );
    }
    Ok(())
}

#[test]
fn relocate_session_paths_with_ids_rewrites_backend_ids_and_preserves_app_id() -> Result<(), String>
{
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let source_project = temp.path().join("proj-a");
    let target_project = temp.path().join("proj-b");
    std::fs::create_dir_all(&source_project).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&target_project).map_err(|error| error.to_string())?;

    let mut store = StateStore::open_at(&database)?;
    let root_old = temp.path().join("locators/antigravity-acp/root-old");
    let child_old = temp.path().join("locators/antigravity-acp/child-old");
    let root_new = temp.path().join("locators/antigravity-acp/root-new");
    let child_new = temp.path().join("locators/antigravity-acp/child-new");

    let root = SessionSummary::from_cached_for_harness(
        "root-old".into(),
        Backend::Antigravity,
        root_old.clone(),
        source_project.clone(),
        "Moved Antigravity session".into(),
        String::new(),
        "2026-12-08T12:00:00Z".into(),
        None,
        std::time::SystemTime::now(),
        4,
        Default::default(),
        false,
        false,
        String::new(),
    );
    let child = SessionSummary::from_cached_for_harness(
        "child-old".into(),
        Backend::Antigravity,
        child_old.clone(),
        source_project.clone(),
        "Child worker".into(),
        String::new(),
        "2026-12-08T12:00:01Z".into(),
        Some("root-old".into()),
        std::time::SystemTime::now(),
        2,
        Default::default(),
        false,
        false,
        String::new(),
    );
    store.index_sessions(&[root, child], false)?;
    let before = store.cached_sessions("")?;
    let root_app_id = before
        .iter()
        .find(|s| s.id == "root-old")
        .ok_or("missing root")?
        .app_session_id;

    store.relocate_session_paths_with_ids(
        &[
            (root_old.clone(), root_new.clone()),
            (child_old.clone(), child_new.clone()),
        ],
        &[
            ("root-old".into(), "root-new".into()),
            ("child-old".into(), "child-new".into()),
        ],
        &target_project,
    )?;

    let after = store.cached_sessions("")?;
    let moved_root = after
        .iter()
        .find(|s| s.app_session_id == root_app_id)
        .ok_or("missing moved root")?;
    assert_eq!(moved_root.id, "root-new");
    assert_eq!(
        moved_root.path,
        crate::sessions::normalize_session_path(&root_new)
    );
    assert_eq!(
        moved_root.project,
        crate::sessions::normalize_session_path(&target_project)
    );
    assert_eq!(moved_root.title, "Moved Antigravity session");

    let moved_child = after
        .iter()
        .find(|s| s.id == "child-new")
        .ok_or("missing moved child")?;
    assert_eq!(moved_child.parent_session.as_deref(), Some("root-new"));
    assert_eq!(
        moved_child.project,
        crate::sessions::normalize_session_path(&target_project)
    );
    Ok(())
}
