// Version 4 keeps the project key, counters and small mutable lists in the
// original row. Each larger list lives entirely in ordered parts. Put the
// header under a separate key so an older connection cannot mistake it for
// an empty project and overwrite the definition on its next edit.
use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::adapter::error;
use crate::{Edge, Node, PersistenceError, Plan, ProjectGraph, StoredProject, session_index};

// This length determines the on-disk ordinals in schema v4.
const CHUNK: usize = 16;

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Record {
    Split {
        #[serde(rename = "wgV4")]
        counts: [usize; 4],
        state: StoredProject,
    },
    Legacy(StoredProject),
}

fn corrupt(reason: impl std::fmt::Display) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        std::io::Error::new(std::io::ErrorKind::InvalidData, reason.to_string()).into(),
    )
}

pub(super) struct Project {
    pub value: StoredProject,
    pub updated: i64,
    pub split: bool,
}

pub(super) fn load(db: &Connection, project: &str) -> rusqlite::Result<Option<Project>> {
    let Some((header, updated)) = db
        .query_row(
            "SELECT data_json,updated_ms FROM wg_plan_store WHERE project=?1",
            [project],
            |row| {
                Ok((
                    serde_json::from_slice::<Record>(row.get_ref(0)?.as_bytes()?)
                        .map_err(corrupt)?,
                    row.get(1)?,
                ))
            },
        )
        .optional()?
    else {
        return Ok(None);
    };
    let (mut value, counts) = match header {
        Record::Legacy(value) => (value, None),
        Record::Split { state, counts } => (state, Some(counts)),
    };
    if let Some([tasks, steps, walks, sessions]) = counts {
        let graph = &mut value.graph;
        if !graph.plans.is_empty() || !graph.nodes.is_empty() || !graph.edges.is_empty() {
            return Err(corrupt("duplicate work graph definition"));
        }
        (graph.plans, graph.nodes, graph.edges) = db.query_row(
            "SELECT data_json FROM wg_plan_parts WHERE project=?1 AND kind='definition' AND ordinal=0",
            [project], |row| {
                serde_json::from_slice::<(Vec<Plan>, Vec<Node>, Vec<Edge>)>(row.get_ref(0)?.as_bytes()?).map_err(corrupt)
            }
        ).optional()?.ok_or_else(|| corrupt("missing work graph definition"))?;
        read_list(db, project, "tasks", tasks, &mut graph.tasks)?;
        read_list(db, project, "steps", steps, &mut graph.steps)?;
        read_list(db, project, "walks", walks, &mut graph.walks)?;
        read_list(db, project, "sessions", sessions, &mut graph.sessions)?;
    }
    Ok(Some(Project {
        value,
        updated,
        split: counts.is_some(),
    }))
}

fn read_list<T: DeserializeOwned>(
    db: &Connection,
    project: &str,
    kind: &str,
    count: usize,
    list: &mut Vec<T>,
) -> rusqlite::Result<()> {
    if count > CHUNK {
        if !list.is_empty() {
            return Err(corrupt("duplicate work graph state"));
        }
        let mut query = db.prepare_cached(
            "SELECT ordinal,data_json FROM wg_plan_parts WHERE project=?1 AND kind=?2 ORDER BY ordinal",
        )?;
        let mut rows = query.query(params![project, kind])?;
        while let Some(row) = rows.next()? {
            let ordinal: usize = row.get(0)?;
            if ordinal.checked_mul(CHUNK) != Some(list.len()) {
                return Err(corrupt("missing work graph part"));
            }
            let values =
                serde_json::from_slice::<Vec<T>>(row.get_ref(1)?.as_bytes()?).map_err(corrupt)?;
            if values.len() != count.saturating_sub(list.len()).min(CHUNK) || values.is_empty() {
                return Err(corrupt("incorrect work graph part length"));
            }
            list.extend(values);
        }
    }
    if list.len() != count {
        return Err(corrupt("incorrect work graph part length"));
    }
    Ok(())
}

pub(super) enum Write {
    Full,
    State,
    Task { index: usize, previous_steps: usize },
}

