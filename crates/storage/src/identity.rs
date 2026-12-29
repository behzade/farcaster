use super::*;
use crate::agents::Backend;

pub(super) fn resolve_session_profile(
    connection: &Connection,
    locator: &Path,
    explicit: Option<&str>,
) -> Result<Option<String>, String> {
    resolve_harness_profile(connection, locator, None, explicit)
}

pub(super) fn resolve_harness_profile(
    connection: &Connection,
    locator: &Path,
    harness: Option<&str>,
    explicit: Option<&str>,
) -> Result<Option<String>, String> {
    let mut statement = connection
        .prepare("SELECT DISTINCT profile_id FROM sessions WHERE locator=?1 AND (?2 IS NULL OR harness=?2)")
        .map_err(|error| format!("prepare session profile: {error}"))?;
    let profiles = statement
        .query_map(params![locator.to_string_lossy(), harness], |row| {
            row.get::<_, Option<String>>(0)
        })
        .map_err(|error| format!("read session profile: {error}"))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| format!("decode session profile: {error}"))?;
    if profiles.len() > 1 {
        return Err(format!(
            "session locator has conflicting profiles: {}",
            locator.display()
        ));
    }
    let stored = profiles.into_iter().next();
    let inferred = crate::sessions::profile_id_from_locator(locator);
    if let Some(explicit) = explicit {
        if stored
            .as_ref()
            .and_then(|profile| profile.as_deref())
            .is_some_and(|profile| profile != explicit)
            || inferred
                .as_deref()
                .is_some_and(|profile| profile != explicit)
        {
            return Err(format!(
                "session profile conflicts with its locator: {}",
                locator.display()
            ));
        }
        return Ok(Some(explicit.to_owned()));
    }
    Ok(stored.unwrap_or(inferred))
}

