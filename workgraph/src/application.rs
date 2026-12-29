use rusqlite::Connection;
use std::path::PathBuf;

use crate::{
    CompletionRequirement, EditAction, EditResult, ProjectGraph, ProjectSelection, SearchRequest,
    SearchResult, SqliteAdapter, WorkGraph,
};

fn edit_project(
    connection: &mut Connection,
    project: &std::path::Path,
    operation: &str,
    action: EditAction,
) -> Result<(EditResult, ProjectGraph), String> {
    WorkGraph::new(SqliteAdapter::borrow(connection))
        .edit_with_project(
            canonical_project(project)?,
            format!("workgraph-{operation}-{}", operation_id()?),
            |_| Ok(action),
        )
        .map_err(|error| error.to_string())
}

pub fn create_plan(
    connection: &mut Connection,
    project: PathBuf,
    title: String,
    root_title: String,
) -> Result<(ProjectSelection, u64), String> {
    let (result, graph) = edit_project(
        connection,
        &project,
        "create-plan",
        EditAction::CreatePlan {
            title,
            root_title,
            files: Vec::new(),
            completion: CompletionRequirement::RevisionOrObservation,
        },
    )?;
    let EditResult::Plan(snapshot) = result else {
        return Err("work graph returned an unexpected plan result".into());
    };
    let number = snapshot.plan.root_node;
    Ok((selection(graph, None, Some(snapshot.plan.number))?, number))
}

pub fn add_node(
    connection: &mut Connection,
    project: PathBuf,
    plan: u64,
    title: String,
    files: Vec<String>,
    after: Option<u64>,
    session_id: Option<String>,
) -> Result<(ProjectSelection, u64), String> {
    let (result, graph) = edit_project(
        connection,
        &project,
        "add-node",
        EditAction::AddNode {
            plan,
            title,
            files,
            completion: CompletionRequirement::RevisionOrObservation,
            after,
        },
    )?;
    let EditResult::Node(node) = result else {
        return Err("work graph returned an unexpected node result".into());
    };
    Ok((
        selection(graph, session_id.as_deref(), Some(plan))?,
        node.number,
    ))
}

pub fn link_session(
    connection: &mut Connection,
    project: PathBuf,
    walk: u64,
    session_id: String,
    session_path: String,
) -> Result<ProjectSelection, String> {
    let (_, graph) = edit_project(
        connection,
        &project,
        &format!("link-walk-{walk}"),
        EditAction::LinkSession {
            walk,
            session_id: session_id.clone(),
            session_path,
        },
    )?;
    selection(graph, Some(&session_id), None)
}

pub fn load_plan(
    connection: &mut Connection,
    project: PathBuf,
    session_id: Option<&str>,
) -> Result<ProjectSelection, String> {
    load_selected_plan(connection, project, session_id, None)
}

pub fn load_selected_plan(
    connection: &mut Connection,
    project: PathBuf,
    session_id: Option<&str>,
    plan: Option<u64>,
) -> Result<ProjectSelection, String> {
    let project_key = canonical_project(&project)?;
    let mut store = WorkGraph::new(SqliteAdapter::borrow(connection));
    let SearchResult::Project(graph) = store
        .search(&SearchRequest::Project {
            project: project_key,
        })
        .map_err(|error| error.to_string())?
    else {
        return Err("work graph returned an unexpected project result".into());
    };
    selection(graph, session_id, plan)
}

fn selection(
    graph: ProjectGraph,
    session_id: Option<&str>,
    plan: Option<u64>,
) -> Result<ProjectSelection, String> {
    let mut selection = ProjectSelection {
        plans: graph.plans.clone(),
        graph,
        ..ProjectSelection::default()
    };
    selection.select_plan(session_id, plan)?;
    Ok(selection)
}

impl ProjectSelection {
    /// Resolve both the session link and the snapshot from the same project read.
    pub fn select_plan(
        &mut self,
        session_id: Option<&str>,
        plan: Option<u64>,
    ) -> Result<(), String> {
        let session_link = session_id.and_then(|id| {
            self.graph
                .sessions
                .iter()
                .find(|link| link.session_id == id)
        });
        let selected = plan
            .or_else(|| session_link.map(|link| link.plan_number))
            .or_else(|| self.graph.plans.iter().map(|plan| plan.number).max());
        self.snapshot = selected
            .map(|number| {
                let walk = session_link
                    .filter(|link| link.plan_number == number)
                    .map(|link| link.walk_number);
                crate::core::snapshot(&self.graph, number, walk)
            })
            .transpose()
            .map_err(|error| error.to_string())?;
        self.session_link = session_link.cloned();
        Ok(())
    }
}

fn operation_id() -> Result<u128, String> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "system clock is unavailable".to_owned())
        .map(|duration| duration.as_nanos())
}

fn canonical_project(project: &std::path::Path) -> Result<String, String> {
    project
        .canonicalize()
        .map_err(|error| format!("resolve work graph project: {error}"))?
        .into_os_string()
        .into_string()
        .map_err(|_| "work graph project path is not valid UTF-8".to_owned())
}
