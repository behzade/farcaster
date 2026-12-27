use super::*;

impl StateStore {
    pub fn session_profile_id(&self, session: &Path) -> Result<Option<String>, String> {
        let locator = crate::sessions::normalize_session_path(session);
        super::identity::resolve_session_profile(&self.connection, &locator, None)
    }

    pub fn session_profile_for_backend(
        &self,
        session: &Path,
        harness: Option<Backend>,
    ) -> Result<Option<String>, String> {
        super::identity::resolve_harness_profile(
            &self.connection,
            &crate::sessions::normalize_session_path(session),
            harness.map(|h| h.as_str()),
            None,
        )
    }

    pub fn session_access_mode(
        &self,
        session: &Path,
    ) -> Result<Option<crate::agents::HarnessAccessMode>, String> {
        self.session_access_mode_for_backend(session, None)
    }

    pub fn session_access_mode_for_backend(
        &self,
        session: &Path,
        harness: Option<Backend>,
    ) -> Result<Option<crate::agents::HarnessAccessMode>, String> {
        let locator = crate::sessions::normalize_session_path(session);
        let value = self
            .connection
            .query_row(
                "SELECT access_mode FROM sessions WHERE locator=?1 AND (?2 IS NULL OR harness=?2)",
                params![locator.to_string_lossy(), harness.map(|h| h.as_str())],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(|error| format!("read session access mode: {error}"))?
            .flatten();
        value
            .map(|value| match value.as_str() {
                "sandboxed" => Ok(crate::agents::HarnessAccessMode::Sandboxed),
                "auto" => Ok(crate::agents::HarnessAccessMode::Auto),
                "full" => Ok(crate::agents::HarnessAccessMode::Full),
                _ => Err(format!("session has invalid access mode: {value}")),
            })
            .transpose()
    }

    pub fn set_session_access_mode(
        &self,
        session: &Path,
        mode: crate::agents::HarnessAccessMode,
    ) -> Result<(), String> {
        self.set_session_access_mode_for_backend(session, None, mode)
    }

    pub fn set_session_access_mode_for_backend(
        &self,
        session: &Path,
        harness: Option<Backend>,
        mode: crate::agents::HarnessAccessMode,
    ) -> Result<(), String> {
        let locator = crate::sessions::normalize_session_path(session);
        let mode = match mode {
            crate::agents::HarnessAccessMode::Sandboxed => "sandboxed",
            crate::agents::HarnessAccessMode::Auto => "auto",
            crate::agents::HarnessAccessMode::Full => "full",
        };
        let changed = self
            .connection
            .execute(
                "UPDATE sessions SET access_mode=?2 WHERE locator=?1 AND (?3 IS NULL OR harness=?3)",
                params![locator.to_string_lossy(), mode, harness.map(|h| h.as_str())],
            )
            .map_err(|error| format!("save session access mode: {error}"))?;
        if changed == 1 {
            Ok(())
        } else {
            Err(format!(
                "cannot save access mode for missing session: {}",
                locator.display()
            ))
        }
    }

    pub fn cached_sessions(&self, query: &str) -> Result<Vec<SessionSummary>, String> {
        Ok(crate::sessions::filter_session_tree(
            Self::read_cached_sessions(&self.connection, None)?,
            query,
        ))
    }

    pub fn cached_session(&self, app_session_id: i64) -> Result<Option<SessionSummary>, String> {
        Ok(Self::read_cached_sessions(&self.connection, Some(app_session_id))?.pop())
    }

    pub(super) fn read_cached_sessions(
        connection: &Connection,
        id: Option<i64>,
    ) -> Result<Vec<SessionSummary>, String> {
        let mut statement = connection
            .prepare(&format!(
                "SELECT s.id, s.locator, p.path, s.title, s.first_user_message, s.timestamp,
                        COALESCE(parent.backend_id, parent.locator, s.parent_backend_id),
                        s.modified_ms, s.message_count, s.input_tokens,
                        s.output_tokens, s.cache_read_tokens, s.cache_write_tokens,
                        s.total_tokens, s.cost_micros, s.search_text,
                        s.archived_at IS NOT NULL, s.harness,
                        m.provider, m.model, m.effort, COALESCE(s.backend_id, s.locator),
                        parent.harness, s.parent_id, s.created_ms, s.profile_id,
                        s.forked_from_backend_id, f.routing_json, s.client_key,
                        EXISTS (SELECT 1 FROM transcript_documents d WHERE d.session_id=s.id)
                   FROM sessions s
                   JOIN projects p ON p.id = s.project_id
                   LEFT JOIN sessions parent ON parent.id = s.parent_id
                   LEFT JOIN session_models m ON m.session_id = s.id
                   LEFT JOIN worker_families f ON f.child_id = s.id
                        AND parent.id IS NOT NULL AND p.deleted_at IS NULL
                  WHERE s.locator IS NOT NULL AND {}
                  ORDER BY s.modified_ms DESC, s.timestamp DESC",
                if id.is_some() {
                    "s.id=?1"
                } else {
                    "?1 IS NULL"
                }
            ))
            .map_err(|error| format!("prepare cached sessions: {error}"))?;
        let mut paths = CatalogPaths::default();
        let rows = statement
            .query_map([id], |row| {
                let harness = row.get::<_, String>(17)?;
                if harness.parse::<Backend>().is_err() {
                    return Ok(None);
                }
                row_to_session(row, &mut paths).map(Some)
            })
            .map_err(|error| format!("query cached sessions: {error}"))?;
        let sessions = rows
            .map(|row| row.map_err(|error| format!("decode cached session: {error}")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(sessions.into_iter().flatten().collect())
    }

    pub fn update_session_metadata(
        &mut self,
        update: &crate::agents::SessionMetadata,
    ) -> Result<SessionSummary, String> {
        let path = crate::sessions::normalize_session_path(&update.path);
        // Profile resolution reads before the first write. Reserve the writer now
        // so SQLite can wait for another writer without upgrading a stale snapshot.
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| error.to_string())?;
        let profile_id = super::identity::resolve_harness_profile(
            &tx,
            &path,
            Some(update.harness.as_str()),
            update.profile_id.as_deref(),
        )?;
        let now = u64_to_i64(now_ms());
        let access_mode = update.access_mode.map(|mode| match mode {
            crate::agents::HarnessAccessMode::Sandboxed => "sandboxed",
            crate::agents::HarnessAccessMode::Auto => "auto",
            crate::agents::HarnessAccessMode::Full => "full",
        });
        let project = ensure_project(&tx, &update.project, now)?;
        let mut statement = tx
            .prepare(
                "SELECT id, locator IS ?4 AND profile_id IS ?5 AND backend_id IS ?3 FROM sessions
                  WHERE harness=?1 AND project_id=?2
                    AND (locator=?4 OR (profile_id IS ?5 AND backend_id=?3))
                  ORDER BY backend_id=?3 DESC, locator=?4 DESC, id",
            )
            .map_err(|error| error.to_string())?;
        let mut candidates = statement
            .query_map(
                params![
                    update.harness.as_str(),
                    project,
                    update.id,
                    path.to_string_lossy(),
                    profile_id,
                ],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, bool>(1)?)),
            )
            .map_err(|error| error.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| error.to_string())?;
        drop(statement);
        if !candidates.iter().any(|(_, exact)| *exact)
            && let Some(legacy) = super::identity::legacy_session_id_for_locator(
                &tx,
                update.harness,
                &path,
                &update.project,
            )?
            && !candidates.iter().any(|(id, _)| *id == legacy)
        {
            candidates.push((legacy, false));
        }
        let existing = candidates.first().map(|(id, _)| *id);
        if let Some(keep) = existing {
            for (other, _) in candidates.into_iter().skip(1) {
                super::identity::merge_session(&tx, keep, other)?;
            }
        }
        let id = if let Some(id) = existing {
            id
        } else {
            tx.execute(
                "INSERT INTO sessions(project_id,harness,locator,backend_id,profile_id,modified_ms,created_ms)
                 VALUES(?1,?2,?3,?4,?6,?5,?5)",
                params![
                    project,
                    update.harness.as_str(),
                    path.to_string_lossy(),
                    update.id,
                    now,
                    profile_id,
                ],
            )
            .map_err(|error| error.to_string())?;
            tx.last_insert_rowid()
        };
        tx.execute(
            "UPDATE sessions SET project_id=?2, locator=?3, backend_id=?4, profile_id=?12,
               search_text=CASE WHEN ?5 IS NOT NULL AND ?5 != title
                   THEN search_text || ' ' || LOWER(?5) ELSE search_text END,
               title=COALESCE(?5,NULLIF(title,''),?6,''),
               first_user_message=CASE WHEN first_user_message='' THEN COALESCE(?6,'') ELSE first_user_message END,
               forked_from_backend_id=COALESCE(?13,forked_from_backend_id),
               parent_backend_id=COALESCE(?7,parent_backend_id),
               parent_id=CASE WHEN forked_from_backend_id IS NULL
                 OR EXISTS(SELECT 1 FROM worker_families WHERE child_id=?1)
                 THEN COALESCE(parent_id,(SELECT id FROM sessions
                   WHERE harness=?8 AND project_id=?2 AND profile_id IS ?12 AND backend_id=?7 LIMIT 1))
                 ELSE parent_id END,
                message_count=COALESCE(?9,message_count), modified_ms=?10,
                access_mode=COALESCE(?11,access_mode)
              WHERE id=?1",
            params![id, project, path.to_string_lossy(), update.id, update.title,
                update.first_user_message, update.parent_session, update.harness.as_str(),
                update.message_count.map(|n| n as i64), now, access_mode, profile_id, update.forked_from],
        ).map_err(|error| format!("update live session metadata: {error}"))?;
        super::identity::clear_fork_parent(&tx, id)?;
        tx.execute(
            "UPDATE sessions SET search_text=LOWER(title || ' ' || first_user_message)
             WHERE id=?1 AND search_text=''",
            [id],
        )
        .map_err(|error| error.to_string())?;
        if let Some((provider, model)) = &update.model {
            tx.execute(
                "INSERT INTO session_models(session_id,provider,model,effort,service_tier) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(session_id) DO UPDATE SET provider=excluded.provider,model=excluded.model,effort=excluded.effort,service_tier=excluded.service_tier",
                params![id, provider, model, update.thinking_level, update.service_tier],
            ).map_err(|error| error.to_string())?;
        }
        if let Some(usage) = update.usage {
            tx.execute(
                "UPDATE sessions SET input_tokens=?2,output_tokens=?3,cache_read_tokens=?4,
                 cache_write_tokens=?5,total_tokens=?6,cost_micros=MAX(cost_micros,?7) WHERE id=?1",
                params![
                    id,
                    usage.input,
                    usage.output,
                    usage.cache_read,
                    usage.cache_write,
                    usage.total,
                    usage.cost_micros
                ],
            )
            .map_err(|error| error.to_string())?;
        }
        let mut session = Self::read_cached_sessions(&tx, Some(id))?
            .into_iter()
            .next()
            .ok_or("Updated session is missing")?;
        tx.commit().map_err(|error| error.to_string())?;
        session.is_running = update.is_running;
        Ok(session)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn replace_sessions(&mut self, sessions: &[SessionSummary]) -> Result<(), String> {
        self.index_sessions(sessions, true)
    }

    pub fn index_sessions(
        &mut self,
        sessions: &[SessionSummary],
        prune_missing: bool,
    ) -> Result<(), String> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("start session index update: {error}"))?;
        let known = sessions
            .iter()
            .map(|session| {
                (
                    session.harness,
                    crate::sessions::normalize_session_path(&session.path)
                        .to_string_lossy()
                        .into_owned(),
                )
            })
            .collect::<HashSet<_>>();
        let legacy_locators = legacy_session_locator_index(&transaction)?;
        for session in sessions {
            upsert_bound_session(&transaction, session, &legacy_locators)?;
        }
        transaction
            .execute_batch(
                "UPDATE sessions AS child SET parent_id=COALESCE(child.parent_id,
               (SELECT parent.id FROM sessions parent
                 WHERE parent.harness=child.harness AND parent.project_id=child.project_id
                   AND parent.profile_id IS child.profile_id
                   AND (parent.backend_id=child.parent_backend_id
                        OR parent.locator=child.parent_backend_id)
                   AND parent.id != child.id LIMIT 1))
             WHERE child.parent_backend_id IS NOT NULL;",
            )
            .map_err(|error| format!("resolve session parents: {error}"))?;
        if prune_missing {
            let candidates = transaction
                .prepare(
                    "SELECT id, harness, locator FROM sessions s
                      WHERE locator IS NOT NULL AND client_key IS NULL AND archived_at IS NULL
                        AND NOT EXISTS(SELECT 1 FROM composer_sessions WHERE session_id=s.id)
                        AND NOT EXISTS(SELECT 1 FROM outbox WHERE session_id=s.id)
                        AND NOT EXISTS(SELECT 1 FROM session_events WHERE session_id=s.id)
                        AND NOT EXISTS(SELECT 1 FROM session_ops WHERE session_id=s.id)
                        AND NOT EXISTS(SELECT 1 FROM sessions child WHERE child.parent_id=s.id)
                        AND NOT EXISTS(SELECT 1 FROM worker_families WHERE child_id=s.id)",
                )
                .map_err(|error| format!("read indexed locators: {error}"))?
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(|error| format!("query indexed locators: {error}"))?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|error| format!("decode indexed locators: {error}"))?;
            for (id, harness, locator) in candidates {
                if known.contains(&(harness.parse()?, locator)) {
                    continue;
                }
                transaction
                    .execute("DELETE FROM sessions WHERE id=?1", [id])
                    .map_err(|error| format!("remove stale session: {error}"))?;
            }
        }
        transaction
            .commit()
            .map_err(|error| format!("commit session index: {error}"))
    }

    pub fn has_queued_prompts_for(&self, paths: &[PathBuf]) -> Result<bool, String> {
        let mut missing = HashSet::new();
        for path in paths {
            let locator = crate::sessions::normalize_session_path(path);
            let queued = self
                .connection
                .query_row(
                    "SELECT EXISTS(
                       SELECT 1 FROM outbox o
                       JOIN sessions s ON s.id = o.session_id
                      WHERE s.locator=?1 AND o.state='pending'
                     )",
                    [locator.to_string_lossy()],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(|error| format!("check queued prompts for {}: {error}", path.display()))?;
            if queued {
                return Ok(true);
            }
            missing.insert(locator);
        }
        if missing.is_empty() {
            return Ok(false);
        }
        let mut statement = self
            .connection
            .prepare(
                "SELECT s.locator FROM outbox o
                   JOIN sessions s ON s.id=o.session_id
                  WHERE o.state='pending' AND s.locator IS NOT NULL",
            )
            .map_err(|error| format!("prepare legacy queued locator index: {error}"))?;
        let locators = statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| format!("query legacy queued locator index: {error}"))?;
        for locator in locators {
            let locator =
                locator.map_err(|error| format!("decode legacy queued locator: {error}"))?;
            if missing.contains(&crate::sessions::normalize_session_path(Path::new(
                &locator,
            ))) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn relocate_session_paths(
        &mut self,
        paths: &[(PathBuf, PathBuf)],
        target_project: &Path,
    ) -> Result<(), String> {
        self.relocate_session_paths_with_ids(paths, &[], target_project)
    }

    pub fn relocate_session_paths_with_ids(
        &mut self,
        paths: &[(PathBuf, PathBuf)],
        ids: &[(String, String)],
        target_project: &Path,
    ) -> Result<(), String> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("start session path relocation: {error}"))?;
        let project_id = ensure_project(&transaction, target_project, u64_to_i64(now_ms()))?;
        let mut missing = Vec::new();
        for (source, target) in paths {
            let source_text = crate::sessions::normalize_session_path(source);
            let target_text = crate::sessions::normalize_session_path(target);
            let updated = transaction
                .execute(
                    "UPDATE sessions SET locator=?2, project_id=?3 WHERE locator=?1",
                    params![
                        source_text.to_string_lossy(),
                        target_text.to_string_lossy(),
                        project_id
                    ],
                )
                .map_err(|error| {
                    format!(
                        "relocate session state {} to {}: {error}",
                        source.display(),
                        target.display()
                    )
                })?;
            if updated == 0 {
                missing.push((source_text, target_text));
            }
        }
        if !missing.is_empty() {
            let legacy_locators = legacy_session_locator_index(&transaction)?;
            for (source, target) in missing {
                let Some(id) = legacy_session_id_from_index(&legacy_locators, &source, None, None)?
                else {
                    continue;
                };
                transaction
                    .execute(
                        "UPDATE sessions SET locator=?2, project_id=?3 WHERE id=?1",
                        params![id, target.to_string_lossy(), project_id],
                    )
                    .map_err(|error| {
                        format!(
                            "relocate legacy session state {} to {}: {error}",
                            source.display(),
                            target.display()
                        )
                    })?;
            }
        }
        for (source_id, target_id) in ids {
            if source_id == target_id {
                continue;
            }
            transaction
                .execute(
                    "UPDATE sessions SET backend_id=?2 WHERE backend_id=?1 AND project_id=?3",
                    params![source_id, target_id, project_id],
                )
                .map_err(|error| {
                    format!("relocate session backend id {source_id} to {target_id}: {error}")
                })?;
            transaction
                .execute(
                    "UPDATE sessions SET parent_backend_id=?2 WHERE parent_backend_id=?1 AND project_id=?3",
                    params![source_id, target_id, project_id],
                )
                .map_err(|error| {
                    format!(
                        "relocate session parent backend id {source_id} to {target_id}: {error}"
                    )
                })?;
            transaction
                .execute(
                    "UPDATE sessions SET forked_from_backend_id=?2 WHERE forked_from_backend_id=?1 AND project_id=?3",
                    params![source_id, target_id, project_id],
                )
                .map_err(|error| {
                    format!(
                        "relocate session fork source id {source_id} to {target_id}: {error}"
                    )
                })?;
        }
        transaction
            .commit()
            .map_err(|error| format!("commit session path relocation: {error}"))
    }

    pub fn delete_session_state(&mut self, paths: &[PathBuf]) -> Result<(), String> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("start session state deletion: {error}"))?;
        let mut ids = Vec::new();
        let mut missing = Vec::new();
        for path in paths {
            let locator = crate::sessions::normalize_session_path(path);
            let matched = transaction
                .prepare("SELECT id FROM sessions WHERE locator=?1")
                .and_then(|mut statement| {
                    statement
                        .query_map([locator.to_string_lossy()], |row| row.get::<_, i64>(0))?
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .map_err(|error| format!("find saved state for {}: {error}", path.display()))?;
            if matched.is_empty() {
                missing.push(locator);
            }
            ids.extend(matched);
        }
        if !missing.is_empty() {
            let legacy_locators = legacy_session_locator_index(&transaction)?;
            for locator in missing {
                if let Some(id) =
                    legacy_session_id_from_index(&legacy_locators, &locator, None, None)?
                {
                    ids.push(id);
                }
            }
        }
        ids.sort_unstable();
        ids.dedup();
        super::workgraph_identity::delete(&transaction, &ids)?;
        let mut checkouts = std::collections::BTreeSet::new();
        for id in ids {
            let tree: Option<String> = transaction.query_row(
                "SELECT p.path FROM sessions s JOIN projects p ON p.id=s.project_id JOIN managed_worktrees w
                 ON p.path=w.path OR substr(p.path,1,length(w.path)+1)=w.path||'/' WHERE s.id=?1
                 ORDER BY length(w.path) DESC LIMIT 1", [id], |r| r.get(0))
                .optional().map_err(|error| error.to_string())?;
            checkouts.extend(tree);
            transaction
                .execute("DELETE FROM sessions WHERE id=?1", [id])
                .map_err(|error| format!("delete saved state for session {id}: {error}"))?;
        }
        transaction
            .commit()
            .map_err(|error| format!("commit session state deletion: {error}"))?;
        for path in checkouts {
            if let Err(error) = self.release_unused_worktree(Path::new(&path)) {
                log::warn!("Retained checkout after session deletion: {error}");
            }
        }
        Ok(())
    }

    pub fn set_session_archived(&self, path: &Path, archived: bool) -> Result<(), String> {
        self.archive_sessions_at_path(path, archived).map(|_| ())
    }

    pub fn contains_project_sessions(
        &self,
        project: &Path,
        rows: &[&SessionSummary],
    ) -> Result<bool, String> {
        let transaction = self
            .connection
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        let mut statement = transaction
            .prepare_cached(
                "SELECT p.path,s.locator,s.harness,s.profile_id,s.backend_id
             FROM sessions s JOIN projects p ON p.id=s.project_id
             WHERE s.id=?1 AND s.locator IS NOT NULL",
            )
            .map_err(|error| error.to_string())?;
        for row in rows.iter().filter(|row| row.app_session_id > 0) {
            let stored = statement
                .query_row([row.app_session_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, Option<String>>(4)?,
                    ))
                })
                .optional()
                .map_err(|error| error.to_string())?;
            let Some((stored_project, locator, harness, profile, native)) = stored else {
                return Ok(false);
            };
            let matches_path = |stored: &str, path: &Path| {
                Path::new(stored) == path
                    || sessions::normalize_session_path(Path::new(stored)) == path
            };
            if !matches_path(&stored_project, project)
                || !matches_path(&locator, &row.path)
                || harness != row.harness.as_str()
                || profile != row.profile_id
                || native.is_some_and(|id| id != row.id && row.id != locator)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub fn archive_sessions_at_path(
        &self,
        path: &Path,
        archived: bool,
    ) -> Result<Vec<SessionSummary>, String> {
        self.archive_matching_sessions(path, None, archived)
    }

    pub fn archive_matching_sessions(
        &self,
        path: &Path,
        target: Option<&sessions::SessionTarget>,
        archived: bool,
    ) -> Result<Vec<SessionSummary>, String> {
        let locator = crate::sessions::normalize_session_path(path);
        let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)
            .map_err(|error| format!("start session archive intent: {error}"))?;
        let mut ids = tx
            .prepare("SELECT id FROM sessions WHERE locator=?1 AND (?2 IS NULL OR harness=?2)")
            .and_then(|mut statement| {
                statement
                    .query_map(
                        params![
                            locator.to_string_lossy(),
                            target.map(|t| t.harness.as_str())
                        ],
                        |row| row.get::<_, i64>(0),
                    )?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|error| format!("find session to archive {}: {error}", path.display()))?;
        if ids.is_empty() {
            let legacy_locators = legacy_session_locator_index(&tx)?;
            let Some(id) = legacy_session_id_from_index(
                &legacy_locators,
                &locator,
                target.map(|t| t.harness),
                None,
            )?
            else {
                return Ok(Vec::new());
            };
            tx.execute(
                "UPDATE sessions SET locator=?2 WHERE id=?1",
                params![id, locator.to_string_lossy()],
            )
            .map_err(|error| {
                format!("update legacy archived locator {}: {error}", path.display())
            })?;
            ids.push(id);
        }
        let mut rows = Vec::new();
        for &id in &ids {
            if let Some(target) = target {
                let native_id: Option<String> = tx
                    .query_row("SELECT backend_id FROM sessions WHERE id=?1", [id], |row| {
                        row.get(0)
                    })
                    .map_err(|e| e.to_string())?;
                if native_id
                    .as_deref()
                    .is_some_and(|id| id != target.id && target.id != target.path.to_string_lossy())
                {
                    return Err("The session identity changed before archiving".into());
                }
            }
            super::session_state::apply_archive_intent(&tx, id, archived)?;
            rows.extend(Self::read_cached_sessions(&tx, Some(id))?);
        }
        tx.commit()
            .map_err(|error| format!("commit session archive intent: {error}"))?;
        if archived {
            self.retire_archived_worktrees(&ids);
        }
        Ok(rows)
    }
}

fn upsert_bound_session(
    transaction: &Transaction<'_>,
    session: &SessionSummary,
    legacy_locators: &LegacyLocatorIndex,
) -> Result<(), String> {
    let locator = crate::sessions::normalize_session_path(&session.path);
    let profile_id = super::identity::resolve_harness_profile(
        transaction,
        &locator,
        Some(session.harness.as_str()),
        session.profile_id.as_deref(),
    )?;
    let locator_text = locator.to_string_lossy();
    let project_id = ensure_project(
        transaction,
        &session.project,
        u64_to_i64(system_time_ms(session.modified)),
    )?;
    let archived = session
        .archived
        .then_some(system_time_ms(session.modified))
        .map(u64_to_i64);
    let existing = transaction
        .query_row(
            "SELECT id FROM sessions WHERE harness=?1 AND
               (locator=?2 OR (profile_id IS ?5 AND backend_id=?3 AND project_id=?4))
             ORDER BY locator=?2 DESC LIMIT 1",
            params![
                session.harness.as_str(),
                locator_text.as_ref(),
                session.id,
                project_id,
                profile_id,
            ],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map_err(|error| format!("find session {}: {error}", session.path.display()))?;
    let existing = if existing.is_some() {
        existing
    } else {
        legacy_session_id_from_index(
            legacy_locators,
            &locator,
            Some(session.harness),
            Some(project_id),
        )?
    };
    let existing = existing.or_else(|| {
        (session.app_session_id > 0)
            .then_some(session.app_session_id)
            .and_then(|id| {
                transaction
                    .query_row(
                        "SELECT id FROM sessions WHERE id=?1 AND profile_id IS ?2",
                        params![id, profile_id],
                        |row| row.get::<_, i64>(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
            })
    });
    let id = if let Some(id) = existing {
        transaction
            .execute(
                "UPDATE sessions SET
                   project_id=?2, harness=?3, locator=?4, backend_id=?5, profile_id=?19, title=?6,
                   first_user_message=?7, search_text=?8, timestamp=?9, modified_ms=?10,
                   archived_at=CASE WHEN EXISTS(
                     SELECT 1 FROM session_events WHERE session_id=?1
                       AND json_extract(body,'$.type')='session_archive_intent'
                   ) THEN archived_at ELSE COALESCE(archived_at, ?11) END, message_count=?12,
                   input_tokens=?13, output_tokens=?14, cache_read_tokens=?15,
                   cache_write_tokens=?16, total_tokens=?17, cost_micros=?18
                 WHERE id=?1",
                params![
                    id,
                    project_id,
                    session.harness.as_str(),
                    locator_text.as_ref(),
                    session.id,
                    session.title,
                    session.first_user_message,
                    session.search_text(),
                    session.timestamp,
                    u64_to_i64(system_time_ms(session.modified)),
                    archived,
                    usize_to_u64(session.message_count),
                    session.usage.input,
                    session.usage.output,
                    session.usage.cache_read,
                    session.usage.cache_write,
                    session.usage.total,
                    session.usage.cost_micros,
                    profile_id,
                ],
            )
            .map_err(|error| format!("update session {}: {error}", session.path.display()))?;
        id
    } else {
        transaction
            .execute(
                "INSERT INTO sessions(
                   project_id, harness, locator, backend_id, title, first_user_message,
                   search_text, timestamp, modified_ms, archived_at, record_coverage,
                   message_count, input_tokens, output_tokens, cache_read_tokens,
                   cache_write_tokens, total_tokens, cost_micros, created_ms, profile_id
                 ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'unloaded', ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?9, ?18)",
                params![
                    project_id,
                    session.harness.as_str(),
                    locator_text.as_ref(),
                    session.id,
                    session.title,
                    session.first_user_message,
                    session.search_text(),
                    session.timestamp,
                    u64_to_i64(system_time_ms(session.modified)),
                    archived,
                    usize_to_u64(session.message_count),
                    session.usage.input,
                    session.usage.output,
                    session.usage.cache_read,
                    session.usage.cache_write,
                    session.usage.total,
                    session.usage.cost_micros,
                    profile_id,
                ],
            )
            .map_err(|error| format!("insert session {}: {error}", session.path.display()))?;
        transaction.last_insert_rowid()
    };
    transaction
        .execute(
            "UPDATE sessions SET backend_id=?2, parent_backend_id=?3,
               forked_from_backend_id=COALESCE(?4,forked_from_backend_id) WHERE id=?1",
            params![id, session.id, session.parent_session, session.forked_from],
        )
        .map_err(|error| format!("save backend session identity: {error}"))?;
    super::identity::clear_fork_parent(transaction, id)?;
    if let Some((provider, model)) = &session.model {
        transaction
            .execute(
                "INSERT INTO session_models(session_id, provider, model, effort)
                 VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id) DO UPDATE SET
                   provider=excluded.provider, model=excluded.model, effort=excluded.effort",
                params![id, provider, model, session.thinking_level],
            )
            .map_err(|error| format!("save session model {}: {error}", session.path.display()))?;
    }
    Ok(())
}

type LegacyLocatorIndex = BTreeMap<PathBuf, BTreeMap<(String, i64), Vec<i64>>>;

fn legacy_session_locator_index(connection: &Connection) -> Result<LegacyLocatorIndex, String> {
    let mut statement = connection
        .prepare("SELECT id, harness, project_id, locator FROM sessions WHERE locator IS NOT NULL")
        .map_err(|error| format!("prepare legacy locator index: {error}"))?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
        .map_err(|error| format!("query legacy locator index: {error}"))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| format!("decode legacy locator index: {error}"))?;
    let mut index = BTreeMap::new();
    for (id, harness, project_id, locator) in rows {
        index
            .entry(crate::sessions::normalize_session_path(Path::new(&locator)))
            .or_insert_with(BTreeMap::new)
            .entry((harness, project_id))
            .or_insert_with(Vec::new)
            .push(id);
    }
    Ok(index)
}

fn legacy_session_id_from_index(
    index: &LegacyLocatorIndex,
    locator: &Path,
    harness: Option<Backend>,
    project_id: Option<i64>,
) -> Result<Option<i64>, String> {
    let Some(harnesses) = index.get(locator) else {
        return Ok(None);
    };
    legacy_session_id(
        harnesses
            .iter()
            .filter(|((candidate_harness, candidate_project), _)| {
                harness.is_none_or(|harness| harness.as_str() == candidate_harness)
                    && project_id.is_none_or(|project_id| project_id == *candidate_project)
            })
            .flat_map(|(_, ids)| ids.iter().copied()),
        locator,
        harness,
    )
}

fn legacy_session_id(
    mut ids: impl Iterator<Item = i64>,
    locator: &Path,
    harness: Option<Backend>,
) -> Result<Option<i64>, String> {
    let Some(id) = ids.next() else {
        return Ok(None);
    };
    if ids.next().is_none() {
        return Ok(Some(id));
    }
    Err(format!(
        "legacy session locator is ambiguous{}: {}",
        harness
            .map(|harness| format!(" for {harness}"))
            .unwrap_or_default(),
        locator.display()
    ))
}

// A catalog read can contain thousands of locators under the same few
// directories. Resolve those directories once per query, never across queries.
#[derive(Default)]
struct CatalogPaths {
    directories: std::collections::HashMap<PathBuf, PathBuf>,
}

impl CatalogPaths {
    fn directory(&mut self, path: &Path) -> &Path {
        self.directories
            .entry(path.to_path_buf())
            .or_insert_with_key(|path| crate::sessions::normalize_session_path(path))
    }

    fn locator(&mut self, path: &Path) -> PathBuf {
        // A missing file can't itself be a resolvable symlink. Its parent
        // still may contain symlinks or '..' and must be resolved normally.
        if path.is_absolute()
            && let (Some(parent), Some(file)) = (path.parent(), path.file_name())
            && matches!(path.try_exists(), Ok(false))
        {
            return self.directory(parent).join(file);
        }
        crate::sessions::normalize_session_path(path)
    }
}

fn row_to_session(
    row: &rusqlite::Row<'_>,
    paths: &mut CatalogPaths,
) -> rusqlite::Result<SessionSummary> {
    let id = row.get::<_, i64>(0)?;
    let locator = row.get::<_, String>(1)?;
    let project = row.get::<_, String>(2)?;
    let provider = row.get::<_, Option<String>>(18)?;
    let model = row.get::<_, Option<String>>(19)?;
    let effort = row.get::<_, Option<String>>(20)?;
    let mut session = SessionSummary::from_cached_for_harness(
        row.get(21)?,
        super::backend::get(row, 17)?,
        paths.locator(Path::new(&locator)),
        paths.directory(Path::new(&project)).to_path_buf(),
        row.get(3)?,
        row.get(4)?,
        row.get::<_, Option<String>>(5)?.unwrap_or_default(),
        None,
        UNIX_EPOCH + std::time::Duration::from_millis(row.get::<_, u64>(7)?),
        row.get::<_, u64>(8)?.try_into().unwrap_or(usize::MAX),
        UsageSummary {
            input: row.get(9)?,
            output: row.get(10)?,
            cache_read: row.get(11)?,
            cache_write: row.get(12)?,
            total: row.get(13)?,
            cost_micros: row.get(14)?,
        },
        row.get(16)?,
        false,
        row.get(15)?,
    )
    .with_app_session_id(id);
    session.draft_id = row.get(28)?;
    session.has_local_transcript = row.get(29)?;
    session.profile_id = row.get(25)?;
    session.forked_from = row.get(26)?;
    session.worker_profile = row
        .get::<_, Option<String>>(27)?
        .and_then(|json| serde_json::from_str::<crate::agents::WorkerRouting>(&json).ok())
        .map(|routing| routing.assignment.profile);
    session.created_at = session
        .created_at
        .or(UNIX_EPOCH.checked_add(Duration::from_millis(row.get::<_, u64>(24)?)));
    session.parent_session = row.get(6)?;
    session.parent_app_session_id = row.get(23)?;
    session.parent_harness = match row.get::<_, Option<String>>(22)? {
        Some(harness) => harness.parse().ok(),
        None => session.parent_session.as_ref().map(|_| session.harness),
    };
    if let (Some(provider), Some(model)) = (provider, model) {
        session.model = Some((provider, model));
        session.thinking_level = effort;
    }
    Ok(session)
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "session_family_tests.rs"]
mod family_tests;
