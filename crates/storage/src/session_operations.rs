use super::*;
use session_storage::{legacy_session_id_from_index, legacy_session_locator_index};
use sessions::SessionTransfer;
use std::collections::{BTreeSet, HashMap};

/// A persisted intent. Only a confirmed native result authorizes local cleanup.
#[derive(Debug)]
pub struct SessionOperation {
    group: i64,
    members: HashMap<(Backend, PathBuf), (i64, Member)>,
}

#[derive(Serialize, serde::Deserialize, Debug, Eq, PartialEq)]
struct Member {
    id: i64,
    harness: Backend,
    profile: Option<String>,
    locator: PathBuf,
    native: Option<String>,
    project: PathBuf,
    parent_id: Option<i64>,
    parent: Option<String>,
    fork: Option<String>,
    archived: bool,
}

impl Member {
    fn matches(&self, row: &SessionSummary) -> bool {
        let same_path = |a: &Path, b: &Path| {
            a == b || sessions::normalize_session_path(a) == sessions::normalize_session_path(b)
        };
        self.harness == row.harness
            && self.profile == row.profile_id
            && self.native.as_ref().is_none_or(|id| id == &row.id)
            && same_path(&self.locator, &row.path)
            && same_path(&self.project, &row.project)
    }
}

#[derive(Serialize, serde::Deserialize)]
struct Intent {
    group: i64,
    member: Member,
    destination: Option<PathBuf>,
    pending_through: Option<i64>,
}

struct Snapshot {
    member: Member,
    pending_through: Option<i64>,
    busy: bool,
    new_child: bool,
}

// Use the same ID-bound snapshot for validation, reservation and recovery.
// Fetch only identity and queue state, even for a large family.
fn read_snapshots(db: &Connection, ids: &[i64]) -> Result<Vec<Snapshot>, String> {
    let encoded = serde_json::to_string(ids).map_err(|e| e.to_string())?;
    let mut statement = db
        .prepare_cached(
            "WITH selected(id,ord) AS (SELECT value,key FROM json_each(?1))
         SELECT s.id,s.harness,s.profile_id,s.locator,s.backend_id,p.path,s.parent_id,
                s.parent_backend_id,s.forked_from_backend_id,s.archived_at IS NOT NULL,
                (SELECT max(o.id) FROM outbox o WHERE o.session_id=s.id AND o.state='pending'),
                EXISTS(SELECT 1 FROM session_ops o WHERE o.session_id=s.id
                       AND o.state='pending' AND o.kind IN ('move','delete')),
                EXISTS(SELECT 1 FROM sessions child WHERE child.parent_id=s.id
                       AND (child.forked_from_backend_id IS NULL OR
                            EXISTS(SELECT 1 FROM worker_families WHERE child_id=child.id))
                       AND child.id NOT IN (SELECT id FROM selected))
         FROM selected JOIN sessions s ON s.id=selected.id JOIN projects p ON p.id=s.project_id
         WHERE s.locator IS NOT NULL ORDER BY selected.ord",
        )
        .map_err(|e| format!("Prepare session family query: {e}"))?;
    statement
        .query_map([encoded], |r| {
            Ok(Snapshot {
                member: Member {
                    id: r.get(0)?,
                    harness: backend::get(r, 1)?,
                    profile: r.get(2)?,
                    locator: PathBuf::from(r.get::<_, String>(3)?),
                    native: r.get(4)?,
                    project: PathBuf::from(r.get::<_, String>(5)?),
                    parent_id: r.get(6)?,
                    parent: r.get(7)?,
                    fork: r.get(8)?,
                    archived: r.get(9)?,
                },
                pending_through: r.get(10)?,
                busy: r.get(11)?,
                new_child: r.get(12)?,
            })
        })
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(|error| format!("Read session family: {error}"))
}

fn snapshots(db: &Connection, ids: &[i64]) -> Result<Vec<Snapshot>, String> {
    let rows = read_snapshots(db, ids)?;
    if rows.len() != ids.len() {
        return Err("A session is missing. Refresh the session list.".into());
    }
    Ok(rows)
}

fn family_ids(db: &Connection, family: &[SessionSummary]) -> Result<Vec<i64>, String> {
    let legacy = family
        .iter()
        .any(|row| row.app_session_id <= 0)
        .then(|| legacy_session_locator_index(db))
        .transpose()?;
    family
        .iter()
        .map(|row| {
            if row.app_session_id > 0 {
                return Ok(row.app_session_id);
            }
            let index = legacy.as_ref().ok_or("Missing session locator index")?;
            legacy_session_id_from_index(
                index,
                &sessions::normalize_session_path(&row.path),
                Some(row.harness),
                None,
            )?
            .ok_or_else(|| "Session is no longer available. Refresh the session list.".into())
        })
        .collect()
}

