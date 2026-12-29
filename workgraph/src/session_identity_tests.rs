use super::*;
use crate::{SessionLink, StoredProject, TaskCompletion, TaskOwner, TaskState};

fn database() -> Connection {
    let connection = Connection::open_in_memory().expect("open database");
    crate::SqliteAdapter::initialize_connection(&connection).expect("initialize graph");
    connection
}

fn store(connection: &Connection, graph: ProjectGraph) {
    let stored = StoredProject {
        graph,
        ..StoredProject::new()
    };
    connection
        .execute(
            "INSERT INTO wg_plan_store VALUES('/project', ?1, 1)",
            [serde_json::to_string(&stored).expect("encode graph")],
        )
        .expect("store graph");
}

fn load(connection: &Connection) -> StoredProject {
    project_store::load(connection, "/project")
        .expect("read graph")
        .expect("stored graph")
        .value
}

fn owner_task(task: u64, id: &str, path: &str) -> TaskState {
    TaskState {
        plan_number: 1,
        task,
        owner: Some(TaskOwner {
            session_id: id.into(),
            session_path: path.into(),
            claimed_at: 1,
        }),
        completion: None,
    }
}

#[test]
fn remaps_owners_without_links_and_keeps_ambiguous_references() {
    let connection = database();
    store(
        &connection,
        ProjectGraph {
            tasks: vec![
                owner_task(1, "native", "/known"),
                owner_task(2, "native", "/unknown"),
            ],
            ..Default::default()
        },
    );
    remap_session_keys(&connection, |project, id, path| {
        assert_eq!(project, "/project");
        (id == "native" && path == Some("/known")).then(|| "app-session:7".into())
    })
    .expect("remap");
    let stored = load(&connection);
    assert_eq!(
        stored.graph.tasks[0]
            .owner
            .as_ref()
            .expect("owner")
            .session_id,
        "app-session:7"
    );
    assert_eq!(
        stored.graph.tasks[1]
            .owner
            .as_ref()
            .expect("owner")
            .session_id,
        "native"
    );
}

#[test]
fn merge_coalesces_links_and_preserves_all_owners_and_completions() {
    let connection = database();
    let mut completed = owner_task(3, "old", "/old");
    completed.owner = None;
    completed.completion = Some(TaskCompletion {
        session_id: "old".into(),
        outcome: crate::Outcome {
            note: "done".into(),
            evidence: crate::Evidence {
                kind: crate::EvidenceKind::Observation,
                reference: "checked".into(),
            },
        },
        completed_at: 3,
    });
    store(
        &connection,
        ProjectGraph {
            sessions: vec![
                SessionLink {
                    session_id: "old".into(),
                    session_path: "/old".into(),
                    plan_number: 1,
                    walk_number: 1,
                    linked_at: 1,
                },
                SessionLink {
                    session_id: "keep".into(),
                    session_path: "/keep".into(),
                    plan_number: 1,
                    walk_number: 2,
                    linked_at: 2,
                },
            ],
            tasks: vec![
                owner_task(1, "old", "/old"),
                owner_task(2, "keep", "/keep"),
                completed,
            ],
            ..Default::default()
        },
    );
    remap_session_keys(&connection, |_, id, _| (id == "old").then(|| "keep".into()))
        .expect("merge");
    let stored = load(&connection);
    assert_eq!(stored.graph.sessions.len(), 1);
    assert_eq!(stored.graph.sessions[0].walk_number, 2);
    assert!(
        stored.graph.tasks[..2]
            .iter()
            .all(|task| task.owner.as_ref().expect("owner").session_id == "keep")
    );
    assert_eq!(
        stored.graph.tasks[2]
            .completion
            .as_ref()
            .expect("completion")
            .session_id,
        "keep"
    );
}

#[test]
fn remapping_uses_the_outer_transaction_and_tolerates_uninitialized_graphs() {
    let mut connection = Connection::open_in_memory().expect("open database");
    remap_session_keys(&connection, |_, _, _| panic!("no graph yet")).expect("no graph");
    crate::SqliteAdapter::initialize_connection(&connection).expect("initialize graph");
    store(
        &connection,
        ProjectGraph {
            tasks: vec![owner_task(1, "old", "/old")],
            ..Default::default()
        },
    );
    {
        let tx = connection.transaction().expect("begin outer transaction");
        remap_session_keys(&tx, |_, _, _| Some("new".into())).expect("remap in transaction");
        assert_eq!(
            load(&tx).graph.tasks[0]
                .owner
                .as_ref()
                .expect("owner")
                .session_id,
            "new"
        );
    }
    assert_eq!(
        load(&connection).graph.tasks[0]
            .owner
            .as_ref()
            .expect("owner")
            .session_id,
        "old"
    );
}