pub(super) fn bind_locator(
    transaction: &Transaction<'_>,
    draft_id: &str,
    locator: &Path,
) -> Result<(), String> {
    let draft_row: Option<(i64, String, Option<String>)> = transaction
        .query_row(
            "SELECT id, harness, profile_id FROM sessions WHERE client_key=?1",
            [draft_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((draft_session_id, harness, draft_profile)) = draft_row else {
        return Ok(());
    };
    let profile_id = resolve_harness_profile(
        transaction,
        locator,
        Some(&harness),
        draft_profile.as_deref(),
    )?;
    let existing: Option<i64> = transaction
        .query_row(
            "SELECT id FROM sessions WHERE harness=?1 AND locator=?2",
            params![harness, locator.to_string_lossy()],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    attach_draft_locator(
        transaction,
        draft_session_id,
        existing,
        profile_id.as_deref(),
        locator,
    )
}

pub(super) fn attach_draft_locator(
    transaction: &Transaction<'_>,
    draft_session_id: i64,
    existing: Option<i64>,
    profile_id: Option<&str>,
    locator: &Path,
) -> Result<(), String> {
    if let Some(existing) = existing.filter(|existing| *existing != draft_session_id) {
        merge_session(transaction, draft_session_id, existing)?;
    }
    transaction
        .execute(
            "UPDATE sessions SET locator=?2, profile_id=?3 WHERE id=?1",
            params![draft_session_id, locator.to_string_lossy(), profile_id],
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
}

pub(super) fn clear_fork_parent(tx: &Transaction<'_>, id: i64) -> Result<(), String> {
    tx.execute(
        "WITH RECURSIVE ancestors(id,parent_id,archived_at) AS (
             SELECT id,parent_id,archived_at FROM sessions WHERE id=?1
             UNION
             SELECT parent.id,parent.parent_id,parent.archived_at FROM sessions parent
               JOIN ancestors child ON child.parent_id=parent.id
         )
         UPDATE sessions SET archived_at=COALESCE(archived_at,
             (SELECT archived_at FROM ancestors WHERE parent_id IS NULL)),
             parent_id=NULL,parent_backend_id=NULL
          WHERE id=?1 AND forked_from_backend_id IS NOT NULL
            AND NOT EXISTS(SELECT 1 FROM worker_families WHERE child_id=?1)",
        [id],
    )
    .map_err(|error| format!("separate fork ancestry from worker ownership: {error}"))?;
    Ok(())
}

pub(super) fn merge_session(tx: &Transaction<'_>, keep: i64, other: i64) -> Result<(), String> {
    // A native result belongs to the exact identity that the user confirmed.
    // Never rebind an unfinished operation to a merged session.
    super::session_operations::require_idle(tx, keep)?;
    super::session_operations::require_idle(tx, other)?;
    super::workgraph_identity::merge(tx, keep, other)?;
    super::conversation_store::merge(tx, keep, other)
        .map_err(|e| format!("merge stored transcript: {e}"))?;
    let offset: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(seq), 0) FROM session_events WHERE session_id=?1",
            [keep],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    let keep_client_key = tx
        .query_row(
            "SELECT client_key FROM sessions WHERE id=?1",
            [keep],
            |row| row.get::<_, Option<String>>(0),
        )
        .map_err(|error| error.to_string())?;
    let transferred_draft = if keep_client_key.is_none() {
        let other_draft = tx
            .query_row(
                "SELECT client_key,submitted,rail_order,created_ms FROM sessions WHERE id=?1",
                [other],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, bool>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .map_err(|error| error.to_string())?;
        if other_draft.0.is_some() {
            tx.execute("UPDATE sessions SET client_key=NULL WHERE id=?1", [other])
                .map_err(|error| format!("release merged draft identity: {error}"))?;
            Some(other_draft)
        } else {
            None
        }
    } else {
        None
    };
    for sql in [
        "UPDATE sessions SET
           profile_id=COALESCE(profile_id,(SELECT profile_id FROM sessions WHERE id=?2)),
           backend_id=COALESCE((SELECT backend_id FROM sessions WHERE id=?2),backend_id),
           parent_backend_id=COALESCE(parent_backend_id,(SELECT parent_backend_id FROM sessions WHERE id=?2)),
           forked_from_backend_id=COALESCE(forked_from_backend_id,(SELECT forked_from_backend_id FROM sessions WHERE id=?2)),
           title=COALESCE(NULLIF((SELECT title FROM sessions WHERE id=?2),''),title),
           first_user_message=COALESCE(NULLIF((SELECT first_user_message FROM sessions WHERE id=?2),''),first_user_message),
           search_text=TRIM(search_text || ' ' || (SELECT search_text FROM sessions WHERE id=?2)),
           timestamp=COALESCE((SELECT timestamp FROM sessions WHERE id=?2),timestamp),
           modified_ms=MAX(modified_ms,(SELECT modified_ms FROM sessions WHERE id=?2)),
           archived_at=CASE WHEN EXISTS(
             SELECT 1 FROM session_events WHERE session_id IN (?1,?2)
               AND json_extract(body,'$.type')='session_archive_intent'
           ) THEN (
             SELECT s.archived_at FROM sessions s
               JOIN session_events e ON e.session_id=s.id
              WHERE s.id IN (?1,?2) AND json_extract(e.body,'$.type')='session_archive_intent'
              ORDER BY e.t DESC, s.id DESC, e.seq DESC LIMIT 1
           ) ELSE COALESCE(archived_at,(SELECT archived_at FROM sessions WHERE id=?2)) END,
           record_coverage=CASE
             WHEN record_coverage='complete' OR (SELECT record_coverage FROM sessions WHERE id=?2)='complete' THEN 'complete'
             WHEN record_coverage='partial' OR (SELECT record_coverage FROM sessions WHERE id=?2)='partial' THEN 'partial'
             ELSE 'unloaded' END,
           message_count=MAX(message_count,(SELECT message_count FROM sessions WHERE id=?2)),
           input_tokens=MAX(input_tokens,(SELECT input_tokens FROM sessions WHERE id=?2)),
           output_tokens=MAX(output_tokens,(SELECT output_tokens FROM sessions WHERE id=?2)),
           cache_read_tokens=MAX(cache_read_tokens,(SELECT cache_read_tokens FROM sessions WHERE id=?2)),
           cache_write_tokens=MAX(cache_write_tokens,(SELECT cache_write_tokens FROM sessions WHERE id=?2)),
           total_tokens=MAX(total_tokens,(SELECT total_tokens FROM sessions WHERE id=?2)),
           cost_micros=MAX(cost_micros,(SELECT cost_micros FROM sessions WHERE id=?2)),
           submitted=MAX(submitted,(SELECT submitted FROM sessions WHERE id=?2)),
           rail_order=CASE WHEN rail_order=0
             THEN (SELECT rail_order FROM sessions WHERE id=?2) ELSE rail_order END,
           created_ms=MIN(created_ms,(SELECT created_ms FROM sessions WHERE id=?2)),
           parent_id=CASE
             WHEN EXISTS(SELECT 1 FROM worker_families WHERE child_id IN (?1,?2))
               THEN COALESCE(parent_id,(SELECT parent_id FROM sessions WHERE id=?2))
             WHEN forked_from_backend_id IS NOT NULL THEN parent_id
             WHEN (SELECT forked_from_backend_id FROM sessions WHERE id=?2) IS NOT NULL
               THEN (SELECT parent_id FROM sessions WHERE id=?2)
             ELSE COALESCE(parent_id,(SELECT parent_id FROM sessions WHERE id=?2)) END
         WHERE id=?1",
        "INSERT INTO composer_sessions(session_id, text, cursor, selection_start, selection_end, history_json, updated_ms, attachments_json)
         SELECT ?1, text, cursor, selection_start, selection_end, history_json, updated_ms, attachments_json
           FROM composer_sessions WHERE session_id=?2
         ON CONFLICT(session_id) DO UPDATE SET
           text=excluded.text, cursor=excluded.cursor, selection_start=excluded.selection_start,
           selection_end=excluded.selection_end, history_json=excluded.history_json,
           attachments_json=excluded.attachments_json,
           updated_ms=excluded.updated_ms
         WHERE excluded.updated_ms > composer_sessions.updated_ms",
        "INSERT INTO session_models SELECT ?1, provider, model, effort, service_tier
           FROM session_models WHERE session_id=?2
         ON CONFLICT(session_id) DO NOTHING",
        "INSERT INTO worker_families(child_id, execution_json, routing_json, last_status)
         SELECT ?1, execution_json, routing_json, last_status FROM worker_families WHERE child_id=?2
         ON CONFLICT(child_id) DO UPDATE SET
           routing_json=COALESCE(worker_families.routing_json, excluded.routing_json),
           last_status=COALESCE(worker_families.last_status, excluded.last_status)",
        "UPDATE session_ops SET session_id=?1 WHERE session_id=?2",
        "UPDATE session_turns SET session_id=?1 WHERE session_id=?2",
        "UPDATE session_reviews SET session_id=?1 WHERE session_id=?2",
        "UPDATE sessions SET parent_id=?1 WHERE parent_id=?2 AND id != ?1",
    ] {
        tx.execute(sql, params![keep, other]).map_err(|error| format!("merge session state: {error}"))?;
    }
    clear_fork_parent(tx, keep)?;
    if let Some((client_key, submitted, rail_order, created_ms)) = transferred_draft {
        tx.execute(
            "UPDATE sessions SET client_key=?2,submitted=?3,rail_order=?4,created_ms=?5 WHERE id=?1",
            params![keep, client_key, submitted, rail_order, created_ms],
        )
        .map_err(|error| format!("retain merged draft state: {error}"))?;
    }
    tx.execute(
        "INSERT INTO session_events SELECT ?1, seq+?3, t, schema_version, body
           FROM session_events WHERE session_id=?2",
        params![keep, other, offset],
    )
    .map_err(|error| error.to_string())?;
    tx.execute(
        "UPDATE outbox SET session_id=?1, submission_event_seq=submission_event_seq+?3
          WHERE session_id=?2",
        params![keep, other, offset],
    )
    .map_err(|error| error.to_string())?;
    tx.execute("DELETE FROM sessions WHERE id=?1", [other])
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub(super) fn family_locator_root(locator_root: &Path, project: &Path) -> PathBuf {
    use sha2::{Digest as _, Sha256};

    let project = crate::sessions::normalize_session_path(project);
    let digest = Sha256::digest(project.to_string_lossy().as_bytes());
    let hash: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    locator_root.join(hash)
}

fn caller_identity_repaired(connection: &Connection) -> Result<bool, String> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='profiled_caller_identity_repaired_v1')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| format!("check caller identity repair: {error}"))
}

pub(super) fn repair_profiled_caller_placeholders(
    connection: &mut Connection,
    locator_root: &Path,
) -> Result<(), String> {
    if caller_identity_repaired(connection)? {
        return Ok(());
    }
    let tx = connection
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|error| format!("repair caller session identity: {error}"))?;
    if caller_identity_repaired(&tx)? {
        return Ok(());
    }
    let placeholders = {
        let mut statement = tx
            .prepare(
                "SELECT s.id,s.locator,s.backend_id,s.harness,s.project_id,p.path
                   FROM sessions s JOIN projects p ON p.id=s.project_id
                  WHERE s.profile_id IS NULL AND s.client_key IS NULL
                    AND s.backend_id IS NOT NULL AND s.title='' AND s.first_user_message=''
                    AND s.message_count=0 AND s.submitted=0
                    AND NOT EXISTS(SELECT 1 FROM session_events e WHERE e.session_id=s.id)
                    AND NOT EXISTS(SELECT 1 FROM composer_sessions c WHERE c.session_id=s.id)
                    AND NOT EXISTS(SELECT 1 FROM outbox o WHERE o.session_id=s.id)
                    AND NOT EXISTS(SELECT 1 FROM session_ops o WHERE o.session_id=s.id)
                    AND NOT EXISTS(SELECT 1 FROM sessions c WHERE c.parent_id=s.id)",
            )
            .map_err(|error| format!("find caller session placeholders: {error}"))?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                    row.get::<_, String>(5)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| error.to_string())?
    };
    for (placeholder, locator, native_id, harness, project_id, project) in placeholders {
        let encoded =
            url::form_urlencoded::byte_serialize(native_id.as_bytes()).collect::<String>();
        let expected = family_locator_root(locator_root, Path::new(&project))
            .join(&harness)
            .join(encoded);
        if crate::sessions::normalize_session_path(Path::new(&locator))
            != crate::sessions::normalize_session_path(&expected)
        {
            continue;
        }
        let targets = {
            let mut statement = tx
                .prepare(
                    "SELECT id,archived_at FROM sessions
                      WHERE project_id=?1 AND harness=?2 AND backend_id=?3
                        AND profile_id IS NOT NULL",
                )
                .map_err(|error| error.to_string())?;
            statement
                .query_map(params![project_id, harness, native_id], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?))
                })
                .map_err(|error| error.to_string())?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|error| error.to_string())?
        };
        if let [(target, archived_at)] = targets.as_slice() {
            merge_session(&tx, *target, placeholder)?;
            tx.execute(
                "UPDATE sessions SET archived_at=?2 WHERE id=?1",
                params![target, archived_at],
            )
            .map_err(|error| format!("restore profiled archive state: {error}"))?;
        }
    }
    tx.execute(
        "INSERT INTO meta(key,value) VALUES('profiled_caller_identity_repaired_v1','1')",
        [],
    )
    .map_err(|error| format!("mark caller identity repair: {error}"))?;
    tx.commit()
        .map_err(|error| format!("commit caller session repair: {error}"))
}

