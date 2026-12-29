use super::*;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn fixture(database: &Path) -> TestResult<StateStore> {
    let store = StateStore::open_at(database)?;
    store.connection.execute_batch(
        "INSERT INTO projects(id,path,added_ms) VALUES(1,'/project',1);
         INSERT INTO sessions(id,project_id,harness,locator,backend_id,archived_at,modified_ms,created_ms,title) VALUES
           (1,1,'pi','/shared','one',1,1,1,'archived'),
           (2,1,'codex-cli','/shared','two',NULL,2,2,'other'),
           (3,1,'opencode','/child','three',NULL,3,3,'third');
         INSERT INTO session_events SELECT id,1,1,1,'{}' FROM sessions;
         INSERT INTO outbox(id,session_id,mode,message,created_ms)
           SELECT id,id,'normal','unsent',1 FROM sessions;
         INSERT INTO composer_sessions(session_id,text,cursor,selection_start,selection_end,history_json,updated_ms)
           VALUES(2,'keep',4,4,4,'[]',1);"
    )?;
    Ok(store)
}

#[test]
fn rename_never_merges_a_second_locator_or_recreates_a_removed_session() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = fixture(&dir.path().join("db"))?;
    store.connection.execute(
        "INSERT INTO sessions(id,project_id,harness,locator,backend_id,modified_ms,created_ms,title)
         VALUES(4,1,'pi','/duplicate','one',1,1,'second')",
        [],
    )?;
    let first = store.cached_session(1)?.expect("first");
    let second = store.cached_session(4)?.expect("second");
    store.validate_session_rename(&second)?;
    assert_eq!(
        store
            .save_session_title(&second, "New title")?
            .app_session_id,
        4
    );
    assert_eq!(store.cached_session(1)?, Some(first.clone()));
    assert_eq!(
        store.cached_session(4)?.expect("renamed").title,
        "New title"
    );
    store
        .connection
        .execute("DELETE FROM sessions WHERE id=4", [])?;
    assert!(store.save_session_title(&second, "Late").is_err());
    assert_eq!(store.cached_session(1)?, Some(first));
    assert!(store.cached_session(4)?.is_none());
    Ok(())
}

#[test]
fn shared_path_changes_only_the_confirmed_record() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = fixture(&dir.path().join("db"))?;
    let pi = store.cached_session(1)?.expect("archived session");
    let other = store.cached_session(2)?.expect("active session");
    store
        .connection
        .execute("UPDATE sessions SET parent_id=2 WHERE id=3", [])?;
    let child = store.cached_session(3)?.unwrap();
    assert!(
        store
            .validate_session_operation(&[pi.clone(), child], true)
            .is_err()
    );
    store.set_session_access_mode(&pi.path, pi.harness, agents::HarnessAccessMode::Sandboxed)?;
    assert_eq!(store.session_access_mode(&pi.path)?, None);
    assert_eq!(
        store.session_access_mode_for_backend(&other.path, Some(other.harness))?,
        None
    );
    let operation = store.begin_session_operation(std::slice::from_ref(&pi), None, true)?;
    assert!(
        store
            .set_app_session_archived(sessions::AppSessionId::try_from(pi.app_session_id)?, false)
            .is_err()
    );
    {
        let tx = store.connection.transaction()?;
        assert!(
            crate::identity::merge_session(&tx, other.app_session_id, pi.app_session_id).is_err()
        );
    }
    assert!(
        store
            .enqueue_prompt(
                &sessions::session_target(&pi.path),
                pi.harness,
                &pi.project,
                Some(&pi.path),
                PromptMode::Normal,
                "late",
                &[]
            )
            .is_err()
    );
    store.record_session_progress(&operation, &[pi.target()], None)?;
    store.finish_session_operation(operation)?;
    assert!(store.cached_session(1)?.is_none());
    assert_eq!(store.cached_session(2)?, Some(other));
    assert_eq!(
        store
            .queued_prompts()?
            .iter()
            .map(|p| p.id)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    let remaining: String = store.connection.query_row(
        "SELECT c.text FROM composer_sessions c JOIN session_events e ON c.session_id=e.session_id WHERE c.session_id=2",
        [],|r|r.get(0))?;
    assert_eq!(remaining, "keep");
    Ok(())
}

