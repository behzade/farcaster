use crate::{add_node, create_plan, link_session, load_plan};

fn open_connection(path: &std::path::Path) -> rusqlite::Connection {
    drop(crate::SqliteAdapter::open(path).expect("initialize work graph"));
    rusqlite::Connection::open(path).expect("open work graph")
}

#[test]
fn browsing_other_plans_preserves_the_session_plan() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let database = directory.path().join("state.sqlite3");
    let mut connection = open_connection(&database);
    let project = directory.path().to_path_buf();
    let (first, _) = create_plan(
        &mut connection,
        project.clone(),
        "First".into(),
        "First task".into(),
    )
    .expect("create first plan");
    let first = first.snapshot.expect("first plan snapshot");
    let (second, _) = create_plan(
        &mut connection,
        project.clone(),
        "Second".into(),
        "Second task".into(),
    )
    .expect("create second plan");
    let second = second.snapshot.expect("second plan snapshot");
    link_session(
        &mut connection,
        project.clone(),
        first.walk.as_ref().expect("first plan walk").number,
        "session".into(),
        "/session".into(),
    )
    .expect("link session to first plan");
    let browse = crate::load_selected_plan(
        &mut connection,
        project.clone(),
        Some("session"),
        Some(second.plan.number),
    )
    .expect("browse second plan");
    let mut cached = browse.clone();
    cached
        .select_plan(Some("session"), None)
        .expect("return to linked plan");
    assert_eq!(
        cached.snapshot.expect("linked plan").plan.number,
        first.plan.number
    );
    let browsed = browse.snapshot.expect("browsed plan snapshot");
    assert_eq!(browse.plans.len(), 2);
    assert_eq!(browsed.plan.number, second.plan.number);
    assert_eq!(browsed.walk, second.walk);
    assert_eq!(
        browse.session_link.expect("session link").plan_number,
        first.plan.number
    );
    let (edited, node) = add_node(
        &mut connection,
        project.clone(),
        second.plan.number,
        "Another task".into(),
        vec![],
        None,
        Some("session".into()),
    )
    .expect("add node to second plan");
    let edited = edited.snapshot.expect("edited plan snapshot");
    assert_eq!(edited.plan.number, second.plan.number);
    assert!(edited.nodes.iter().any(|item| item.number == node));
    drop(connection);
    let reopened = load_plan(&mut open_connection(&database), project, Some("session"))
        .expect("load linked plan after reopening");
    assert_eq!(
        reopened
            .snapshot
            .expect("reopened plan snapshot")
            .plan
            .number,
        first.plan.number
    );
}

#[test]
fn application_round_trips_nodes_walk_and_session() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let database = directory.path().join("gui-state.sqlite3");
    let mut connection = open_connection(&database);
    let project = directory.path().join("project");
    std::fs::create_dir(&project).expect("project directory");
    let (created, root) = create_plan(
        &mut connection,
        project.clone(),
        "Git and jj integration".into(),
        "Current product".into(),
    )
    .expect("create plan");
    let snapshot = created.snapshot.expect("snapshot");
    assert_eq!(snapshot.nodes.len(), 1);
    assert_eq!(snapshot.plan.root_node, root);
    let walk = snapshot.walk.expect("default walk");

    let (with_node, node) = add_node(
        &mut connection,
        project.clone(),
        snapshot.plan.number,
        "Both backends expose repository state".into(),
        vec!["apps/farcaster/src/vcs".into()],
        Some(root),
        None,
    )
    .expect("add node");
    assert_eq!(
        with_node.snapshot.as_ref().map(|plan| plan.nodes.len()),
        Some(2)
    );
    assert!(
        with_node
            .snapshot
            .as_ref()
            .expect("snapshot")
            .edges
            .iter()
            .any(|edge| edge.from == root && edge.to == node)
    );

    let linked = link_session(
        &mut connection,
        project.clone(),
        walk.number,
        "session-1".into(),
        "/sessions/one.jsonl".into(),
    )
    .expect("link session");
    assert_eq!(
        linked.session_link.as_ref().map(|link| link.walk_number),
        Some(walk.number)
    );

    drop(connection);
    let loaded = load_plan(&mut open_connection(&database), project, Some("session-1"))
        .expect("load linked plan");
    assert_eq!(
        loaded.snapshot.as_ref().map(|plan| plan.plan.number),
        Some(snapshot.plan.number)
    );
    assert_eq!(
        loaded.snapshot.as_ref().map(|plan| plan.nodes.len()),
        Some(2)
    );
}