pub(super) fn ensure_locator_session(
    transaction: &Transaction<'_>,
    harness: Backend,
    identity: &str,
    project_id: i64,
    locator_root: &Path,
) -> Result<i64, String> {
    let supplied_path = Path::new(identity);
    let native_id = (!supplied_path.is_absolute()).then_some(identity);
    let locator = if supplied_path.is_absolute() {
        crate::sessions::normalize_session_path(supplied_path)
    } else {
        let encoded = url::form_urlencoded::byte_serialize(identity.as_bytes()).collect::<String>();
        locator_root.join(harness.as_str()).join(encoded)
    };
    let locator = crate::sessions::normalize_session_path(&locator);
    let profile_id = resolve_harness_profile(transaction, &locator, Some(harness.as_str()), None)?;
    let locator_text = locator.to_string_lossy();
    let mut statement = transaction
        .prepare(
            "SELECT id, locator FROM sessions WHERE harness=?1 AND project_id=?2
               AND profile_id IS ?5
               AND (locator=?3 OR (?4 IS NOT NULL AND backend_id=?4))
             ORDER BY backend_id=?4 DESC, locator=?3 DESC, id",
        )
        .map_err(|error| format!("prepare family session lookup: {error}"))?;
    let ids = statement
        .query_map(
            params![
                harness.as_str(),
                project_id,
                locator_text.as_ref(),
                native_id,
                profile_id,
            ],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .map_err(|error| format!("find family session: {error}"))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| format!("decode family session: {error}"))?;
    drop(statement);
    if let Some(((keep, keep_locator), others)) = ids.split_first() {
        for &(other, _) in others {
            merge_session(transaction, *keep, other)?;
        }
        let retained_locator = keep_locator.as_deref().filter(|current| {
            native_id.is_some_and(|native_id| {
                crate::agents::external_session_identity(Path::new(current)).is_some_and(
                    |(stored_harness, stored_id)| {
                        stored_harness == harness && stored_id == native_id
                    },
                )
            })
        });
        transaction
            .execute(
                "UPDATE sessions SET locator=?2, backend_id=COALESCE(?3,backend_id) WHERE id=?1",
                params![
                    *keep,
                    retained_locator.unwrap_or(locator_text.as_ref()),
                    native_id
                ],
            )
            .map_err(|error| format!("canonicalize family session: {error}"))?;
        return Ok(*keep);
    }
    let now = u64_to_i64(now_ms());
    transaction
        .execute(
            "INSERT INTO sessions(
               project_id, harness, locator, backend_id, profile_id, modified_ms, created_ms
             ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![
                project_id,
                harness.as_str(),
                locator_text.as_ref(),
                native_id,
                profile_id,
                now
            ],
        )
        .map_err(|error| format!("insert locator session: {error}"))?;
    Ok(transaction.last_insert_rowid())
}