const BUSY: &str = "This session has an unfinished move or deletion.";

pub(super) fn require_idle(db: &Connection, id: i64) -> Result<(), String> {
    let busy: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM session_ops WHERE session_id=?1
         AND state='pending' AND kind IN ('move','delete'))",
            [id],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if busy {
        return Err(BUSY.into());
    }
    Ok(())
}

fn checked_family(
    db: &Connection,
    family: &[SessionSummary],
    discard_pending: bool,
) -> Result<Vec<Snapshot>, String> {
    let ids = family_ids(db, family)?;
    let selected = ids.iter().copied().collect::<HashSet<_>>();
    if ids.is_empty() || selected.len() != ids.len() {
        return Err("Expected one distinct identity per session.".into());
    }
    let current = snapshots(db, &ids)?;
    for (row, snapshot) in family.iter().zip(&current) {
        let member = &snapshot.member;
        if snapshot.busy {
            return Err(BUSY.into());
        }
        if snapshot.new_child
            || (member.id != ids[0]
                && member
                    .parent_id
                    .is_some_and(|parent| !selected.contains(&parent)))
            || (member.id == ids[0] && member.archived != row.archived)
            || !member.matches(row)
            || (row.app_session_id > 0 && member.parent_id != row.parent_app_session_id)
        {
            return Err("Session identity or family changed. Refresh the session list.".into());
        }
        if snapshot.pending_through.is_some() && !discard_pending {
            return Err("Send or remove pending messages before moving this session".into());
        }
    }
    Ok(current)
}

fn rename_target(db: &Connection, row: &SessionSummary) -> Result<i64, String> {
    let ids = family_ids(db, std::slice::from_ref(row))?;
    let stored = snapshots(db, &ids)?;
    if stored[0].busy {
        return Err(BUSY.into());
    }
    if !stored[0].member.matches(row) {
        return Err("The session changed before it could be renamed".into());
    }
    Ok(ids[0])
}

enum Completion {
    Finished(SessionOperation, HashSet<i64>),
    Recover(i64),
}

struct PendingChange {
    id: i64,
    intent: Intent,
    result: Option<String>,
}

