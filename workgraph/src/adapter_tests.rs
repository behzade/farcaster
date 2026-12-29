use crate::{
    adapter::SqliteAdapter,
    contract::{
        CompletionRequirement, EditAction, EditRequest, EditResult, SearchRequest, SearchResult,
    },
    core::WorkGraph,
};

#[test]
fn legacy_nodes_without_acceptance_remain_readable() {
    let node: crate::contract::Node = serde_json::from_value(serde_json::json!({
        "planNumber": 1,
        "number": 2,
        "title": "Legacy node",
        "files": [],
        "completion": "revision_or_observation",
        "version": 1,
        "createdAt": 0,
        "updatedAt": 0
    }))
    .expect("legacy node");

    assert!(node.acceptance.is_empty());
}

#[test]
fn legacy_walk_completion_is_materialized_as_global_task_completion() {
    let node: crate::contract::Node = serde_json::from_value(serde_json::json!({
        "planNumber": 1,
        "number": 2,
        "title": "Legacy node",
        "files": [],
        "completion": "revision_or_observation",
        "version": 1,
        "createdAt": 0,
        "updatedAt": 0
    }))
    .expect("legacy node");
    let graph = crate::contract::ProjectGraph {
        nodes: vec![node],
        steps: vec![crate::contract::WalkStep {
            id: 1,
            walk_number: 1,
            node_number: 2,
            parent_step: None,
            outcome: crate::contract::Outcome {
                note: "Legacy done".into(),
                evidence: crate::contract::Evidence {
                    kind: crate::contract::EvidenceKind::Observation,
                    reference: "legacy evidence".into(),
                },
            },
            completed_at: 10,
        }],
        ..crate::contract::ProjectGraph::default()
    };

    let state = graph.task_state(2).expect("legacy task state");
    assert!(state.owner.is_none());
    assert_eq!(
        state
            .completion
            .as_ref()
            .map(|completion| completion.session_id.as_str()),
        Some("legacy")
    );
}

#[test]
fn sqlite_schema_coexists_with_gui_state_tables() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("gui-state.sqlite3");
    let connection = rusqlite::Connection::open(&path).expect("database");
    connection
        .execute_batch(
            "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES('schema_version', '4');
             CREATE TABLE projects(path TEXT PRIMARY KEY, added_ms INTEGER NOT NULL);",
        )
        .expect("GUI schema fixture");
    drop(connection);

    let _adapter = SqliteAdapter::open(&path).expect("SQLite adapter");
    let connection = rusqlite::Connection::open(path).expect("database");
    assert_eq!(
        connection
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |row| row.get::<_, String>(0)
            )
            .expect("GUI schema version"),
        "4"
    );
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM projects", [], |row| row
                .get::<_, i64>(0))
            .expect("GUI projects"),
        0
    );
}

#[test]
fn unsupported_future_schema_is_rejected_without_creating_plan_tables() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("gui-state.sqlite3");
    let connection = rusqlite::Connection::open(&path).expect("database");
    connection
        .execute_batch(
            "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES('schema_version', '4');
             INSERT INTO meta VALUES('workgraph_schema_version', '99');",
        )
        .expect("future schema fixture");
    drop(connection);

    assert!(SqliteAdapter::open(&path).is_err());
    let connection = rusqlite::Connection::open(path).expect("database");
    let created = connection
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('wg_plan_store', 'wg_plan_receipts')",
            [],
            |row| row.get::<_, i64>(0),
        )
        .expect("plan table count");
    assert_eq!(created, 0);
}

