use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use rmcp::schemars;
use serde::Deserialize;
use serde_json::{Value, json};
use workgraph::{
    EditAction, EditResult, Evidence, EvidenceKind, Node, NodeDraft, Outcome, ProjectGraph,
    SearchRequest, SearchResult, SqliteAdapter, TaskState, WorkGraph, WorkGraphError,
};

use crate::agents::CallerContext;

static OPERATION_SEQUENCE: AtomicU64 = AtomicU64::new(1);

const DEFAULT_SEARCH_LIMIT: usize = 20;
const MAX_SEARCH_LIMIT: usize = 100;

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SearchStatus {
    #[default]
    Active,
    All,
    Ready,
    Claimed,
    Blocked,
    Completed,
}

impl SearchStatus {
    fn matches(&self, status: &str) -> bool {
        match self {
            Self::Active => status != "completed",
            Self::All => true,
            Self::Ready => status == "ready",
            Self::Claimed => status == "claimed",
            Self::Blocked => status == "blocked",
            Self::Completed => status == "completed",
        }
    }
}

#[derive(Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SearchParams {
    #[serde(default)]
    pub(super) query: String,
    #[schemars(
        description = "Get full details for one task, including completed tasks. Cannot combine with query or after."
    )]
    pub(super) task: Option<u64>,
    #[serde(default)]
    #[schemars(
        description = "List filter; defaults to active. Use all or completed for history. Ignored for task lookup."
    )]
    pub(super) status: SearchStatus,
    #[schemars(description = "List page size, default 20, maximum 100.")]
    pub(super) limit: Option<usize>,
    #[schemars(
        description = "Continue a list after the task number returned in nextAfter. Keep the same query and status."
    )]
    pub(super) after: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PatchNode {
    pub(super) title: String,
    pub(super) acceptance: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PatchParams {
    pub(super) nodes: Vec<PatchNode>,
    pub(super) after: Option<u64>,
    pub(super) before: Option<u64>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct TaskParams {
    pub(super) task: u64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CompleteParams {
    pub(super) task: u64,
    pub(super) evidence: String,
}

fn session_identity_store(
    store: &crate::storage::StateStore,
    caller: &CallerContext,
) -> Result<(String, String), String> {
    let session = store.resolve_caller_session(caller)?;
    Ok((
        crate::sessions::AppSessionId::new(session.app_session_id)
            .ok_or_else(|| "authenticated session has no application identity".to_owned())?
            .to_key(),
        session.path.to_string_lossy().into_owned(),
    ))
}

fn project_graph(
    store: &mut crate::storage::StateStore,
    caller: &CallerContext,
) -> Result<ProjectGraph, String> {
    store.with_connection(|connection| {
        let adapter = SqliteAdapter::borrow(connection);
        let mut graph = WorkGraph::new(adapter);
        let SearchResult::Project(project) = graph
            .search(&SearchRequest::Project {
                project: project_key(caller)?,
            })
            .map_err(|error| error.to_string())?
        else {
            return Err("work graph returned an unexpected search result".into());
        };
        Ok(project)
    })
}

struct TaskViews<'a> {
    states: HashMap<u64, &'a TaskState>,
    predecessors: HashMap<u64, Vec<u64>>,
    graph: &'a ProjectGraph,
}

impl<'a> TaskViews<'a> {
    fn new(graph: &'a ProjectGraph) -> Self {
        let states = graph
            .tasks
            .iter()
            .map(|state| (state.task, state))
            .collect();
        let mut predecessors = HashMap::<_, Vec<_>>::new();
        for edge in &graph.edges {
            predecessors.entry(edge.to).or_default().push(edge.from);
        }
        Self {
            states,
            predecessors,
            graph,
        }
    }

    fn predecessors(&self, number: u64) -> &[u64] {
        self.predecessors.get(&number).map_or(&[], Vec::as_slice)
    }

    fn blockers(&self, number: u64) -> impl Iterator<Item = u64> + '_ {
        self.predecessors(number).iter().copied().filter(|task| {
            self.states
                .get(task)
                .is_none_or(|state| state.completion.is_none())
        })
    }

    fn status(&self, number: u64) -> &'static str {
        let state = self.states.get(&number);
        if state.is_some_and(|state| state.completion.is_some()) {
            "completed"
        } else if state.is_some_and(|state| state.owner.is_some()) {
            "claimed"
        } else if self.blockers(number).next().is_none() {
            "ready"
        } else {
            "blocked"
        }
    }

    fn view(&self, node: &Node, identity: Option<&str>, details: bool) -> Value {
        let state = self.states.get(&node.number);
        let completed = state.and_then(|state| state.completion.as_ref());
        let owner = state.and_then(|state| state.owner.as_ref());
        let blockers: Vec<_> = self.blockers(node.number).collect();
        let mut view = json!({
            "task": node.number,
            "plan": node.plan_number,
            "title": node.title,
            "owner": owner.map(|owner| &owner.session_id),
            "ownedByYou": owner.is_some_and(|owner| identity == Some(owner.session_id.as_str())),
            "status": self.status(node.number),
            "blockers": blockers,
        });
        if details {
            let successors: Vec<_> = self
                .graph
                .edges
                .iter()
                .filter(|edge| edge.from == node.number)
                .map(|edge| edge.to)
                .collect();
            let mut completion = json!(completed);
            if let Some(outcome) = completion.get_mut("outcome").and_then(Value::as_object_mut)
                && outcome.get("note")
                    == outcome
                        .get("evidence")
                        .and_then(|value| value.get("reference"))
            {
                outcome.remove("note");
            }
            view["acceptance"] = json!(node.acceptance);
            view["predecessors"] = json!(self.predecessors(node.number));
            view["successors"] = json!(successors);
            view["completion"] = completion;
        }
        view
    }

    fn mutation(&self, nodes: &[Node], identity: Option<&str>, completed: Option<u64>) -> Value {
        let tasks: Vec<_> = nodes
            .iter()
            .map(|node| self.view(node, identity, false))
            .collect();
        let mut response = json!({"tasks": tasks});
        if let Some(task) = completed {
            let successors: HashSet<_> = self
                .graph
                .edges
                .iter()
                .filter(|edge| edge.from == task)
                .map(|edge| edge.to)
                .collect();
            let ready: Vec<_> = self
                .graph
                .nodes
                .iter()
                .filter(|node| {
                    successors.contains(&node.number) && self.status(node.number) == "ready"
                })
                .map(|node| self.view(node, identity, false))
                .collect();
            response["newlyReady"] = Value::Array(ready);
        }
        response
    }
}