impl Completion {
    fn pending_changes(
        &self,
        tx: &Transaction<'_>,
    ) -> Result<Vec<(PendingChange, Snapshot)>, String> {
        let group = match self {
            Self::Finished(operation, _) => operation.group,
            Self::Recover(group) => *group,
        };
        let mut query = tx.prepare(
            "SELECT id,session_id,kind,intent_json,result_json,state='failed' FROM session_ops
             WHERE state IN ('pending','failed') AND kind IN ('move','delete') AND
                   CASE WHEN json_valid(intent_json) THEN json_extract(intent_json,'$.group') END=?1"
        ).map_err(|e| format!("Prepare session operation: {e}"))?;
        let rows = query
            .query_map([group], |row| {
                Ok((
                    row.get(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get(4)?,
                    row.get::<_, bool>(5)?,
                ))
            })
            .map_err(|e| format!("Read session operation: {e}"))?;
        let mut ids = Vec::new();
        let mut entries = Vec::new();
        for row in rows {
            let (id, session, kind, json, result, failed) = row.map_err(|e| e.to_string())?;
            // A refused sibling may have merged since the attempt. Its current
            // ID still belongs to this family, but its intent cannot authorize a change.
            ids.push(session);
            if failed {
                continue;
            }
            let intent: Intent =
                serde_json::from_str(&json).map_err(|e| format!("Read session intent: {e}"))?;
            if session != intent.member.id || (kind == "move") != intent.destination.is_some() {
                return Err("The session operation no longer matches its saved intent".into());
            }
            entries.push(PendingChange { id, intent, result });
        }
        if let Self::Finished(operation, _) = self
            && operation.members.len() != ids.len()
        {
            return Err("Missing record for a session in this family".into());
        }
        if let Some(first) = entries.first()
            && entries
                .iter()
                .any(|entry| entry.intent.destination != first.intent.destination)
        {
            return Err("Conflicting destinations for a session family".into());
        }
        let mut current = read_snapshots(tx, &ids)?
            .into_iter()
            .map(|row| (row.member.id, row))
            .collect::<HashMap<_, _>>();
        entries
            .into_iter()
            .map(|entry| {
                let row = current
                    .remove(&entry.intent.member.id)
                    .ok_or("A session is missing. Refresh the session list.")?;
                Ok((entry, row))
            })
            .collect()
    }
}

impl StateStore {
    fn operation_transaction(&mut self) -> Result<Transaction<'_>, String> {
        self.connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| format!("Start session operation: {e}"))
    }

    pub fn contains_current_sessions(&self, rows: &[&SessionSummary]) -> Result<bool, String> {
        let bound = rows.iter().filter(|row| row.app_session_id > 0);
        let ids = bound
            .clone()
            .map(|row| row.app_session_id)
            .collect::<Vec<_>>();
        let stored = read_snapshots(&self.connection, &ids)?;
        Ok(stored.len() == ids.len()
            && stored
                .iter()
                .zip(bound)
                .all(|(s, row)| !s.busy && s.member.matches(row)))
    }

    pub fn validate_session_rename(&self, row: &SessionSummary) -> Result<(), String> {
        rename_target(&self.connection, row).map(|_| ())
    }

    // A title acknowledgement never creates or merges sessions. Recheck the
    // identity in the transaction that consumes the acknowledgement.
    pub fn save_session_title(
        &mut self,
        row: &SessionSummary,
        title: &str,
    ) -> Result<SessionSummary, String> {
        let tx = self.operation_transaction()?;
        let id = rename_target(&tx, row)?;
        // A live acknowledgement may be the first native ID for an old
        // path-only row. Never overwrite an already bound identity.
        let native = (row.id != row.path.to_string_lossy()).then_some(&row.id);
        let changed = tx.execute(
            "UPDATE sessions SET title=?2, modified_ms=?3, backend_id=coalesce(backend_id,?4),
                 search_text=CASE WHEN title=?2 THEN search_text ELSE search_text || ' ' || LOWER(?2) END
             WHERE id=?1",
            params![id, title, now_ms(), native],
        ).map_err(|e| format!("Save session title: {e}"))?;
        if changed != 1 {
            return Err("Could not save the session title".into());
        }
        let mut saved = Self::read_cached_sessions(&tx, Some(id))?
            .pop()
            .ok_or("Renamed session is missing")?;
        tx.commit().map_err(|e| e.to_string())?;
        saved.is_running = row.is_running;
        Ok(saved)
    }

    pub fn session_family_has_pending(&self, family: &[SessionSummary]) -> Result<bool, String> {
        let ids = serde_json::to_string(&family_ids(&self.connection, family)?)
            .map_err(|e| e.to_string())?;
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM outbox WHERE state='pending'
             AND session_id IN (SELECT value FROM json_each(?1)))",
                [ids],
                |r| r.get(0),
            )
            .map_err(|e| format!("Check pending session messages: {e}"))
    }

    pub fn validate_session_operation(
        &self,
        family: &[SessionSummary],
        discard_pending: bool,
    ) -> Result<(), String> {
        let tx = self
            .connection
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        checked_family(&tx, family, discard_pending).map(|_| ())
    }

    pub fn begin_session_operation(
        &mut self,
        family: &[SessionSummary],
        destination: Option<&Path>,
        discard_pending: bool,
    ) -> Result<SessionOperation, String> {
        let tx = self.operation_transaction()?;
        let snapshots = checked_family(&tx, family, discard_pending)?;
        // Surviving members of a partially completed operation must never
        // share a group with a later operation on the same root session.
        let group = tx
            .query_row("SELECT coalesce(max(id),0)+1 FROM session_ops", [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|e| e.to_string())?;
        let mut operation = SessionOperation {
            group,
            members: HashMap::with_capacity(family.len()),
        };
        let kind = if destination.is_some() {
            "move"
        } else {
            "delete"
        };
        for (index, (snapshot, row)) in snapshots.into_iter().zip(family).enumerate() {
            let id = group + index as i64;
            let intent = Intent {
                group,
                member: snapshot.member,
                destination: destination.map(Path::to_owned),
                pending_through: snapshot.pending_through,
            };
            let encoded = serde_json::to_string(&intent).map_err(|e| e.to_string())?;
            tx.execute(
                "DELETE FROM session_ops WHERE session_id=?1 AND kind IN ('move','delete') AND state='failed'",
                [intent.member.id],
            ).map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO session_ops(id,session_id,kind,intent_json,created_ms) VALUES(?1,?2,?3,?4,?5)",
                params![id, intent.member.id, kind, encoded, now_ms()],
            ).map_err(|e| format!("Record session operation: {e}"))?;
            operation
                .members
                .insert((row.harness, row.path.clone()), (id, intent.member));
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(operation)
    }

    /// Commit the native receipt before the next backend runs. A failed local
    /// transaction can then be retried without invoking the backend again.
    pub fn record_session_progress(
        &mut self,
        operation: &SessionOperation,
        targets: &[sessions::SessionTarget],
        transfer: Option<&SessionTransfer>,
    ) -> Result<(), String> {
        let tx = self.operation_transaction()?;
        for target in targets {
            let (id, member) = operation
                .members
                .get(&(target.harness, target.path.clone()))
                .ok_or("The backend changed an unexpected session")?;
            if member.native.as_deref().is_some_and(|native| {
                native != target.id && native != member.locator.to_string_lossy()
            }) {
                return Err("The backend confirmed a different session identity".into());
            }
            let result = transfer
                .map(|t| member.relocated(&t.paths, &t.ids))
                .transpose()?;
            let result = serde_json::to_string(&result).map_err(|e| e.to_string())?;
            let changed = tx.execute(
                "UPDATE session_ops SET result_json=?2
                 WHERE id=?1 AND state='pending' AND result_json IS NULL AND kind=?3 AND session_id=?4",
                params![id,result,if transfer.is_some() { "move" } else { "delete" },member.id])
                .map_err(|e| format!("Record session operation result: {e}"))?;
            if changed != 1 {
                return Err(
                    "Could not match the backend result to a pending session operation".into(),
                );
            }
        }
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn fail_session_operation(
        &mut self,
        operation: SessionOperation,
        error: &str,
        unconfirmed: &[sessions::SessionTarget],
    ) -> Result<(), String> {
        let held = unconfirmed
            .iter()
            .map(|target| {
                operation
                    .members
                    .get(&(target.harness, target.path.clone()))
                    .map(|(id, _)| *id)
                    .ok_or("The backend reported an unexpected session")
            })
            .collect::<Result<HashSet<_>, _>>()?;
        // A refusal is a backend result too. Keep it even if applying a
        // different member's confirmed change fails and has to be retried.
        let tx = self.operation_transaction()?;
        for (id, member) in operation.members.values() {
            if held.contains(id) {
                continue;
            }
            tx.execute(
                "UPDATE session_ops SET state='failed',result_json=json_quote(?3)
                 WHERE id=?1 AND session_id=?2 AND state='pending' AND result_json IS NULL",
                params![id, member.id, error],
            )
            .map_err(|e| format!("Record failed session operation: {e}"))?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        self.apply_session_operation(Completion::Finished(operation, held))
    }

    pub fn finish_session_operation(&mut self, operation: SessionOperation) -> Result<(), String> {
        self.apply_session_operation(Completion::Finished(operation, HashSet::new()))
    }

    pub fn recover_session_operations(&mut self) -> Result<(), String> {
        let pending = self
            .connection
            .prepare(
                "SELECT DISTINCT CASE WHEN json_valid(intent_json)
                     THEN json_extract(intent_json,'$.group') END
                 FROM session_ops WHERE state='pending' AND kind IN ('move','delete')",
            )
            .and_then(|mut q| {
                q.query_map([], |r| Ok(r.get_ref(0)?.as_i64().ok()))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|e| format!("Read unfinished session operations: {e}"))?;
        let errors = pending
            .into_iter()
            .filter_map(|group| match group {
                Some(id) if id > 0 => self.apply_session_operation(Completion::Recover(id)).err(),
                _ => Some("An unfinished session change has a damaged record. Its messages remain on hold.".to_owned()),
            })
            .collect::<Vec<_>>();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }

    fn apply_session_operation(&mut self, completion: Completion) -> Result<(), String> {
        let tx = self.operation_transaction()?;
        let mut deleted = Vec::new();
        let mut uncertain = Vec::new();
        let mut destination = None;
        for (PendingChange { id, intent, result }, snapshot) in completion.pending_changes(&tx)? {
            let member = intent.member;
            let Some(result) = result else {
                match completion {
                    Completion::Finished(_, ref held) if held.contains(&id) => continue,
                    Completion::Finished(_, _) => {
                        return Err(
                            "Missing backend confirmation for a session in this family".into()
                        );
                    }
                    Completion::Recover(_) => uncertain.push(member.locator.display().to_string()),
                }
                continue;
            };
            if !snapshot.busy || snapshot.new_child || snapshot.member != member {
                return Err("Session identity changed after the backend operation. Local state was preserved.".into());
            }
            if snapshot.pending_through > intent.pending_through {
                return Err(
                    "New messages arrived during the session operation. Local state was preserved."
                        .into(),
                );
            }
            let update: Option<Relocation> =
                serde_json::from_str(&result).map_err(|e| e.to_string())?;
            match (intent.destination, update) {
                (Some(project), Some(update)) => {
                    if intent.pending_through.is_some() {
                        tx.execute("UPDATE outbox SET state='cancelled', error=NULL WHERE session_id=?1 AND state='pending'",
                            [member.id]).map_err(|e| e.to_string())?;
                    }
                    let project_id = match destination {
                        Some(id) => id,
                        None => *destination.insert(ensure_project(
                            &tx,
                            &project,
                            u64_to_i64(now_ms()),
                        )?),
                    };
                    update.apply(&tx, member.id, project_id)?;
                }
                (None, None) => deleted.push(member.id),
                _ => return Err("Mismatched session operation result".into()),
            }
            tx.execute("DELETE FROM session_ops WHERE id=?1", [id])
                .map_err(|e| e.to_string())?;
        }
        let checkouts = delete_members(&tx, &deleted)?;
        tx.commit()
            .map_err(|e| format!("Commit session operation: {e}"))?;
        self.release_checkouts(checkouts);
        if uncertain.is_empty() {
            Ok(())
        } else {
            Err(format!(
                "The backend did not confirm these session changes. Their messages are on hold: {}",
                uncertain.join(", ")
            ))
        }
    }

    fn release_checkouts(&mut self, checkouts: BTreeSet<String>) {
        for path in checkouts {
            if let Err(error) = self.release_unused_worktree(Path::new(&path)) {
                log::warn!("Retained checkout after session deletion: {error}");
            }
        }
    }
}

#[derive(Serialize, serde::Deserialize)]
struct Relocation {
    locator: PathBuf,
    native: Option<String>,
    parent: Option<String>,
    fork: Option<String>,
}

impl Member {
    fn relocated(
        &self,
        paths: &HashMap<PathBuf, PathBuf>,
        ids: &HashMap<String, String>,
    ) -> Result<Relocation, String> {
        let source = sessions::normalize_session_path(&self.locator);
        let target = paths
            .get(&source)
            .or_else(|| paths.get(&self.locator))
            .ok_or_else(|| format!("Missing move result for {}", source.display()))?;
        let remap = |old: &Option<String>| {
            old.as_ref()
                .map(|value| ids.get(value).unwrap_or(value).clone())
        };
        Ok(Relocation {
            locator: sessions::normalize_session_path(target),
            native: remap(&self.native).or_else(|| {
                ids.get(self.locator.to_string_lossy().as_ref())
                    .or_else(|| ids.get(source.to_string_lossy().as_ref()))
                    .cloned()
            }),
            parent: remap(&self.parent),
            fork: remap(&self.fork),
        })
    }
}

impl Relocation {
    fn apply(&self, tx: &Transaction<'_>, id: i64, project_id: i64) -> Result<(), String> {
        let changed = tx
            .execute(
                "UPDATE sessions SET locator=?2,project_id=?3,backend_id=?4,parent_backend_id=?5,
             forked_from_backend_id=?6 WHERE id=?1",
                params![
                    id,
                    self.locator.to_string_lossy(),
                    project_id,
                    self.native,
                    self.parent,
                    self.fork
                ],
            )
            .map_err(|e| format!("Move session {id}: {e}"))?;
        if changed != 1 {
            return Err(format!("Could not move session {id}"));
        }
        Ok(())
    }
}

fn delete_members(tx: &Transaction<'_>, members: &[i64]) -> Result<BTreeSet<String>, String> {
    if members.is_empty() {
        return Ok(BTreeSet::new());
    }
    super::workgraph_identity::delete(tx, members)?;
    let ids = serde_json::to_string(members).map_err(|e| e.to_string())?;
    let checkouts = tx
        .prepare(
            "SELECT p.path FROM sessions s JOIN projects p ON p.id=s.project_id
             WHERE s.id IN (SELECT value FROM json_each(?1)) AND EXISTS (
               SELECT 1 FROM managed_worktrees w
               WHERE p.path=w.path OR substr(p.path,1,length(w.path)+1)=w.path||'/')",
        )
        .and_then(|mut q| {
            q.query_map([&ids], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(|e| format!("Read session checkouts: {e}"))?;
    let deleted = tx
        .execute(
            "DELETE FROM sessions WHERE id IN (SELECT value FROM json_each(?1))",
            [ids],
        )
        .map_err(|e| format!("Delete sessions: {e}"))?;
    if deleted != members.len() {
        return Err("Could not delete the whole session family".into());
    }
    Ok(checkouts)
}

#[cfg(test)]
#[path = "session_path_tests.rs"]
mod legacy_fixtures;

#[cfg(test)]
#[path = "session_operations_tests.rs"]
mod tests;