#[test]
fn version_two_upgrade_retains_legacy_rows_without_reinterpreting_them() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("gui-state.sqlite3");
    let connection = rusqlite::Connection::open(&path).expect("database");
    connection
        .execute_batch(
            "CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
             INSERT INTO meta VALUES('workgraph_schema_version', '2');
             CREATE TABLE wg_issues(project_id INTEGER, number INTEGER, title TEXT);
             INSERT INTO wg_issues VALUES(1, 1, 'Legacy issue');",
        )
        .expect("version two fixture");
    drop(connection);

    let mut graph = WorkGraph::new(SqliteAdapter::open(&path).expect("upgrade"));
    let result = graph
        .search(&SearchRequest::Project {
            project: "/project".into(),
        })
        .expect("new project graph");
    assert!(matches!(result, SearchResult::Project(graph) if graph.plans.is_empty()));
    drop(graph);

    let connection = rusqlite::Connection::open(path).expect("database");
    assert_eq!(
        connection
            .query_row("SELECT count(*) FROM wg_issues", [], |row| row
                .get::<_, i64>(0))
            .expect("legacy rows"),
        1
    );
    assert_eq!(
        connection
            .query_row(
                "SELECT value FROM meta WHERE key='workgraph_schema_version'",
                [],
                |row| row.get::<_, String>(0),
            )
            .expect("schema version"),
        "4"
    );
}

#[test]
fn concurrent_sqlite_claim_has_exactly_one_owner() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("claims.sqlite3");
    let mut setup = WorkGraph::new(SqliteAdapter::open(&path).expect("setup adapter"));
    let EditResult::Tasks(snapshot) = setup
        .edit(&EditRequest {
            project: "/project".into(),
            idempotency_key: "create-task".into(),
            action: EditAction::CreateTasks {
                nodes: vec![crate::contract::NodeDraft {
                    title: "Exclusive task".into(),
                    acceptance: "One owner".into(),
                }],
                after: None,
                before: None,
            },
        })
        .expect("create task")
    else {
        panic!("tasks result");
    };
    let task = snapshot.plan.root_node;
    drop(setup);

    let adapters = [
        SqliteAdapter::open(&path).expect("first adapter"),
        SqliteAdapter::open(&path).expect("second adapter"),
    ];
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
    let handles = adapters
        .into_iter()
        .enumerate()
        .map(|(index, adapter)| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut graph = WorkGraph::new(adapter);
                barrier.wait();
                graph.edit(&EditRequest {
                    project: "/project".into(),
                    idempotency_key: format!("claim-{index}"),
                    action: EditAction::ClaimTask {
                        task,
                        session_id: format!("session-{index}"),
                        session_path: format!("/sessions/{index}.jsonl"),
                    },
                })
            })
        })
        .collect::<Vec<_>>();
    barrier.wait();
    let results = handles
        .into_iter()
        .map(|handle| handle.join().expect("claim thread"))
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(result, Err(crate::core::WorkGraphError::TaskClaimed)))
            .count(),
        1
    );

    let mut reopened = WorkGraph::new(SqliteAdapter::open(path).expect("reopen adapter"));
    let SearchResult::Project(project) = reopened
        .search(&SearchRequest::Project {
            project: "/project".into(),
        })
        .expect("project")
    else {
        panic!("project result");
    };
    assert!(
        project
            .task_state(task)
            .is_some_and(|state| state.owner.is_some())
    );
    assert_eq!(
        project
            .tasks
            .iter()
            .filter(|state| state.owner.is_some())
            .count(),
        1
    );
}