pub(super) fn ensure_project(
    transaction: &Transaction<'_>,
    path: &Path,
    added_ms: i64,
) -> Result<i64, String> {
    let path = crate::sessions::normalize_session_path(path);
    let path = path.to_string_lossy();
    transaction
        .execute(
            "INSERT INTO projects(path, added_ms) VALUES(?1, ?2)
             ON CONFLICT(path) DO NOTHING",
            params![path.as_ref(), added_ms],
        )
        .map_err(|error| format!("ensure project {path}: {error}"))?;
    transaction
        .query_row(
            "SELECT id FROM projects WHERE path=?1",
            [path.as_ref()],
            |row| row.get(0),
        )
        .map_err(|error| format!("read project {path}: {error}"))
}

pub(super) fn target_for_session(
    client_key: Option<&str>,
    locator: Option<&str>,
) -> rusqlite::Result<String> {
    if let Some(locator) = locator {
        Ok(crate::sessions::session_target(
            &crate::sessions::normalize_session_path(Path::new(locator)),
        ))
    } else if let Some(key) = client_key {
        Ok(crate::sessions::draft_target(key))
    } else {
        Err(rusqlite::Error::InvalidQuery)
    }
}

fn target_locator(target: &str, session_path: Option<&Path>) -> Option<PathBuf> {
    session_path
        .map(PathBuf::from)
        .or_else(|| {
            crate::sessions::session_path(target)
                .filter(|path| !path.as_os_str().is_empty())
                .map(PathBuf::from)
        })
        .map(|path| crate::sessions::normalize_session_path(&path))
}