#[test]
fn only_confirmed_backend_changes_survive_partial_failure() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = fixture(&dir.path().join("db"))?;
    store
        .connection
        .execute("UPDATE sessions SET parent_id=1 WHERE id=3", [])?;
    let root = store.cached_session(1)?.expect("root");
    let child = store.cached_session(3)?.expect("child");
    let dest = Path::new("/moved");
    assert!(
        store
            .validate_session_operation(std::slice::from_ref(&root), true)
            .is_err()
    );
    let family = [root, child];
    assert!(store.validate_session_operation(&family, false).is_err());
    let operation = store.begin_session_operation(&family, Some(dest), true)?;
    let transfer = SessionTransfer {
        root: "/new".into(),
        paths: HashMap::from([(family[0].path.clone(), "/new".into())]),
        ids: HashMap::from([("one".into(), "moved".into())]),
    };
    store.record_session_progress(&operation, &[family[0].target()], Some(&transfer))?;
    store.fail_session_operation(operation, "second backend refused", &[])?;
    let moved = store.cached_session(1)?.expect("moved root");
    assert_eq!(
        (moved.path, moved.project, moved.id),
        (transfer.root, dest.to_owned(), "moved".to_owned())
    );
    assert_eq!(
        store.cached_session(2)?.expect("unrelated").path,
        Path::new("/shared")
    );
    assert_eq!(
        store.cached_session(3)?.expect("unmoved child").project,
        family[1].project
    );
    assert_eq!(
        store
            .queued_prompts()?
            .iter()
            .map(|p| p.id)
            .collect::<Vec<_>>(),
        [2, 3]
    );
    Ok(())
}

#[test]
fn failed_local_cleanup_preserves_confirmations_and_refusals_after_restart() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("db");
    let mut store = fixture(&db)?;
    store
        .connection
        .execute("UPDATE sessions SET parent_id=1 WHERE id=3", [])?;
    store.connection.execute_batch(
        "INSERT INTO sessions(id,project_id,harness,locator,backend_id,parent_id,modified_ms,created_ms,title)
         VALUES(4,1,'pi','/refused','four',1,1,1,'sibling'),
               (5,1,'pi','/canonical','four',NULL,1,1,'canonical');",
    )?;
    let family = [
        store.cached_session(1)?.unwrap(),
        store.cached_session(3)?.unwrap(),
        store.cached_session(4)?.unwrap(),
    ];
    let operation = store.begin_session_operation(&family, None, true)?;
    store.record_session_progress(&operation, &[family[1].target()], None)?;
    store.connection.execute_batch(
        "CREATE TEMP TRIGGER reject_cleanup BEFORE DELETE ON sessions WHEN old.id=3
         BEGIN SELECT RAISE(ABORT,'write failure'); END;",
    )?;
    assert!(
        store
            .fail_session_operation(operation, "root refused", &[])
            .is_err()
    );
    assert!(store.cached_session(3)?.is_some());
    assert!(store.queued_prompt(3)?.is_some());
    // Metadata can merge the refused sibling while local cleanup is pending.
    let tx = store.connection.transaction()?;
    identity::merge_session(&tx, 5, 4)?;
    tx.commit()?;
    drop(store);
    let mut store = StateStore::open_at(&db)?;
    store.recover_session_operations()?;
    store.recover_session_operations()?;
    assert!(store.cached_session(3)?.is_none());
    assert!(store.queued_prompt(3)?.is_none());
    assert!(store.cached_session(5)?.is_some());
    assert_eq!(store.cached_session(1)?.as_ref(), Some(&family[0]));
    store.begin_prompt(1)?;
    assert!(store.queued_prompt(2)?.is_some());
    Ok(())
}

