use super::*;
use rusqlite::StatementStatus::{FullscanStep, Sort, VmStep};

#[test]
fn bounded_reads_after_v34_upgrade() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("store");
    let store = StateStore::open_at(&path)?;
    let db = &store.connection;
    let indexes = |db: &Connection| -> rusqlite::Result<Vec<String>> {
        db.prepare(
            "SELECT sql FROM sqlite_schema WHERE type='index' AND sql IS NOT NULL
                    AND tbl_name IN ('outbox','session_events','session_ops') ORDER BY name",
        )?
        .query_map([], |row| row.get(0))?
        .collect()
    };
    let fresh = indexes(db)?;
    db.execute_batch(
        "DROP INDEX outbox_pending;
         DROP INDEX session_latest_metrics;
         DROP INDEX session_latest_control;
         DROP INDEX client_prompt_submission;
         DROP INDEX client_accepted_prompt;
         DROP INDEX outbox_submission;
         DROP INDEX pending_session_operation;
         UPDATE meta SET value='34' WHERE key='schema_version';
         INSERT INTO projects(id,path,added_ms) VALUES(1,'/a',1);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000)
         INSERT INTO sessions(id,project_id,harness,locator,modified_ms,created_ms)
         SELECT i,1,'pi','/s'||i,0,0 FROM n;
         INSERT INTO session_ops(session_id,kind,intent_json,state,created_ms)
         VALUES(2,'move','{}','failed',1),(2,'rename','{}','pending',2),(2,'move','{}','pending',3);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<100000)
         INSERT INTO outbox(session_id,mode,message,state,created_ms)
         SELECT ((i-1)%1000)+1,'normal','msg',CASE WHEN i%10000=0 THEN 'pending' ELSE 'acked' END,i FROM n;
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<10000)
         INSERT INTO session_events SELECT 1,i,42,1,CASE
           WHEN i%20=0 THEN json_object('type','session_metrics','metrics',json_object('tokens',i))
           WHEN i%100=1 THEN json_object('type','session_control_selection','control','effort','value','high')
           ELSE json_object('type','prompt_dispatch','submissionId','r'||i) END FROM n;
         INSERT INTO session_events VALUES(1,10001,42,1,json_object('type','session_control_selection','control','effort','value',NULL));",
    )?;
    drop(store);
    let mut store = StateStore::open_at(&path)?;
    let db = &store.connection;
    assert_eq!(schema_version(db)?, Some(SCHEMA_VERSION));
    assert_eq!(indexes(db)?, fresh);
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM session_ops", [], |row| row
            .get::<_, i64>(0))?,
        3
    );
    let insert_delete =
        "INSERT INTO session_ops(session_id,kind,intent_json,created_ms) VALUES(2,'delete','{}',4)";
    assert_eq!(
        db.execute(insert_delete, [])
            .expect_err("overlapping operation")
            .sqlite_error_code(),
        Some(ErrorCode::ConstraintViolation)
    );
    db.execute(
        "UPDATE session_ops SET state='done' WHERE kind='move' AND state='pending'",
        [],
    )?;
    db.execute(insert_delete, [])?;
    for stats in ["", "ANALYZE"] {
        db.execute_batch(stats)?;
        for sql in [
            "SELECT id FROM outbox WHERE state='pending' ORDER BY id",
            session_metrics::LATEST_METRICS,
            session_controls::LATEST_CONTROLS,
        ] {
            let mut statement = db.prepare(sql)?;
            let args = if statement.parameter_count() == 0 {
                params![]
            } else {
                params![1]
            };
            let mut rows = statement.query(args)?;
            while rows.next()?.is_some() {}
            drop(rows);
            let steps = statement.get_status(VmStep);
            let scans = statement.get_status(FullscanStep);
            let sorts = statement.get_status(Sort);
            assert!(
                steps < 500 && scans <= 10 && sorts == 0,
                "{stats} {sql}: {steps} VM steps, {scans} scan steps, {sorts} sorts"
            );
        }
    }
    assert_eq!(
        store.load_app_session_controls(1)?,
        [SessionControlSelection::Effort(None)]
    );
    let session = Path::new("/s1");
    assert_eq!(
        store.load_session_facts(Backend::Pi, session)?.metrics["tokens"],
        10000
    );
    store.save_session_facts(
        Backend::Pi,
        Path::new("/a"),
        session,
        &SessionFacts {
            metrics: serde_json::json!({"totalCost": 1}),
            ..Default::default()
        },
    )?;
    assert_eq!(
        store.load_session_facts(Backend::Pi, session)?.metrics,
        serde_json::json!({"tokens":10000,"totalCost":1})
    );
    Ok(())
}