pub(super) fn create_target_session(
    tx: &Transaction<'_>,
    submission: &crate::PromptSubmission<'_>,
) -> Result<i64, String> {
    let target = submission.target;
    let client_key = crate::sessions::draft_id(target).filter(|key| !key.is_empty());
    let locator = target_locator(target, submission.session);
    if client_key.is_none() && locator.is_none() {
        return Err(format!("invalid session target: {target}"));
    }
    let now = u64_to_i64(now_ms());
    let project_id = ensure_project(tx, submission.project, now)?;
    tx.execute(
        "INSERT INTO sessions(project_id,harness,locator,client_key,modified_ms,created_ms,submitted,profile_id,title)
         VALUES(?1,?2,?3,?4,?5,?5,?6,?7,COALESCE(?8,''))",
        params![
            project_id,
            submission.harness.as_str(),
            locator.as_ref().map(|path| path.to_string_lossy()),
            client_key,
            now,
            client_key.is_some(),
            client_key.and(submission.profile_id),
            client_key.and(submission.provisional_title),
        ],
    )
    .map_err(|error| format!("create prompt session: {error}"))?;
    Ok(tx.last_insert_rowid())
}

impl StateStore {
    pub(super) fn session_id_for_target(
        &self,
        target: &str,
        session_path: Option<&Path>,
        harness: Option<Backend>,
    ) -> Result<Option<i64>, String> {
        if let Some(key) = crate::sessions::draft_id(target) {
            let id = self
                .connection
                .query_row(
                    "SELECT id FROM sessions WHERE client_key=?1 AND (?2 IS NULL OR harness=?2)",
                    params![key, harness.map(Backend::as_str)],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| format!("resolve draft {key}: {error}"))?;
            if id.is_some() {
                return Ok(id);
            }
        }
        let locator = target_locator(target, session_path);
        let Some(locator) = locator else {
            return Ok(None);
        };
        let mut statement = self
            .connection
            .prepare(
                "SELECT id FROM sessions WHERE locator=?1 AND (?2 IS NULL OR harness=?2) LIMIT 2",
            )
            .map_err(|error| format!("resolve session: {error}"))?;
        let ids = statement
            .query_map(
                params![locator.to_string_lossy(), harness.map(Backend::as_str)],
                |row| row.get(0),
            )
            .map_err(|error| format!("resolve session: {error}"))?
            .collect::<rusqlite::Result<Vec<i64>>>()
            .map_err(|error| format!("resolve session: {error}"))?;
        let ids = if ids.is_empty() {
            legacy_session_ids_for_locator(&self.connection, &locator, harness, None)?
        } else {
            ids
        };
        match ids.as_slice() {
            [] => Ok(None),
            [id] => Ok(Some(*id)),
            _ => Err(format!(
                "session locator is ambiguous across harnesses: {}",
                locator.display()
            )),
        }
    }
}