#[test]
fn merged_claims_remain_completable_without_leaving_discarded_walks_active() {
    use crate::{
        EditAction, EditRequest, Evidence, EvidenceKind, NodeDraft, Outcome, SqliteAdapter,
        WorkGraph,
    };

    for complete in [false, true] {
        let mut connection = database();
        let edit = |connection: &mut Connection, id: &str, action| {
            WorkGraph::new(SqliteAdapter::borrow(connection))
                .edit(&EditRequest {
                    project: "/project".into(),
                    idempotency_key: id.into(),
                    action,
                })
                .expect("edit graph")
        };
        for task in 1..=2 {
            edit(
                &mut connection,
                &format!("create-{task}"),
                EditAction::CreateTasks {
                    nodes: vec![NodeDraft {
                        title: format!("Task {task}"),
                        acceptance: "checked".into(),
                    }],
                    after: None,
                    before: None,
                },
            );
            edit(
                &mut connection,
                &format!("claim-{task}"),
                EditAction::ClaimTask {
                    task,
                    session_id: format!("session-{task}"),
                    session_path: format!("/session-{task}"),
                },
            );
        }
        let tx = connection.transaction().expect("begin merge");
        remap_session_keys(&tx, |_, key, _| {
            (key == "session-1").then(|| "session-2".into())
        })
        .expect("merge identities");
        tx.commit().expect("commit merge");
        let graph = load(&connection).graph;
        assert_eq!(graph.sessions.len(), 1);
        let selected = graph.sessions[0].walk_number;
        let discarded = graph
            .walks
            .iter()
            .find(|walk| walk.number != selected)
            .expect("discarded walk");
        assert_eq!(discarded.current_node, None);
        assert!(
            graph.tasks.iter().all(
                |task| task.owner.as_ref().expect("claim preserved").session_id == "session-2"
            )
        );
        for task in 1..=2 {
            let action = if complete {
                EditAction::CompleteTask {
                    task,
                    session_id: "session-2".into(),
                    outcome: Outcome {
                        note: "checked".into(),
                        evidence: Evidence {
                            kind: EvidenceKind::Observation,
                            reference: "checked".into(),
                        },
                    },
                }
            } else {
                EditAction::ReleaseTask {
                    task,
                    session_id: "session-2".into(),
                }
            };
            edit(&mut connection, &format!("finish-{task}"), action);
        }
        let graph = load(&connection).graph;
        assert!(graph.tasks.iter().all(|task| task.owner.is_none()));
        assert!(graph.walks.iter().all(|walk| walk.current_node.is_none()));
        assert!(
            graph
                .tasks
                .iter()
                .all(|task| task.completion.is_some() == complete)
        );
    }
}

fn walk(number: u64, task: u64) -> crate::Walk {
    crate::Walk {
        plan_number: 1,
        number,
        current_node: Some(task),
        head_step: None,
        version: 1,
        created_at: 1,
        updated_at: 1,
    }
}

fn link(id: &str, walk_number: u64) -> SessionLink {
    SessionLink {
        session_id: id.into(),
        session_path: format!("/{id}"),
        plan_number: 1,
        walk_number,
        linked_at: 1,
    }
}

#[test]
fn deletion_releases_unlinked_claims_and_clears_only_affected_cursors() {
    let connection = database();
    store(
        &connection,
        ProjectGraph {
            tasks: vec![
                owner_task(1, "deleted", "/deleted"),
                owner_task(2, "other", "/other"),
            ],
            sessions: vec![
                link("deleted", 1),
                link("other", 2),
                link("deleted", 4),
                link("shared", 4),
            ],
            walks: vec![walk(1, 3), walk(2, 2), walk(3, 1), walk(4, 4)],
            ..Default::default()
        },
    );
    let before = load(&connection);
    delete_session_keys(&connection, &["deleted".into()], 20).expect("delete identity");
    let after = load(&connection);
    assert!(after.graph.tasks[0].owner.is_none());
    assert_eq!(after.graph.tasks[1], before.graph.tasks[1]);
    assert_eq!(after.graph.walks[1], before.graph.walks[1]);
    assert_eq!(after.graph.walks[3], before.graph.walks[3]);
    for index in [0, 2] {
        assert_eq!(after.graph.walks[index].current_node, None);
        assert_eq!(after.graph.walks[index].version, 2);
        assert_eq!(after.graph.walks[index].updated_at, 20);
    }
    assert_eq!(
        after.graph.sessions,
        vec![link("other", 2), link("shared", 4)]
    );
    delete_session_keys(&connection, &["deleted".into()], 30).expect("repeat delete");
    assert_eq!(load(&connection), after);
}

