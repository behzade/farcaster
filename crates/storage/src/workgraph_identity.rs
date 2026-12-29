use super::*;
use crate::sessions::AppSessionId;

const MIGRATION_KEY: &str = "workgraph_application_session_keys";

impl StateStore {
    pub fn workgraph(&mut self) -> workgraph::WorkGraph<workgraph::SqliteAdapter<'_>> {
        let adapter = workgraph::SqliteAdapter::borrow(&mut self.connection)
            .before_write(migrate_in_transaction);
        workgraph::WorkGraph::new(adapter)
    }
}

struct IndexedIdentity {
    key: String,
    native_id: Option<String>,
    locator: Option<PathBuf>,
    project: PathBuf,
}

pub(super) fn migrate(connection: &mut Connection) -> Result<(), String> {
    if matches!(migration(connection)?, Migration::Current) {
        return Ok(());
    }
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| format!("start workgraph identity migration: {error}"))?;
    migrate_in_transaction(&tx)?;
    tx.commit()
        .map_err(|error| format!("commit workgraph identity migration: {error}"))
}

enum Migration {
    Current,
    All,
    Retry(HashSet<String>),
}

fn migration(connection: &Connection) -> Result<Migration, String> {
    let marker: Option<String> = connection
        .prepare_cached("SELECT value FROM meta WHERE key=?1")
        .and_then(|mut query| query.query_row([MIGRATION_KEY], |row| row.get(0)))
        .optional()
        .map_err(|error| format!("read workgraph identity migration: {error}"))?;
    let Some(marker) = marker else {
        return Ok(Migration::All);
    };
    if marker == "1" {
        return Ok(Migration::Current);
    }
    // A native id can itself look like an app key. Never run the legacy
    // resolver twice on projects that have already migrated.
    let pending: HashSet<String> = serde_json::from_str(&marker)
        .map_err(|error| format!("read deferred workgraph migrations: {error}"))?;
    let unreadable =
        workgraph::unreadable_projects(connection).map_err(|error| error.to_string())?;
    Ok(if pending.is_subset(&unreadable) {
        Migration::Current
    } else {
        Migration::Retry(pending)
    })
}

fn migrate_in_transaction(tx: &Transaction<'_>) -> Result<(), String> {
    let scope = migration(tx)?;
    if matches!(scope, Migration::Current) {
        return Ok(());
    }
    let identities = tx.prepare(
        "SELECT s.id,COALESCE(s.backend_id,s.locator),s.locator,p.path FROM sessions s JOIN projects p ON p.id=s.project_id",
    ).map_err(|error| error.to_string())?
        .query_map([], |row| {
            let id: i64 = row.get(0)?;
            Ok((id, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, String>(3)?))
        }).map_err(|error| error.to_string())?
        .collect::<rusqlite::Result<Vec<_>>>().map_err(|error| error.to_string())?
        .into_iter().map(|(id, native_id, locator, project)| {
            Ok(IndexedIdentity {
                key: AppSessionId::try_from(id)?.to_key(),
                native_id,
                locator: locator.map(|path| crate::sessions::normalize_session_path(Path::new(&path))),
                project: crate::sessions::normalize_session_path(Path::new(&project)),
            })
        }).collect::<Result<Vec<_>, String>>()?;
    workgraph::remap_session_keys(tx, |project, native_id, locator| {
        if let Migration::Retry(pending) = &scope
            && !pending.contains(project)
        {
            return None;
        }
        let project = crate::sessions::normalize_session_path(Path::new(project));
        let locator = locator.map(|path| crate::sessions::normalize_session_path(Path::new(path)));
        let mut matches = identities.iter().filter(|identity| {
            identity.project == project
                && identity.native_id.as_deref() == Some(native_id)
                && locator
                    .as_ref()
                    .is_none_or(|path| identity.locator.as_ref() == Some(path))
        });
        match (matches.next(), matches.next()) {
            (Some(identity), None) => Some(identity.key.clone()),
            _ if AppSessionId::from_key(native_id).is_some() => {
                Some(format!("legacy-session:{native_id}"))
            }
            _ => None,
        }
    })
    .map_err(|error| format!("migrate workgraph session keys: {error}"))?;
    let mut pending = workgraph::unreadable_projects(tx).map_err(|error| error.to_string())?;
    if let Migration::Retry(previous) = scope {
        pending.retain(|project| previous.contains(project));
    }
    let marker = if pending.is_empty() {
        "1".into()
    } else {
        serde_json::to_string(&pending).map_err(|error| error.to_string())?
    };
    tx.execute(
        "INSERT INTO meta(key,value) VALUES(?1,?2)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        params![MIGRATION_KEY, marker],
    )
    .map_err(|error| format!("record workgraph identity migration: {error}"))?;
    Ok(())
}

pub(super) fn merge(tx: &Transaction<'_>, keep: i64, other: i64) -> Result<(), String> {
    migrate_in_transaction(tx)?;
    let keep = AppSessionId::try_from(keep)?.to_key();
    let other = AppSessionId::try_from(other)?.to_key();
    workgraph::merge_session_key(tx, &other, &keep)
        .map_err(|error| format!("merge workgraph session keys: {error}"))
}

pub(super) fn delete(tx: &Transaction<'_>, ids: &[i64]) -> Result<(), String> {
    if ids.is_empty() {
        return Ok(());
    }
    migrate_in_transaction(tx)?;
    let keys = ids
        .iter()
        .map(|id| AppSessionId::try_from(*id).map(|id| id.to_key()))
        .collect::<Result<Vec<_>, _>>()?;
    workgraph::delete_session_keys(tx, &keys, u64_to_i64(now_ms()))
        .map_err(|error| format!("delete workgraph session keys: {error}"))
}

#[cfg(test)]
#[path = "workgraph_identity_tests.rs"]
mod tests;