fn legacy_session_ids_for_locator(
    connection: &Connection,
    locator: &Path,
    harness: Option<Backend>,
    project: Option<&Path>,
) -> Result<Vec<i64>, String> {
    let mut statement = connection
        .prepare(
            "SELECT s.id, s.locator, p.path FROM sessions s
              JOIN projects p ON p.id=s.project_id
             WHERE s.locator IS NOT NULL AND (?1 IS NULL OR s.harness=?1)",
        )
        .map_err(|error| format!("prepare legacy session lookup: {error}"))?;
    statement
        .query_map([harness.map(Backend::as_str)], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|error| format!("query legacy session lookup: {error}"))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| format!("decode legacy session lookup: {error}"))
        .map(|rows| {
            rows.into_iter()
                .filter_map(|(id, candidate, candidate_project)| {
                    let locator_matches =
                        crate::sessions::normalize_session_path(Path::new(&candidate)) == locator;
                    let project_matches = project.is_none_or(|project| {
                        crate::sessions::normalize_session_path(Path::new(&candidate_project))
                            == crate::sessions::normalize_session_path(project)
                    });
                    (locator_matches && project_matches).then_some(id)
                })
                .collect()
        })
}

pub(super) fn legacy_session_id_for_locator(
    transaction: &Transaction<'_>,
    harness: Backend,
    locator: &Path,
    project: &Path,
) -> Result<Option<i64>, String> {
    let ids = legacy_session_ids_for_locator(transaction, locator, Some(harness), Some(project))?;
    match ids.as_slice() {
        [] => Ok(None),
        [id] => Ok(Some(*id)),
        _ => Err(format!(
            "legacy session locator is ambiguous for {harness}: {}",
            locator.display()
        )),
    }
}

#[cfg(test)]
#[path = "identity_tests.rs"]
mod tests;