#[test]
fn deletion_uses_outer_transaction_and_tolerates_missing_graph_table() {
    let mut connection = Connection::open_in_memory().expect("open database");
    delete_session_keys(&connection, &["deleted".into()], 2).expect("no graph");
    crate::SqliteAdapter::initialize_connection(&connection).expect("initialize graph");
    store(
        &connection,
        ProjectGraph {
            tasks: vec![owner_task(1, "deleted", "/deleted")],
            ..Default::default()
        },
    );
    let before = load(&connection);
    {
        let tx = connection.transaction().expect("begin delete");
        delete_session_keys(&tx, &["deleted".into()], 2).expect("delete");
        assert!(load(&tx).graph.tasks[0].owner.is_none());
    }
    assert_eq!(load(&connection), before);
}

#[test]
fn deletion_preserves_legacy_completion_attribution_and_walk_history() {
    use crate::{EditAction, EditRequest, NodeDraft, SqliteAdapter, WorkGraph};
    let mut connection = database();
    for (id, action) in [
        (
            "create",
            EditAction::CreateTasks {
                nodes: vec![NodeDraft {
                    title: "task".into(),
                    acceptance: "checked".into(),
                }],
                after: None,
                before: None,
            },
        ),
        (
            "claim",
            EditAction::ClaimTask {
                task: 1,
                session_id: "deleted".into(),
                session_path: "/deleted".into(),
            },
        ),
        (
            "complete",
            EditAction::CompleteTask {
                task: 1,
                session_id: "deleted".into(),
                outcome: crate::Outcome {
                    note: "done".into(),
                    evidence: crate::Evidence {
                        kind: crate::EvidenceKind::Observation,
                        reference: "checked".into(),
                    },
                },
            },
        ),
    ] {
        WorkGraph::new(SqliteAdapter::borrow(&mut connection))
            .edit(&EditRequest {
                project: "/project".into(),
                idempotency_key: id.into(),
                action,
            })
            .expect("edit graph");
    }
    let before = load(&connection);
    let mut legacy = before.clone();
    legacy.graph.tasks.clear();
    connection
        .execute(
            "UPDATE wg_plan_store SET data_json=?1",
            [serde_json::to_string(&legacy).expect("encode")],
        )
        .expect("legacy graph");
    delete_session_keys(&connection, &["deleted".into()], 30).expect("delete");
    let after = load(&connection);
    assert_eq!(after.graph.task_state(1), before.graph.task_state(1));
    assert_eq!(after.graph.steps, before.graph.steps);
    assert_eq!(after.graph.walks, before.graph.walks);
    assert!(after.graph.sessions.is_empty());
}

fn store_owner(connection: &Connection, id: &str, path: &str) {
    store(
        connection,
        ProjectGraph {
            tasks: vec![owner_task(1, id, path)],
            ..Default::default()
        },
    );
}

#[test]
fn legacy_backfill_and_direct_writes_isolate_malformed_projects() {
    let connection = Connection::open_in_memory().expect("open database");
    connection.execute_batch(
        "CREATE TABLE wg_plan_store(project TEXT PRIMARY KEY, data_json TEXT NOT NULL, updated_ms INTEGER NOT NULL);
         INSERT INTO wg_plan_store VALUES('/unrelated-project','bad json',0);"
    ).expect("legacy schema");
    store_owner(&connection, "old", "/old");
    remap_session_keys(&connection, |_, id, _| (id == "old").then(|| "new".into())).expect("remap");
    let read = || load(&connection).graph.tasks.remove(0).owner;
    assert_eq!(read().expect("remapped").session_id, "new");
    delete_session_keys(&connection, &["new".into()], 2).expect("delete");
    assert_eq!(read(), None);
    connection
        .execute(
            "UPDATE wg_plan_store SET data_json='bad json' WHERE project='/project'",
            [],
        )
        .expect("damage row");
    delete_session_keys(&connection, &["new".into()], 3).expect("old reference removed");
    let unmodified: i64 = connection
        .query_row(
            "SELECT count(*) FROM wg_plan_store WHERE data_json='bad json'",
            [],
            |row| row.get(0),
        )
        .expect("untouched");
    assert_eq!(unmodified, 2);
}