pub(super) fn search_store(
    store: &mut crate::storage::StateStore,
    caller: &CallerContext,
    params: SearchParams,
) -> Result<Value, String> {
    let limit = params.limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
    if !(1..=MAX_SEARCH_LIMIT).contains(&limit) {
        return Err(format!(
            "search limit must be between 1 and {MAX_SEARCH_LIMIT}"
        ));
    }
    if params.task.is_some() && (params.after.is_some() || !params.query.trim().is_empty()) {
        return Err("task lookup cannot use query or after".into());
    }
    let identity = session_identity_store(store, caller)
        .ok()
        .map(|value| value.0);
    let graph = project_graph(store, caller)?;
    let views = TaskViews::new(&graph);
    if let Some(task) = params.task {
        let node = graph
            .task_node(task)
            .ok_or_else(|| "task not found".to_owned())?;
        return Ok(
            json!({"tasks": [views.view(node, identity.as_deref(), true)], "nextAfter": null}),
        );
    }
    let query = params.query.trim().to_lowercase();
    let mut nodes = graph
        .nodes
        .iter()
        .filter(|node| {
            params.after.is_none_or(|after| node.number > after)
                && (query.is_empty()
                    || node.title.to_lowercase().contains(&query)
                    || node.acceptance.to_lowercase().contains(&query))
        })
        .collect::<Vec<_>>();
    nodes.sort_unstable_by_key(|node| node.number);
    let mut tasks = nodes
        .into_iter()
        .filter(|node| params.status.matches(views.status(node.number)))
        .map(|node| views.view(node, identity.as_deref(), false))
        .take(limit + 1)
        .collect::<Vec<_>>();
    let next_after = if tasks.len() > limit {
        Some(tasks[limit - 1]["task"].clone())
    } else {
        None
    };
    tasks.truncate(limit);
    Ok(json!({"tasks": tasks, "nextAfter": next_after}))
}

