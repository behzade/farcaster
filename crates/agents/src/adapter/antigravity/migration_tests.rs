use super::*;
use rusqlite::Connection;

fn create_sqlite_session(path: &Path, label: &str, wal: bool) -> Connection {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create session dir");
    }
    let conn = Connection::open(path).expect("open sqlite db");
    if wal {
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
            .expect("enable wal");
    }
    conn.execute_batch(&format!(
        "CREATE TABLE steps (idx INTEGER PRIMARY KEY, label TEXT);
         INSERT INTO steps VALUES (1, '{label}');"
    ))
    .expect("seed session db");
    conn
}

fn read_labels(path: &Path) -> Vec<String> {
    let conn = Connection::open(path).expect("open copied db");
    let mut stmt = conn
        .prepare("SELECT label FROM steps ORDER BY idx")
        .expect("prepare");
    stmt.query_map([], |row| row.get(0))
        .expect("query")
        .map(|row| row.expect("row"))
        .collect()
}

#[test]
fn inspect_returns_none_when_legacy_store_is_missing_or_already_migrated() {
    let home = tempfile::tempdir().expect("tempdir");
    assert_eq!(inspect_in(home.path()).expect("inspect empty"), None);

    let legacy_db = home
        .path()
        .join("antigravity-acp/conversations/session-a.db");
    let target_db = home
        .path()
        .join("antigravity-cli/conversations/session-a.db");
    drop(create_sqlite_session(&legacy_db, "legacy", false));
    drop(create_sqlite_session(&target_db, "existing", false));
    // 0-byte stub files left behind by interrupted launches are ignored
    fs::write(
        home.path()
            .join("antigravity-acp/conversations/empty-stub.db"),
        b"",
    )
    .expect("empty stub");

    assert_eq!(
        inspect_in(home.path()).expect("inspect already migrated"),
        None
    );
    let report = copy_sessions_in(home.path()).expect("copy ignores empty stub");
    assert_eq!(report.source_sessions, 1);
    assert_eq!(report.copied_sessions, 0);
    assert!(report.failed_sessions.is_empty());
    assert!(
        !home
            .path()
            .join("antigravity-cli/conversations/empty-stub.db")
            .exists()
    );
}