#[test]
fn completing_an_import_reindexes_the_repaired_project() {
    let db = database();
    let mut data = StoredProject::new();
    data.graph.tasks.push(owner_task(1, "old", "/old"));
    let header = serde_json::json!({"wgV4":[1,0,0,0], "state":data});
    db.execute(
        "INSERT INTO wg_plan_store VALUES('/project',?1,1)",
        [header.to_string()],
    )
    .unwrap();
    delete_session_keys(&db, &["unrelated".into()], 1).unwrap();
    db.execute(
        "INSERT INTO wg_plan_parts VALUES('/project','definition',0,'[[],[],[]]')",
        [],
    )
    .unwrap();
    delete_session_keys(&db, &["old".into()], 2).unwrap();
    assert!(load(&db).graph.tasks[0].owner.is_none());
}

#[test]
fn known_corrupt_project_blocks_only_its_own_session_and_repair_refreshes_lookup() {
    let connection = database();
    store_owner(&connection, "mine", "/old");
    delete_session_keys(&connection, &["other".into()], 1).expect("index");
    let mut repaired = load(&connection);
    connection
        .execute("UPDATE wg_plan_store SET data_json='bad json'", [])
        .expect("damage");
    remap_session_keys(&connection, |_, id, _| {
        (id == "other").then(|| "renamed".into())
    })
    .expect("unrelated remap");
    delete_session_keys(&connection, &["other".into()], 2).expect("unrelated deletion");
    assert!(delete_session_keys(&connection, &["mine".into()], 3).is_err());
    assert!(
        remap_session_keys(&connection, |_, id, _| (id == "mine")
            .then(|| "renamed".into()))
        .is_err()
    );
    repaired.graph.tasks[0] = owner_task(1, "replacement", "/new");
    connection
        .execute(
            "UPDATE wg_plan_store SET data_json=?1",
            [serde_json::to_string(&repaired).expect("encode")],
        )
        .expect("repair");
    delete_session_keys(&connection, &["replacement".into()], 4).expect("repair visible");
    assert!(load(&connection).graph.tasks[0].owner.is_none());
}

#[test]
fn direct_updates_rename_and_delete_refresh_only_the_named_graph() {
    let connection = database();
    store_owner(&connection, "old", "/old");
    crate::SqliteAdapter::initialize_connection(&connection).expect("backfill");
    connection
        .execute_batch(
            "UPDATE wg_plan_store SET project='/renamed';
         UPDATE wg_plan_store SET data_json=replace(data_json,'old','new');
         INSERT INTO wg_plan_store VALUES('/unrelated-project','bad json',0);
         CREATE TRIGGER reject_other BEFORE UPDATE ON wg_plan_store
         WHEN OLD.project <> '/renamed' BEGIN SELECT RAISE(ABORT,'unrelated write'); END;",
        )
        .expect("direct updates");
    delete_session_keys(&connection, &["new".into()], 2).expect("cleanup");
    let renamed = project_store::load(&connection, "/renamed")
        .unwrap()
        .unwrap();
    assert!(renamed.value.graph.tasks[0].owner.is_none());
    remap_session_keys(&connection, |_, _, _| panic!("stale reference")).expect("no stale keys");
    connection
        .execute("DELETE FROM wg_plan_store", [])
        .expect("delete");
    store_owner(&connection, "old", "/old");
    crate::SqliteAdapter::initialize_connection(&connection).expect("backfill");
    connection
        .execute("DELETE FROM wg_plan_store", [])
        .expect("remove indexed row");
    delete_session_keys(&connection, &["old".into()], 4).expect("removed project");
    remap_session_keys(&connection, |_, _, _| panic!("deleted reference"))
        .expect("no deleted keys");
}

#[test]
fn ignored_graph_update_does_not_commit_a_false_index_change() {
    let connection = database();
    store_owner(&connection, "active", "/session");
    connection.execute_batch(
        "CREATE TRIGGER skip_write BEFORE UPDATE ON wg_plan_store BEGIN SELECT RAISE(IGNORE); END;"
    ).expect("ignore writes");
    assert!(delete_session_keys(&connection, &["active".into()], 2).is_err());
    assert!(load(&connection).graph.tasks[0].owner.is_some());
    connection
        .execute_batch("DROP TRIGGER skip_write")
        .expect("allow writes");
    delete_session_keys(&connection, &["active".into()], 3).expect("retry");
    assert!(load(&connection).graph.tasks[0].owner.is_none());
}
