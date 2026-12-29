use std::collections::{BTreeMap, HashMap, HashSet};

use workgraph::{Node, PlanSnapshot, WorkStatus};

use super::contract::PlanRow;

pub(super) fn plan_rows(
    snapshot: &PlanSnapshot,
    graph: &workgraph::ProjectGraph,
    search: &str,
) -> (Vec<PlanRow>, usize) {
    let tasks = graph.task_index();
    let reached = snapshot
        .active_steps()
        .into_iter()
        .map(|step| step.node_number)
        .collect::<HashSet<_>>();
    let current = snapshot.walk.as_ref().and_then(|walk| walk.current_node);
    let mut prerequisites = HashMap::<_, Vec<_>>::new();
    let mut successors = HashMap::<_, Vec<_>>::new();
    for edge in &snapshot.edges {
        prerequisites.entry(edge.to).or_default().push(edge.from);
        successors.entry(edge.from).or_default().push(edge.to);
    }
    let reachable = reachable_nodes(snapshot.plan.root_node, &successors);
    let search = search.trim().to_lowercase();
    let mut completed = 0;
    let rows = ordered_nodes(snapshot, &prerequisites, &successors)
        .into_iter()
        .filter_map(|node| {
            let number = node.number;
            let done = reached.contains(&number) || tasks.work_status(number) == WorkStatus::Done;
            completed += usize::from(done);
            node_matches(node, &search).then(|| PlanRow {
                node: node.clone(),
                root: number == snapshot.plan.root_node,
                prerequisites: {
                    let mut numbers = prerequisites.remove(&number).unwrap_or_default();
                    numbers.sort_unstable();
                    numbers.dedup();
                    numbers
                },
                reached: done,
                current: !done && (current == Some(number) || tasks.is_claimed(number)),
                detached: !reachable.contains(&number),
            })
        })
        .collect();
    (rows, completed)
}

pub(super) fn create_form_valid(has_plan: bool, title: &str, detail: &str) -> bool {
    !title.trim().is_empty() && (has_plan || !detail.trim().is_empty())
}

fn node_matches(node: &Node, search: &str) -> bool {
    if search.is_empty() {
        return true;
    }
    let value = format!(
        "#{} {} {} {}",
        node.number,
        node.title,
        node.acceptance,
        node.files.join(" ")
    );
    value.to_lowercase().contains(search)
}

fn ordered_nodes<'a>(
    snapshot: &'a PlanSnapshot,
    prerequisites: &HashMap<u64, Vec<u64>>,
    successors: &HashMap<u64, Vec<u64>>,
) -> Vec<&'a Node> {
    let mut pending = HashMap::new();
    let mut ready = BTreeMap::new();
    for node in &snapshot.nodes {
        if let Some(parents) = prerequisites.get(&node.number) {
            pending.insert(node.number, (node, parents.len()));
        } else {
            ready.insert(node.number, node);
        }
    }
    let mut ordered = Vec::with_capacity(snapshot.nodes.len());
    while let Some((number, node)) = ready.pop_first() {
        ordered.push(node);
        for &next in successors.get(&number).into_iter().flatten() {
            if let Some((child, remaining)) = pending.get_mut(&next) {
                *remaining -= 1;
                if *remaining == 0 {
                    ready.insert(next, *child);
                }
            }
        }
    }
    // Keep nodes with unresolved prerequisites in their original order.
    ordered.extend(snapshot.nodes.iter().filter(|node| {
        pending
            .get(&node.number)
            .is_some_and(|(_, remaining)| *remaining > 0)
    }));
    ordered
}

fn reachable_nodes(root: u64, successors: &HashMap<u64, Vec<u64>>) -> HashSet<u64> {
    let mut reached = HashSet::new();
    let mut pending = vec![root];
    while let Some(number) = pending.pop() {
        if reached.insert(number)
            && let Some(next) = successors.get(&number)
        {
            pending.extend(next);
        }
    }
    reached
}

#[cfg(test)]
#[path = "core_tests.rs"]
mod tests;