#[test]
fn inspect_and_copy_preserves_wal_sidecars_and_existing_target_sessions() {
    let home = tempfile::tempdir().expect("tempdir");
    let legacy = home.path().join("antigravity-acp");
    let target = home.path().join("antigravity-cli");

    // 1. Live WAL session with uncheckpointed commit + sidecars
    let wal_conn = create_sqlite_session(
        &legacy.join("conversations/session-wal.db"),
        "wal-committed",
        true,
    );
    fs::write(
        legacy.join("conversations/session-wal.meta"),
        r#"{"cwd":"/project/a"}"#,
    )
    .expect("meta");
    fs::create_dir_all(legacy.join("annotations")).expect("annotations");
    fs::write(
        legacy.join("annotations/session-wal.pbtxt"),
        "annotation-data",
    )
    .expect("annotation");
    fs::create_dir_all(legacy.join("brain/session-wal/.system_generated/logs")).expect("brain");
    fs::write(
        legacy.join("brain/session-wal/.system_generated/logs/transcript_full.jsonl"),
        "{\"step_index\":0}\n",
    )
    .expect("transcript");

    // 2. Normal session
    drop(create_sqlite_session(
        &legacy.join("conversations/session-new.db"),
        "fresh",
        false,
    ));

    // 3. Overlapping session already in target (must not be overwritten)
    drop(create_sqlite_session(
        &legacy.join("conversations/session-shared.db"),
        "legacy-version",
        false,
    ));
    drop(create_sqlite_session(
        &target.join("conversations/session-shared.db"),
        "target-version",
        false,
    ));

    // 4. Existing target-only session
    drop(create_sqlite_session(
        &target.join("conversations/session-cli-only.db"),
        "cli-only",
        false,
    ));

    // Preview must report exact counts before copying
    let preview = inspect_in(home.path())
        .expect("inspect")
        .expect("pending migration");
    assert_eq!(preview.backend, Backend::Antigravity);
    assert_eq!(preview.migration_id, MIGRATION_ID);
    assert_eq!(preview.source_sessions, 3);
    assert_eq!(preview.target_sessions_before, 2);
    assert_eq!(preview.copyable_sessions, 2);
    assert_eq!(preview.already_present_sessions, 1);
    assert_eq!(preview.target_sessions_after(), 4);

    // Run copy
    let report = copy_sessions_in(home.path()).expect("copy sessions");
    assert_eq!(report.source_sessions, 3);
    assert_eq!(report.target_sessions_before, 2);
    assert_eq!(report.target_sessions_after, 4);
    assert_eq!(report.copied_sessions, 2);
    assert_eq!(report.skipped_existing_sessions, 1);
    assert!(report.failed_sessions.is_empty());

    // WAL commit was captured cleanly
    assert_eq!(
        read_labels(&target.join("conversations/session-wal.db")),
        ["wal-committed"]
    );
    assert_eq!(
        read_labels(&target.join("conversations/session-new.db")),
        ["fresh"]
    );
    // Existing target session was NOT overwritten
    assert_eq!(
        read_labels(&target.join("conversations/session-shared.db")),
        ["target-version"]
    );
    // Sidecars were copied
    assert_eq!(
        fs::read_to_string(target.join("conversations/session-wal.meta")).expect("copied meta"),
        r#"{"cwd":"/project/a"}"#
    );
    assert_eq!(
        fs::read_to_string(target.join("annotations/session-wal.pbtxt")).expect("copied ann"),
        "annotation-data"
    );
    assert_eq!(
        fs::read_to_string(
            target.join("brain/session-wal/.system_generated/logs/transcript_full.jsonl")
        )
        .expect("copied brain"),
        "{\"step_index\":0}\n"
    );
    // Source remains intact
    assert!(legacy.join("conversations/session-wal.db").is_file());
    assert!(legacy.join("conversations/session-new.db").is_file());

    // Subsequent inspect sees nothing left to copy
    assert_eq!(inspect_in(home.path()).expect("re-inspect"), None);
    drop(wal_conn);
}

#[test]
fn copy_records_corrupt_sessions_as_failures_without_blocking_valid_ones() {
    let home = tempfile::tempdir().expect("tempdir");
    let legacy = home.path().join("antigravity-acp");
    let target = home.path().join("antigravity-cli");

    drop(create_sqlite_session(
        &legacy.join("conversations/good-session.db"),
        "good",
        false,
    ));
    fs::write(
        legacy.join("conversations/bad-session.db"),
        b"not a valid sqlite file",
    )
    .expect("write corrupt");

    let report = copy_sessions_in(home.path()).expect("copy partial");
    assert_eq!(report.source_sessions, 2);
    assert_eq!(report.target_sessions_before, 0);
    assert_eq!(report.target_sessions_after, 1);
    assert_eq!(report.copied_sessions, 1);
    assert_eq!(report.skipped_existing_sessions, 0);
    assert_eq!(report.failed_sessions.len(), 1);
    assert_eq!(report.failed_sessions[0].0, "bad-session");
    assert!(!target.join("conversations/bad-session.db").exists());
    assert_eq!(
        read_labels(&target.join("conversations/good-session.db")),
        ["good"]
    );
}

#[test]
fn legacy_standalone_binary_reports_no_migration() {
    let home = tempfile::tempdir().expect("tempdir");
    drop(create_sqlite_session(
        &home.path().join("antigravity-acp/conversations/s1.db"),
        "one",
        false,
    ));
    let mut command = std::process::Command::new("/opt/antigravity/agy_acp_server.par");
    command.env("GEMINI_HOME", home.path());
    assert_eq!(inspect(&command).expect("inspect legacy binary"), None);
}