pub(super) fn patch_store(
    store: &mut crate::storage::StateStore,
    caller: &CallerContext,
    params: PatchParams,
) -> Result<Value, String> {
    let count = params.nodes.len();
    let (_, graph) = edit_project(store, caller, |_| {
        Ok(EditAction::CreateTasks {
            nodes: params
                .nodes
                .into_iter()
                .map(|node| NodeDraft {
                    title: node.title,
                    acceptance: node.acceptance,
                })
                .collect(),
            after: params.after,
            before: params.before,
        })
    })?;
    // create_tasks appends the chain in request order, including insertions.
    let created = &graph.nodes[graph.nodes.len() - count..];
    Ok(TaskViews::new(&graph).mutation(created, None, None))
}

pub(super) fn claim_store(
    store: &mut crate::storage::StateStore,
    caller: &CallerContext,
    params: TaskParams,
) -> Result<Value, String> {
    let (session_id, session_path) = session_identity_store(store, caller)?;
    task_edit(store, caller, &session_id, |_| {
        Ok(EditAction::ClaimTask {
            task: params.task,
            session_id: session_id.clone(),
            session_path,
        })
    })
}

pub(super) fn release_store(
    store: &mut crate::storage::StateStore,
    caller: &CallerContext,
    params: TaskParams,
) -> Result<Value, String> {
    let (session_id, _) = session_identity_store(store, caller)?;
    task_edit(store, caller, &session_id, |_| {
        Ok(EditAction::ReleaseTask {
            task: params.task,
            session_id: session_id.clone(),
        })
    })
}

pub(super) fn complete_store(
    store: &mut crate::storage::StateStore,
    caller: &CallerContext,
    params: CompleteParams,
) -> Result<Value, String> {
    let (session_id, _) = session_identity_store(store, caller)?;
    task_edit(store, caller, &session_id, |graph| {
        let node = graph
            .task_node(params.task)
            .ok_or(WorkGraphError::NodeNotFound)?;
        let kind = match node.completion {
            workgraph::CompletionRequirement::File => EvidenceKind::File,
            workgraph::CompletionRequirement::RevisionOrObservation
            | workgraph::CompletionRequirement::Observation => EvidenceKind::Observation,
        };
        Ok(EditAction::CompleteTask {
            task: params.task,
            session_id: session_id.clone(),
            outcome: Outcome {
                note: params.evidence.clone(),
                evidence: Evidence {
                    kind,
                    reference: params.evidence,
                },
            },
        })
    })
}

fn task_edit(
    store: &mut crate::storage::StateStore,
    caller: &CallerContext,
    identity: &str,
    action: impl FnOnce(&ProjectGraph) -> Result<EditAction, WorkGraphError>,
) -> Result<Value, String> {
    let (result, graph) = edit_project(store, caller, action)?;
    let EditResult::Task(state) = result else {
        return Err("work graph returned an unexpected edit result".into());
    };
    let task = state.task;
    let node = graph
        .task_node(task)
        .ok_or_else(|| "task not found".to_owned())?;
    Ok(TaskViews::new(&graph).mutation(
        std::slice::from_ref(node),
        Some(identity),
        state.completion.is_some().then_some(task),
    ))
}

fn edit_project(
    store: &mut crate::storage::StateStore,
    caller: &CallerContext,
    action: impl FnOnce(&ProjectGraph) -> Result<EditAction, WorkGraphError>,
) -> Result<(EditResult, ProjectGraph), String> {
    store.with_connection(|connection| {
        let adapter = SqliteAdapter::borrow(connection);
        WorkGraph::new(adapter)
            .edit_with_project(project_key(caller)?, operation_id()?, action)
            .map_err(|error| error.to_string())
    })
}

#[cfg(test)]
fn edit(
    store: &mut crate::storage::StateStore,
    caller: &CallerContext,
    action: EditAction,
) -> Result<EditResult, String> {
    edit_project(store, caller, |_| Ok(action)).map(|(result, _)| result)
}

fn project_key(caller: &CallerContext) -> Result<String, String> {
    caller
        .project
        .canonicalize()
        .map_err(|error| format!("resolve work graph project: {error}"))?
        .into_os_string()
        .into_string()
        .map_err(|_| "work graph project path is not valid UTF-8".to_owned())
}

fn operation_id() -> Result<String, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "system clock is unavailable".to_owned())?
        .as_nanos();
    let sequence = OPERATION_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    Ok(format!("mcp-workgraph-{nanos}-{sequence}"))
}

#[cfg(test)]
mod tests;
