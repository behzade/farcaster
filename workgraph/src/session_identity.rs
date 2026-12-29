use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::{Connection, params};

use crate::adapter::error;
use crate::{PersistenceError, ProjectGraph, project_store, session_index};

pub fn remap_session_keys(
    connection: &Connection,
    resolve: impl Fn(&str, &str, Option<&str>) -> Option<String>,
) -> Result<(), PersistenceError> {
    remap(connection, None, resolve)
}

/// A session merge has one known source key, unlike the one-time legacy migration.
pub fn merge_session_key(
    connection: &Connection,
    source: &str,
    destination: &str,
) -> Result<(), PersistenceError> {
    remap(connection, Some(source), |_, _, _| {
        Some(destination.to_owned())
    })
}

fn remap(
    connection: &Connection,
    source: Option<&str>,
    resolve: impl Fn(&str, &str, Option<&str>) -> Option<String>,
) -> Result<(), PersistenceError> {
    with_index(connection, || {
        // The resolver can match by path as well as key. Consult only distinct
        // references, including owners without links and historical completions.
        let sql = if source.is_some() {
            "SELECT project,session_id,path FROM wg_session_refs WHERE session_id=?1"
        } else {
            "SELECT project,session_id,path FROM wg_session_refs"
        };
        let mut query = connection.prepare(sql)?;
        let mut rows = query.query(rusqlite::params_from_iter(source))?;
        let mut projects = BTreeMap::<_, Vec<_>>::new();
        while let Some(row) = rows.next()? {
            let project: String = row.get(0)?;
            let id: String = row.get(1)?;
            let path: Option<String> = row.get(2)?;
            if let Some(new) = resolve(&project, &id, path.as_deref())
                && new != id
            {
                projects.entry(project).or_default().push((id, path, new));
            }
        }
        for (project, changes) in projects {
            let replacements: HashMap<_, _> = changes
                .iter()
                .map(|(id, path, new)| ((id.as_str(), path.as_deref()), new))
                .collect();
            let replace = |id: &mut String, path: Option<&str>| {
                if let Some(key) = replacements.get(&(id.as_str(), path)) {
                    id.clone_from(key);
                }
            };
            update_graph(connection, &project, |graph| {
                for link in &mut graph.sessions {
                    replace(&mut link.session_id, Some(&link.session_path));
                }
                for task in &mut graph.tasks {
                    if let Some(owner) = &mut task.owner {
                        replace(&mut owner.session_id, Some(&owner.session_path));
                    }
                    if let Some(completion) = &mut task.completion {
                        replace(&mut completion.session_id, None);
                    }
                }
                coalesce_links(graph);
            })?;
        }
        Ok(())
    })
}

pub fn delete_session_keys(
    connection: &Connection,
    keys: &[String],
    now: i64,
) -> Result<(), PersistenceError> {
    if keys.is_empty() {
        return Ok(());
    }
    with_index(connection, || {
        // Completions (no path) survive deletion. Only owners and links change.
        let encoded = serde_json::to_string(keys).map_err(error)?;
        let projects = connection
            .prepare(
                "SELECT DISTINCT project FROM wg_session_refs
                      WHERE session_id IN (SELECT value FROM json_each(?1))
                        AND path IS NOT NULL ORDER BY project",
            )
            .and_then(|mut q| {
                q.query_map([encoded], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })?;
        let keys = keys.iter().map(String::as_str).collect();
        for project in projects {
            update_graph(connection, &project, |graph| detach(graph, &keys, now))?;
        }
        Ok(())
    })
}

fn detach(graph: &mut ProjectGraph, keys: &HashSet<&str>, now: i64) {
    // Capture legacy walk attribution before removing its session links.
    crate::core::materialize_task_states(graph, Some(keys));
    let mut detached = HashSet::new();
    graph.sessions.retain(|link| {
        if keys.contains(link.session_id.as_str()) {
            detached.insert(link.walk_number);
            false
        } else {
            true
        }
    });
    for link in &graph.sessions {
        detached.remove(&link.walk_number);
    }
    let mut released = HashSet::new();
    for task in &mut graph.tasks {
        if task
            .owner
            .as_ref()
            .is_some_and(|owner| keys.contains(owner.session_id.as_str()))
        {
            task.owner = None;
            released.insert(task.task);
        }
    }
    for walk in &mut graph.walks {
        if walk
            .current_node
            .is_some_and(|task| detached.contains(&walk.number) || released.contains(&task))
        {
            walk.current_node = None;
            walk.version = walk.version.saturating_add(1);
            walk.updated_at = now;
        }
    }
}

fn with_index(
    connection: &Connection,
    operation: impl FnOnce() -> Result<(), PersistenceError>,
) -> Result<(), PersistenceError> {
    if !connection.table_exists(None, "wg_plan_store")? {
        return Ok(());
    }
    let tx = connection
        .is_autocommit()
        .then(|| connection.unchecked_transaction())
        .transpose()?;
    session_index::refresh(connection)?;
    operation()?;
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(())
}

fn update_graph(
    connection: &Connection,
    project: &str,
    update: impl FnOnce(&mut ProjectGraph),
) -> Result<(), PersistenceError> {
    let row = project_store::load(connection, project)?
        .ok_or_else(|| PersistenceError::new("missing work graph project"))?;
    let mut stored = row.value;
    update(&mut stored.graph);
    if row.split {
        return project_store::save(
            connection,
            project,
            &stored,
            row.updated,
            project_store::Write::State,
        );
    }
    // Storage can repair identities before the WorkGraph adapter has migrated.
    let changed = connection.execute(
        "UPDATE wg_plan_store SET data_json=?2 WHERE project=?1",
        params![project, serde_json::to_string(&stored).map_err(error)?],
    )?;
    if changed != 1 {
        return Err(PersistenceError::new(
            "work graph cleanup did not update its project",
        ));
    }
    session_index::save(connection, project, &stored.graph).map_err(error)
}

fn coalesce_links(graph: &mut ProjectGraph) {
    let owners: HashMap<_, _> = graph
        .tasks
        .iter()
        .filter_map(|task| Some((task.task, task.owner.as_ref()?.session_id.as_str())))
        .collect();
    let active: HashMap<_, _> = graph
        .walks
        .iter()
        .filter_map(|walk| Some((walk.number, *owners.get(&walk.current_node?)?)))
        .collect();
    let mut links = std::mem::take(&mut graph.sessions);
    links.sort_by_key(|link| {
        let claimed = active
            .get(&link.walk_number)
            .is_some_and(|id| *id == link.session_id);
        std::cmp::Reverse((claimed, link.linked_at, link.walk_number))
    });
    let mut discarded = HashSet::new();
    let mut seen = HashSet::new();
    for link in links {
        if seen.insert(link.session_id.clone()) {
            graph.sessions.push(link);
        } else {
            discarded.insert(link.walk_number);
        }
    }
    for kept in &graph.sessions {
        discarded.remove(&kept.walk_number);
    }
    for walk in &mut graph.walks {
        if discarded.contains(&walk.number) && walk.current_node.take().is_some() {
            walk.version = walk.version.saturating_add(1);
        }
    }
}

#[cfg(test)]
#[path = "session_identity_tests.rs"]
mod tests;