#[test]
fn sqlite_adapter_persists_plan_walk_and_session_across_instances() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let path = directory.path().join("gui-state.sqlite3");
    let mut graph = WorkGraph::new(SqliteAdapter::open(&path).expect("adapter"));
    let EditResult::Plan(snapshot) = graph
        .edit(&EditRequest {
            project: "/project".into(),
            idempotency_key: "create-plan".into(),
            action: EditAction::CreatePlan {
                title: "VCS integration".into(),
                root_title: "Current product".into(),
                files: vec!["apps/farcaster".into()],
                completion: CompletionRequirement::RevisionOrObservation,
            },
        })
        .expect("create plan")
    else {
        panic!("plan result");
    };
    let walk = snapshot.walk.expect("default walk");
    graph
        .edit(&EditRequest {
            project: "/project".into(),
            idempotency_key: "link".into(),
            action: EditAction::LinkSession {
                walk: walk.number,
                session_id: "session-1".into(),
                session_path: "/sessions/one.jsonl".into(),
            },
        })
        .expect("link session");
    drop(graph);

    let mut reopened = WorkGraph::new(SqliteAdapter::open(path).expect("reopen adapter"));
    let result = reopened
        .search(&SearchRequest::Plan {
            project: "/project".into(),
            plan: snapshot.plan.number,
            walk: Some(walk.number),
        })
        .expect("read plan");
    assert!(
        matches!(result, SearchResult::Plan(plan) if plan.nodes.len() == 1 && plan.sessions.len() == 1)
    );
}

#[test]
fn legacy_rows_migrate_on_edit_and_raw_import_replaces_split_data() {
    use crate::{StoredProject, project_store};
    for version in [1, 2, 3] {
        let mut db = rusqlite::Connection::open_in_memory().expect("database");
        db.execute_batch("CREATE TABLE meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE wg_plan_store(project TEXT PRIMARY KEY, data_json TEXT NOT NULL, updated_ms INTEGER NOT NULL);").expect("legacy schema");
        db.execute(
            "INSERT INTO meta VALUES('workgraph_schema_version',?1)",
            [version],
        )
        .expect("version");
        let mut old = StoredProject::new();
        old.next_plan_number = 12;
        let json = serde_json::to_string(&old).expect("old project");
        db.execute("INSERT INTO wg_plan_store VALUES('p',?1,1)", [&json])
            .expect("old row");
        SqliteAdapter::initialize_connection(&db).expect("upgrade");
        let load = |db: &rusqlite::Connection| {
            project_store::load(db, "p")
                .expect("read")
                .expect("project")
        };
        assert!(!load(&db).split);
        let request = EditRequest {
            project: "p".into(),
            idempotency_key: "create".into(),
            action: EditAction::CreatePlan {
                title: "Plan".into(),
                root_title: "Root".into(),
                files: vec![],
                completion: Default::default(),
            },
        };
        db.execute_batch("CREATE TRIGGER block_definition BEFORE INSERT ON wg_plan_parts BEGIN SELECT RAISE(ABORT,'blocked'); END;").expect("guard");
        assert!(
            WorkGraph::new(SqliteAdapter::borrow(&mut db))
                .edit(&request)
                .is_err()
        );
        assert_eq!(load(&db).value, old);
        db.execute_batch("DROP TRIGGER block_definition")
            .expect("retry");
        WorkGraph::new(SqliteAdapter::borrow(&mut db))
            .edit(&request)
            .expect("first edit");
        let upgraded = load(&db);
        assert!(upgraded.split);
        assert_eq!(upgraded.value.graph.plans[0].number, 12);
        // An older reader must fail instead of treating the header as a whole graph.
        let header: String = db
            .query_row("SELECT data_json FROM wg_plan_store", [], |row| row.get(0))
            .unwrap();
        assert!(serde_json::from_str::<StoredProject>(&header).is_err());
        db.execute("UPDATE wg_plan_store SET data_json=?1", [&json])
            .expect("raw import");
        assert_eq!(load(&db).value, old);
        assert_eq!(
            db.query_row("SELECT count(*) FROM wg_plan_parts", [], |row| row
                .get::<_, usize>(0))
                .expect("parts"),
            0
        );
    }
}

