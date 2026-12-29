use std::collections::HashSet;

use rusqlite::{Connection, params};

use crate::{ProjectGraph, project_store};

// Direct imports and writes outside the adapter leave a
// dirty marker. Normal saves refresh the index from the graph already in memory.
pub(super) fn initialize(db: &Connection) -> rusqlite::Result<()> {
    if db.table_exists(None, "wg_session_refs")? {
        return Ok(());
    }
    db.execute_batch(
        "CREATE TABLE wg_session_refs(project TEXT NOT NULL, session_id TEXT NOT NULL, path TEXT);
         CREATE INDEX wg_refs_by_session ON wg_session_refs(session_id, project);
         CREATE INDEX wg_refs_by_project ON wg_session_refs(project);
         CREATE TABLE wg_dirty_projects(project TEXT PRIMARY KEY);
         INSERT INTO wg_dirty_projects SELECT project FROM wg_plan_store WHERE project IS NOT NULL;
         CREATE TRIGGER wg_track_insert AFTER INSERT ON wg_plan_store BEGIN
           INSERT INTO wg_dirty_projects SELECT NEW.project
             WHERE NEW.project IS NOT NULL AND NOT EXISTS
               (SELECT 1 FROM wg_dirty_projects WHERE project=NEW.project);
         END;
         CREATE TRIGGER wg_track_update AFTER UPDATE OF project, data_json ON wg_plan_store BEGIN
           DELETE FROM wg_session_refs WHERE project=OLD.project AND OLD.project IS NOT NEW.project;
           DELETE FROM wg_dirty_projects WHERE project=OLD.project AND OLD.project IS NOT NEW.project;
           INSERT INTO wg_dirty_projects SELECT NEW.project
             WHERE NEW.project IS NOT NULL AND NOT EXISTS
               (SELECT 1 FROM wg_dirty_projects WHERE project=NEW.project);
         END;
         CREATE TRIGGER wg_track_delete AFTER DELETE ON wg_plan_store BEGIN
           DELETE FROM wg_session_refs WHERE project=OLD.project;
           DELETE FROM wg_dirty_projects WHERE project=OLD.project;
         END;",
    )
}

pub(super) fn refresh(db: &Connection) -> rusqlite::Result<()> {
    initialize(db)?;
    let mut dirty = db.prepare("SELECT project FROM wg_dirty_projects")?;
    let projects = dirty
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for project in projects {
        match project_store::load(db, &project) {
            Ok(Some(stored)) => save(db, &project, &stored.value.graph)?,
            Ok(None) => save(db, &project, &ProjectGraph::default())?,
            Err(rusqlite::Error::FromSqlConversionFailure(..)) => {
                // Keep any last known associations. A matching operation will fail
                // when loading this project. A repaired row triggers a fresh lookup.
                db.execute_batch(
                    "CREATE TABLE IF NOT EXISTS wg_unreadable_projects(project TEXT PRIMARY KEY);
                     CREATE TRIGGER IF NOT EXISTS wg_retry_index AFTER INSERT ON wg_dirty_projects BEGIN
                       DELETE FROM wg_unreadable_projects WHERE project=NEW.project;
                     END;
                     CREATE TRIGGER IF NOT EXISTS wg_forget_unreadable AFTER DELETE ON wg_plan_store BEGIN
                       DELETE FROM wg_unreadable_projects WHERE project=OLD.project;
                     END;",
                )?;
                db.execute(
                    "INSERT OR IGNORE INTO wg_unreadable_projects VALUES(?1)",
                    [&project],
                )?;
                db.execute("DELETE FROM wg_dirty_projects WHERE project=?1", [&project])?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// One-time migrations can defer these projects until a repair changes them.
pub fn unreadable_projects(db: &Connection) -> rusqlite::Result<HashSet<String>> {
    if !db.table_exists(None, "wg_unreadable_projects")? {
        return Ok(HashSet::new());
    }
    db.prepare("SELECT project FROM wg_unreadable_projects")?
        .query_map([], |row| row.get(0))?
        .collect()
}

pub(super) fn save(db: &Connection, project: &str, graph: &ProjectGraph) -> rusqlite::Result<()> {
    let mut refs = HashSet::new();
    for link in &graph.sessions {
        refs.insert((link.session_id.clone(), Some(link.session_path.clone())));
    }
    for task in &graph.tasks {
        if let Some(owner) = &task.owner {
            refs.insert((owner.session_id.clone(), Some(owner.session_path.clone())));
        }
        if let Some(completion) = &task.completion {
            refs.insert((completion.session_id.clone(), None));
        }
    }
    let mut old =
        db.prepare("SELECT rowid,session_id,path FROM wg_session_refs WHERE project=?1")?;
    let mut rows = old.query([project])?;
    let mut removed = Vec::new();
    while let Some(row) = rows.next()? {
        let key = row.get::<_, String>(1)?;
        let path = row.get::<_, Option<String>>(2)?;
        if !refs.remove(&(key, path)) {
            removed.push(row.get::<_, i64>(0)?);
        }
    }
    for rowid in removed {
        db.execute("DELETE FROM wg_session_refs WHERE rowid=?1", [rowid])?;
    }
    let mut insert = db.prepare("INSERT INTO wg_session_refs VALUES(?1,?2,?3)")?;
    for (key, path) in refs {
        insert.execute(params![project, key, path])?;
    }
    db.execute("DELETE FROM wg_dirty_projects WHERE project=?1", [project])?;
    Ok(())
}