#[test]
fn failed_rollback_holds_only_uncertain_targets_across_reopen() -> TestResult {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("db");
    let mut store = fixture(&db)?;
    store
        .connection
        .execute("UPDATE sessions SET parent_id=1 WHERE id IN (2,3)", [])?;
    let family = [1, 2, 3].map(|id| store.cached_session(id).unwrap().unwrap());
    let operation = store.begin_session_operation(&family, Some(Path::new("/moved")), true)?;
    let transfer = SessionTransfer::unchanged(&family[..1])?;
    store.record_session_progress(&operation, &[family[0].target()], Some(&transfer))?;
    store.fail_session_operation(operation, "rollback not confirmed", &[family[2].target()])?;
    drop(store);
    let mut store = StateStore::open_at(&db)?;
    assert!(store.recover_session_operations().is_err());
    assert_eq!(
        store.cached_session(1)?.unwrap().project,
        Path::new("/moved")
    );
    assert!(store.queued_prompt(3)?.is_some());
    assert!(store.begin_prompt(3).is_err());
    assert_eq!(
        store
            .queued_prompts()?
            .iter()
            .map(|p| p.id)
            .collect::<Vec<_>>(),
        [2]
    );
    store.begin_prompt(2)?;
    Ok(())
}

#[test]
fn uncertain_and_stale_operations_never_delete_a_replacement() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = fixture(&dir.path().join("db"))?;
    let row = store.cached_session(1)?.expect("root");
    let operation = store.begin_session_operation(std::slice::from_ref(&row), None, true)?;
    assert!(store.recover_session_operations().is_err());
    assert!(store.begin_prompt(1).is_err());
    assert!(store.queued_prompt(1)?.is_some());
    assert!(!store.queued_prompts()?.iter().any(|q| q.id == 1));
    store.record_session_progress(&operation, &[row.target()], None)?;
    store.connection.execute(
        "UPDATE sessions SET backend_id='replacement' WHERE id=1",
        [],
    )?;
    assert!(store.finish_session_operation(operation).is_err());
    assert!(store.recover_session_operations().is_err());
    assert_eq!(store.cached_session(1)?.expect("intact").id, "replacement");
    Ok(())
}

#[test]
fn malformed_group_numbers_leave_a_visible_recovery_error() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = fixture(&dir.path().join("db"))?;
    store.connection.execute_batch(
        "INSERT INTO session_ops(session_id,kind,intent_json,created_ms) VALUES
         (1,'move',json_object('group','1'),1),(2,'delete',json_object('group',1.5),1);",
    )?;
    assert!(store.recover_session_operations().is_err());
    Ok(())
}

#[test]
fn corrupt_or_rebound_intents_do_not_block_other_families() -> TestResult {
    let dir = tempfile::tempdir()?;
    let mut store = fixture(&dir.path().join("db"))?;
    let row = store.cached_session(1)?.expect("archived session");
    let operation = store.begin_session_operation(std::slice::from_ref(&row), None, true)?;
    store.record_session_progress(&operation, &[row.target()], None)?;
    store.connection.execute_batch(
        "UPDATE session_ops SET session_id=2 WHERE session_id=1;
         INSERT INTO session_ops(session_id,kind,intent_json,created_ms) VALUES(1,'delete','{',1);",
    )?;
    assert!(store.finish_session_operation(operation).is_err());
    let child = store.cached_session(3)?.expect("unrelated session");
    let operation = store.begin_session_operation(std::slice::from_ref(&child), None, true)?;
    store.record_session_progress(&operation, &[child.target()], None)?;
    assert!(store.recover_session_operations().is_err());
    assert_eq!(store.cached_session(1)?, Some(row));
    assert!(store.cached_session(2)?.is_some());
    assert!(store.cached_session(3)?.is_none());
    Ok(())
}