#[test]
fn chunked_history_rolls_back_replays_and_keeps_session_references_current() {
    use crate::{Evidence, EvidenceKind, NodeDraft, Outcome, project_store};
    let mut db = rusqlite::Connection::open_in_memory().expect("database");
    SqliteAdapter::initialize_connection(&db).expect("schema");
    let edit = |db: &mut rusqlite::Connection, key: String, action| {
        WorkGraph::new(SqliteAdapter::borrow(db)).edit(&EditRequest {
            project: "p".into(),
            idempotency_key: key,
            action,
        })
    };
    let load = |db: &rusqlite::Connection| {
        project_store::load(db, "p")
            .expect("load")
            .expect("project")
            .value
            .graph
    };
    edit(
        &mut db,
        "create".into(),
        EditAction::CreateTasks {
            nodes: (1..=34)
                .map(|i| NodeDraft {
                    title: format!("task {i}"),
                    acceptance: "done".into(),
                })
                .collect(),
            after: None,
            before: None,
        },
    )
    .expect("tasks");
    for task in 1..=34 {
        // By now only the last task chunk can change. Guard the other chunks and definition.
        if task == 33 {
            db.execute_batch(
                "CREATE TRIGGER reject_unrelated_part BEFORE UPDATE ON wg_plan_parts
                 WHEN OLD.kind='definition' OR (OLD.kind='tasks' AND OLD.ordinal<>2)
                 BEGIN SELECT RAISE(ABORT,'rewrote unrelated part'); END;",
            )
            .expect("guard unrelated parts");
        }
        edit(
            &mut db,
            format!("claim-{task}"),
            EditAction::ClaimTask {
                task,
                session_id: "owner".into(),
                session_path: "/owner".into(),
            },
        )
        .expect("claim");
        let complete = |db: &mut rusqlite::Connection| {
            edit(
                db,
                format!("complete-{task}"),
                EditAction::CompleteTask {
                    task,
                    session_id: "owner".into(),
                    outcome: Outcome {
                        note: "done".into(),
                        evidence: Evidence {
                            kind: EvidenceKind::Observation,
                            reference: format!("evidence {task}"),
                        },
                    },
                },
            )
        };
        if task == 33 {
            let before = load(&db);
            db.execute_batch(
                "CREATE TRIGGER reject_step BEFORE INSERT ON wg_plan_parts
                WHEN NEW.kind='steps' BEGIN SELECT RAISE(IGNORE); END;",
            )
            .expect("guard");
            assert!(complete(&mut db).is_err());
            assert_eq!(load(&db), before);
            db.execute_batch("DROP TRIGGER reject_step").expect("allow");
        }
        let result = complete(&mut db).expect("complete");
        assert_eq!(complete(&mut db).expect("replay"), result);
    }
    db.execute_batch("DROP TRIGGER reject_unrelated_part")
        .unwrap();
    let before = load(&db);
    assert!(before.tasks.iter().map(|state| state.task).eq(1..=34));
    assert_eq!(before.steps.len(), 34);
    let tx = db.transaction().expect("begin");
    crate::remap_session_keys(&tx, |_, id, _| (id == "owner").then(|| "merged".into()))
        .expect("remap");
    crate::delete_session_keys(&tx, &["merged".into()], 777).expect("detach");
    let after = load(&tx);
    assert!(after.sessions.is_empty());
    assert_eq!(after.steps, before.steps);
    assert!(
        after
            .tasks
            .iter()
            .all(|task| task.completion.as_ref().expect("done").session_id == "merged")
    );
    tx.rollback().expect("rollback");
    assert_eq!(load(&db), before);
    // A repair may change a part without touching the project header.
    db.execute(
        "UPDATE wg_plan_parts SET data_json=json_set(data_json,'$[0].completion.sessionId','imported')
         WHERE kind='tasks' AND ordinal=0",
        [],
    )
    .expect("repair attribution");
    crate::remap_session_keys(&db, |_, id, _| (id == "imported").then(|| "owner".into()))
        .expect("remap repaired session");
    assert_eq!(load(&db).tasks[0].completion, before.tasks[0].completion);
    db.execute(
        "DELETE FROM wg_plan_parts WHERE kind='steps' AND ordinal=1",
        [],
    )
    .expect("missing chunk");
    assert!(project_store::load(&db, "p").is_err());
}