pub(super) fn save(
    db: &Connection,
    project: &str,
    value: &StoredProject,
    updated: i64,
    mode: Write,
) -> Result<(), PersistenceError> {
    let g = &value.graph;
    let counts = [
        g.tasks.len(),
        g.steps.len(),
        g.walks.len(),
        g.sessions.len(),
    ];
    let header = Record::Split {
        counts,
        state: StoredProject {
            graph: ProjectGraph {
                tasks: inline(&g.tasks),
                steps: inline(&g.steps),
                walks: inline(&g.walks),
                sessions: inline(&g.sessions),
                ..Default::default()
            },
            next_plan_number: value.next_plan_number,
            next_node_number: value.next_node_number,
            next_walk_number: value.next_walk_number,
            next_step_id: value.next_step_id,
        },
    };
    let json = serde_json::to_string(&header).map_err(error)?;
    let changed = db.execute(
        "INSERT INTO wg_plan_store(project,data_json,updated_ms) VALUES(?1,?2,?3)
         ON CONFLICT(project) DO UPDATE SET data_json=excluded.data_json,updated_ms=excluded.updated_ms",
        params![project, json, updated],
    )?;
    if changed != 1 {
        return Err(PersistenceError::new(
            "work graph save did not update its project",
        ));
    }
    if matches!(mode, Write::Full) {
        write_part(
            db,
            project,
            "definition",
            0,
            &(&g.plans, &g.nodes, &g.edges),
        )?;
    }
    if let Write::Task {
        index,
        previous_steps,
    } = mode
    {
        // Claim/release/complete only mutate one task and append at most
        // one step. Crossing the inline threshold moves the entire list.
        if g.tasks.len() > CHUNK {
            write_chunk(db, project, "tasks", &g.tasks, index / CHUNK)?;
        }
        if g.steps.len() != previous_steps && g.steps.len() > CHUNK {
            if previous_steps <= CHUNK {
                write_list(db, project, "steps", &g.steps)?;
            } else {
                write_chunk(db, project, "steps", &g.steps, previous_steps / CHUNK)?;
            }
        }
    } else {
        write_list(db, project, "tasks", &g.tasks)?;
        write_list(db, project, "steps", &g.steps)?;
    }
    write_list(db, project, "walks", &g.walks)?;
    write_list(db, project, "sessions", &g.sessions)?;
    session_index::save(db, project, g).map_err(error)
}

fn inline<T: Clone>(list: &[T]) -> Vec<T> {
    if list.len() <= CHUNK {
        list.to_vec()
    } else {
        Vec::new()
    }
}

fn write_chunk<T: Serialize>(
    db: &Connection,
    project: &str,
    kind: &str,
    list: &[T],
    ordinal: usize,
) -> Result<(), PersistenceError> {
    let start = ordinal * CHUNK;
    write_part(
        db,
        project,
        kind,
        ordinal,
        &list[start..list.len().min(start + CHUNK)],
    )
}

fn write_list<T: Serialize>(
    db: &Connection,
    project: &str,
    kind: &str,
    list: &[T],
) -> Result<(), PersistenceError> {
    let chunks = if list.len() > CHUNK { list } else { &[] };
    for (ordinal, chunk) in chunks.chunks(CHUNK).enumerate() {
        write_part(db, project, kind, ordinal, chunk)?;
    }
    db.execute(
        "DELETE FROM wg_plan_parts WHERE project=?1 AND kind=?2 AND ordinal>=?3",
        params![project, kind, chunks.len().div_ceil(CHUNK)],
    )?;
    Ok(())
}

fn write_part<T: Serialize + ?Sized>(
    db: &Connection,
    project: &str,
    kind: &str,
    ordinal: usize,
    value: &T,
) -> Result<(), PersistenceError> {
    let json = serde_json::to_string(value).map_err(error)?;
    let same = db
        .prepare_cached(
            "SELECT data_json=?4 FROM wg_plan_parts WHERE project=?1 AND kind=?2 AND ordinal=?3",
        )?
        .query_row(params![project, kind, ordinal, json], |row| {
            row.get::<_, bool>(0)
        })
        .optional()?;
    if same == Some(true) {
        return Ok(());
    }
    let changed = db
        .prepare_cached(
            "INSERT INTO wg_plan_parts(project,kind,ordinal,data_json) VALUES(?1,?2,?3,?4)
         ON CONFLICT(project,kind,ordinal) DO UPDATE SET data_json=excluded.data_json",
        )?
        .execute(params![project, kind, ordinal, json])?;
    if changed != 1 {
        return Err(PersistenceError::new("work graph part was not saved"));
    }
    Ok(())
}
