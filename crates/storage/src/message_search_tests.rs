use super::*;
use serde_json::json;

#[test]
fn search_indexes_visible_messages_and_tracks_edits_and_deletes()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("search.sqlite");
    let store = SharedStateStore::open_at(&db)?;
    let path = dir.path().join("test");
    let session = TranscriptSession {
        harness: Backend::Codex,
        path: &path,
        project: dir.path(),
        profile_id: None,
    };
    let messages = [
        json!({"role":"user","content":"Find src/foo.rs and کتاب"}),
        json!({"role":"assistant","content":[
            {"type":"thinking","thinking":"private"},
            {"type":"toolCall","arguments":{"text":"hidden"}},
            {"type":"text","text":"The A142 installed the APK.\n::git-commit{cwd=\"/example\"}"}
        ]}),
        json!({"role":"toolResult","content":"noisy"}),
        json!({"role":"assistant","content":[{"type":"text","text":r#"::browser-complete{title="Inspected the window"}"#}]}),
    ];
    assert!(store.replace_transcript(session, 0, &messages, &Value::Null)?);
    let lock = store.lock()?;
    let hits = store.search_messages("a14 apk", || false)?;
    assert_eq!(hits.len(), 1);
    assert!(!hits[0].user);
    assert!(hits[0].excerpt.contains("A142"));
    assert_eq!(hits[0].prefix, "The A142 installed the APK.");
    assert!(store.search_messages("کتاب foo.rs", || false)?[0].user);
    for term in ["noisy", "hidden", "private", "\" OR *", "()", "not-here"] {
        assert!(store.search_messages(term, || false)?.is_empty());
    }
    // An older installation indexed the raw browser footer as a message.
    lock.connection.execute_batch(
        "DELETE FROM meta WHERE key='message_search_projection';
         INSERT INTO message_search_parts(session_id,item_key,text)
         SELECT session_id,item_key,'::browser-complete' FROM transcript_messages WHERE ordinal=3;",
    )?;
    drop(lock);
    let store = SharedStateStore::open_at(&db)?;
    assert!(
        store
            .search_messages("browser-complete", || false)?
            .is_empty()
    );
    let live = |text: &str| json!({"role":"assistant","content":[{"type":"text","text":text}]});
    store.upsert_transcript_items(session, &[("stream".into(), live("first"))], false)?;
    assert_eq!(store.search_messages("first", || false)?.len(), 1);
    store.upsert_transcript_items(session, &[("stream".into(), live("partial"))], false)?;
    let ticket = store.lock()?.connection.query_row(
        "SELECT ticket FROM message_search_pending",
        [],
        |row| row.get::<_, i64>(0),
    )?;
    store.upsert_transcript_items(session, &[("stream".into(), live("second"))], false)?;
    {
        let mut store = store.lock()?;
        assert!(!index_batch(&mut store.connection, ticket)?);
        assert!(find_matches(&store.connection, "first")?.is_empty());
    }
    assert!(store.search_messages("first", || false)?.is_empty());
    assert_eq!(store.search_messages("second", || false)?.len(), 1);
    store
        .lock()?
        .connection
        .execute("DELETE FROM sessions WHERE id=?1", [hits[0].session_id])?;
    assert!(store.search_messages("second", || false)?.is_empty());
    assert!(store.search_messages("apk", || false)?.is_empty());
    Ok(())
}

#[test]
fn search_resumes_cancelled_batches_and_bounds_results() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let store = SharedStateStore::open_at(&dir.path().join("search.sqlite"))?;
    let path = dir.path().join("test");
    let session = TranscriptSession {
        harness: Backend::Codex,
        path: &path,
        project: dir.path(),
        profile_id: None,
    };
    let messages = (0..300)
        .map(|i| json!({"role":"user","content":format!("question {i}")}))
        .collect::<Vec<_>>();
    store.replace_transcript(session, 0, &messages, &Value::Null)?;
    let calls = std::cell::Cell::new(0);
    assert!(
        store
            .search_messages("question", || {
                calls.set(calls.get() + 1);
                calls.get() > 1
            })?
            .is_empty()
    );
    assert_eq!(store.search_messages("question", || false)?.len(), 100);
    assert_eq!(store.search_messages("question 256", || false)?.len(), 1);
    Ok(())
}
