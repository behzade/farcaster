use super::*;
use std::path::Path;

impl Supervisor {
    fn forget_actor_state(&mut self, key: &str) {
        self.latest.remove(key);
        self.last_touch.remove(key);
        self.pending_extensions.remove(key);
        self.retain_dialogs(key, |_| false);
        self.interacted.remove(key);
        self.published_statuses.remove(key);
    }

    fn stop_session_family_work(
        &mut self,
        path: &Path,
        key: Option<&sessions::SessionKey>,
        archive: bool,
    ) -> Result<(), String> {
        let requested = match key {
            Some(key) => self
                .catalog_sessions
                .by_key(key)
                .filter(|row| row.path == path),
            None => self.catalog_sessions.by_path(path),
        }
        .ok_or("The session family is no longer available")?;
        let target = sessions::AppSessionId::new(requested.app_session_id)
            .map(ArchiveTarget::App)
            .unwrap_or_else(|| ArchiveTarget::Native(requested.target()));
        self.stop_family_work(
            Some(requested.catalog_key()),
            requested.project.clone(),
            archive.then_some(target),
            None,
            |_| Ok(()),
        )
    }

    fn stop_and_archive_draft(
        &mut self,
        draft: &str,
        identity: &DraftArchiveIdentity,
    ) -> Result<(), String> {
        let id = match identity {
            DraftArchiveIdentity::Saved(id) => *id,
            DraftArchiveIdentity::Pending(saved) => {
                saved.recv_blocking().map_err(|e| e.to_string())??
            }
        };
        let (project, row) = self
            .catalog_state
            .as_ref()
            .ok_or("Session state is unavailable")?
            .with(|store| store.draft_archive_session(id, draft))?;
        let _ = self.event_tx.send(RuntimeEvent::DraftIdentitySaved {
            draft: draft.to_owned(),
            app_session_id: id,
        });
        let key = row.as_ref().map(SessionSummary::catalog_key);
        if let Some(row) = row
            && self.catalog_sessions.by_app_id(id.get()).is_none()
        {
            self.handle_actor_event(self.catalog_key.clone(), RuntimeEvent::SessionUpdated(row));
        }
        self.stop_family_work(
            key,
            project,
            Some(ArchiveTarget::App(id)),
            Some((id, sessions::draft_target(draft))),
            |_| Ok(()),
        )
    }

    fn stop_family_work(
        &mut self,
        key: Option<sessions::SessionKey>,
        project: PathBuf,
        archive_target: Option<ArchiveTarget>,
        draft_actor: Option<(sessions::AppSessionId, String)>,
        while_stopped: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let catalog = &self.catalog_sessions;
        let family = match key.as_ref() {
            Some(key) => {
                let root = catalog
                    .by_key(key)
                    .and_then(|row| catalog.root_for_row(row))
                    .ok_or("The session family is no longer available")?;
                std::iter::once(root)
                    .chain(catalog.descendants(root).into_iter().map(|(row, _)| row))
                    .collect::<Vec<_>>()
            }
            None => Vec::new(),
        };
        let family_paths = family
            .iter()
            .map(|session| session.path.clone())
            .collect::<HashSet<_>>();
        let prior_actor_failures = family_paths
            .iter()
            .filter_map(|path| self.failed_actor_shutdowns.get(path))
            .chain(
                family
                    .iter()
                    .filter_map(|row| sessions::AppSessionId::new(row.app_session_id))
                    .chain(draft_actor.as_ref().map(|(id, _)| *id))
                    .filter_map(|id| self.failed_draft_shutdowns.get(&id)),
            )
            .cloned()
            .collect::<Vec<_>>();
        if !prior_actor_failures.is_empty() {
            return Err(format!(
                "Could not confirm the whole session family stopped: {}",
                prior_actor_failures.join("; ")
            ));
        }
        let mut worker_keys = family
            .iter()
            .map(|session| session.key())
            .collect::<Vec<_>>();
        if worker_keys.is_empty()
            && let Some((id, _)) = &draft_actor
        {
            worker_keys.push(sessions::SessionKey::App(*id));
        }
        self.require_current_family_keys(&project, &family)?;
        if let Err(message) = self
            .host
            .stop_session_family_workers(&project, &worker_keys)
        {
            return Err(format!(
                "Could not stop the whole session family: {message}"
            ));
        }
        if let Err(message) = self.require_current_family_keys(&project, &family) {
            if let Err(cleanup) = self
                .host
                .finish_session_family_worker_stop(&project, &worker_keys)
            {
                return Err(format!(
                    "{message}; could not release the worker stop fence: {cleanup}"
                ));
            }
            return Err(message);
        }
        let family_actor_keys = family
            .iter()
            .map(|row| documents::catalog_actor_key(row, catalog, &self.actor_paths, &self.latest))
            .chain(draft_actor.as_ref().map(|(_, actor)| actor.clone()))
            .filter(|key| {
                key != &self.catalog_key
                    && (self.actors.contains_key(key) || self.latest.contains_key(key))
            })
            .collect::<HashSet<_>>();
        let family_keys = family
            .iter()
            .map(|row| row.catalog_key())
            .collect::<HashSet<_>>();
        let shared = family
            .iter()
            .filter(|row| catalog.has_shared_path(&row.path))
            .map(|row| row.path.clone())
            .collect::<HashSet<_>>();
        let mut stopped_sessions = Vec::new();
        let mut actor_stop_failures = Vec::new();
        for key in &family_actor_keys {
            if let Some(actor) = self.actors.remove(key) {
                actor.send(RuntimeCommand::Shutdown);
                // The normal event pump no longer owns this actor. Settle its renames
                // without replaying snapshots from a session we're removing.
                let result = actor.join_with_events(|event| {
                    if matches!(
                        event,
                        RuntimeEvent::SessionRenameResult { .. }
                            | RuntimeEvent::SessionRenameConfirmed(_)
                    ) {
                        self.handle_actor_event(key.clone(), event);
                    }
                });
                if let Err(error) = result {
                    let message = format!("{key}: {error}");
                    for path in self
                        .actor_paths
                        .iter()
                        .filter_map(|(path, actor_key)| (actor_key == key).then_some(path))
                    {
                        self.failed_actor_shutdowns
                            .insert(path.clone(), message.clone());
                    }
                    if let Some((id, actor)) = &draft_actor
                        && actor == key
                    {
                        self.failed_draft_shutdowns.insert(*id, message.clone());
                    }
                    actor_stop_failures.push(message);
                }
            }
            let session = self.latest.get(key).and_then(|snapshot| {
                snapshot
                    .live_session
                    .clone()
                    .or_else(|| snapshot.selected_session.clone())
            });
            let record = resident_status_record(
                &self.published_statuses,
                &self.catalog_sessions,
                key,
                self.latest.get(key).map(AsRef::as_ref),
                session.as_deref(),
            );
            stopped_sessions.push((key.clone(), session, record));
            self.forget_actor_state(key);
        }
        self.document_revisions
            .retain(|key, _| !family_actor_keys.contains(key));
        self.actor_paths
            .retain(|_, key| !family_actor_keys.contains(key));
        if family_actor_keys.contains(&self.selected) {
            self.selected = self.catalog_key.clone();
        }
        if !actor_stop_failures.is_empty() {
            let _ = self
                .host
                .finish_session_family_worker_stop(&project, &worker_keys);
            return Err(format!(
                "Could not confirm the whole session family stopped: {}",
                actor_stop_failures.join("; ")
            ));
        }
        for (target, session, record) in stopped_sessions {
            if record.is_none() && session.as_ref().is_some_and(|path| shared.contains(path)) {
                continue;
            }
            let _ = self.event_tx.send(RuntimeEvent::SessionStatus {
                detail: None,
                target,
                session,
                record,
                status: RunStatus::Stopped,
            });
        }
        for session in self.catalog_sessions.iter_mut() {
            if family_keys.contains(&session.catalog_key()) {
                session.is_running = false;
                if shared.contains(&session.path) {
                    let _ = self
                        .event_tx
                        .send(RuntimeEvent::SessionUpdated(session.clone()));
                    let record = SessionStatusRecord::for_row(session);
                    let _ = self.event_tx.send(RuntimeEvent::SessionStatus {
                        detail: None,
                        target: record.status_key(),
                        record: Some(record),
                        session: Some(session.path.clone()),
                        status: RunStatus::Stopped,
                    });
                    continue;
                }
                let _ = self.event_tx.send(RuntimeEvent::SessionStatus {
                    detail: None,
                    target: format!("session:{}", session.path.display()),
                    record: Some(SessionStatusRecord::for_row(session)),
                    session: Some(session.path.clone()),
                    status: RunStatus::Stopped,
                });
            }
        }
        if archive_target.is_some()
            && let Ok(snapshots) = self.host.worker_snapshots()
        {
            let stopped = self
                .catalog_sessions
                .iter()
                .filter(|session| family_keys.contains(&session.catalog_key()))
                .cloned()
                .collect::<Vec<_>>();
            for (key, activity) in catalog::worker_activities(&stopped, snapshots) {
                let _ = self
                    .event_tx
                    .send(RuntimeEvent::AgentActivityUpdated { key, activity });
            }
        }
        // A worker must not be able to join the family between confirmation
        // and the local commit, even if a backend takes time to respond.
        let result = while_stopped(self);
        if let Err(message) = self
            .host
            .finish_session_family_worker_stop(&project, &worker_keys)
        {
            let context = result
                .err()
                .unwrap_or_else(|| "Session family stopped".into());
            return Err(format!(
                "{context}. Could not release the worker stop fence: {message}"
            ));
        }
        result?;
        if let Some(archive_target) = archive_target {
            let catalog = self
                .actors
                .get(&self.catalog_key)
                .ok_or("Session family stopped, but the session catalog is unavailable")?;
            catalog
                .try_send(RuntimeCommand::SetSessionArchived {
                    request: ArchiveRequest {
                        target: archive_target,
                        archived: true,
                        sequence: None,
                    },
                    draft_saved: None,
                })
                .map_err(|message| {
                    format!("Session family stopped, but could not be archived: {message}")
                })?;
        }
        Ok(())
    }

    fn require_current_family_keys(
        &self,
        project: &Path,
        rows: &[&SessionSummary],
    ) -> Result<(), String> {
        if rows.iter().all(|row| row.app_session_id <= 0) {
            return Ok(());
        }
        self.catalog_state.as_ref().ok_or("Session state is unavailable")?.with(|store| {
            if store.contains_project_sessions(project, rows)? { Ok(()) }
            else { Err("The session identity changed; refresh the session list before stopping its family".into()) }
        })
    }

    fn restore_selected_session_after_failed_move(&mut self, session: &SessionSummary) {
        if self.selected != self.catalog_key
            || self.failed_actor_shutdowns.contains_key(&session.path)
            || !agents::can_restore_session(&session.target())
        {
            return;
        }
        let key = documents::catalog_actor_key(
            session,
            &self.catalog_sessions,
            &self.actor_paths,
            &self.latest,
        );
        let actor = SessionRuntimeHandle::spawn(
            session.project.clone(),
            self.process_command.clone(),
            SessionRole::Chat(Some(session.harness)),
            self.supervisor_thread.clone(),
            self.host.clone(),
        );
        send_configured_command(
            &actor,
            RuntimeCommand::SelectSession {
                display_stamp: None,
                path: session.path.clone(),
                harness: session.harness,
                session_id: session.id.clone(),
                project: session.project.clone(),
                key: Some(session.catalog_key()),
                request: None,
            },
            &self.configurations,
            saved_access_mode(
                self.catalog_state.as_ref(),
                &session.path,
                Some(session.harness),
            ),
            session.profile_id.as_deref(),
        );
        self.generation = self.generation.saturating_add(1);
        self.selected = key.clone();
        self.selected_project = session.project.clone();
        self.actor_paths
            .insert(session.path.clone(), session.harness, key.clone());
        self.actors.insert(key, actor);
    }

    pub(super) fn handle_session_family_command(&mut self, command: &RuntimeCommand) -> bool {
        if let RuntimeCommand::StopAndArchiveDraft { draft, identity } = command {
            if let Err(message) = self.stop_and_archive_draft(draft, identity) {
                let _ = self.event_tx.send(RuntimeEvent::SessionsFailed {
                    generation: self.catalog_generation,
                    message,
                });
            }
            return true;
        }
        if let RuntimeCommand::StopSessionFamily { path, key } = command {
            if let Err(message) = self.stop_session_family_work(path, key.as_ref(), true) {
                let _ = self.event_tx.send(RuntimeEvent::SessionsFailed {
                    generation: self.catalog_generation,
                    message,
                });
            }
            return true;
        }
        let (family, destination, discard_pending) = match command {
            RuntimeCommand::StopAndDeleteSessionFamily { family }
            | RuntimeCommand::DeleteSessionFamily { family } => (family, None, true),
            RuntimeCommand::MoveSession {
                family,
                target_project,
            } => (family, Some(target_project.as_path()), false),
            RuntimeCommand::StopAndMoveSession {
                family,
                target_project,
            } => (family, Some(target_project.as_path()), true),
            _ => return false,
        };
        let archived_only = matches!(command, RuntimeCommand::StopAndDeleteSessionFamily { .. });
        let result =
            self.change_session_family(family, destination, discard_pending, archived_only);
        if let Some(catalog) = self.actors.get(&self.catalog_key) {
            catalog.send(RuntimeCommand::RefreshSessions);
        }
        if let Err(message) = result {
            zlog::warn!("Session family change failed: {message}");
            // The refresh can clear the rail error in the same frame.
            let _ = self.event_tx.send(RuntimeEvent::SystemNotification {
                kind: NotificationKind::Failed,
                title: if destination.is_some() {
                    "Session move".into()
                } else {
                    "Session deletion".into()
                },
                body: message.clone(),
                target: None,
            });
            let _ = self.event_tx.send(RuntimeEvent::SessionsFailed {
                generation: self.catalog_generation,
                message,
            });
        }
        true
    }

    fn change_session_family(
        &mut self,
        confirmed: &[SessionSummary],
        destination: Option<&Path>,
        discard_pending: bool,
        archived_only: bool,
    ) -> Result<(), String> {
        let family = self
            .catalog_sessions
            .recheck_family(confirmed)
            .ok_or("The session family changed. Refresh the session list and try again.")?;
        let root = &family[0];
        let mut selected = None;
        if let Some(project) = destination {
            if !project.is_dir() {
                return Err(format!(
                    "Cannot resolve target project {}",
                    project.display()
                ));
            }
            if sessions::normalize_session_path(project)
                == sessions::normalize_session_path(&root.project)
            {
                return Err("The session already belongs to this project".into());
            }
            for row in family.iter() {
                let key = documents::catalog_actor_key(
                    row,
                    &self.catalog_sessions,
                    &self.actor_paths,
                    &self.latest,
                );
                if key == self.selected {
                    selected = Some(row);
                }
                if !discard_pending
                    && (row.is_running
                        || self.latest.get(&key).is_some_and(|snapshot| {
                            session_actor_has_active_work(
                                snapshot,
                                self.blocking_dialog(&key).is_some(),
                            )
                        }))
                {
                    return Err(
                        "Wait for the session family to become idle before moving it".into(),
                    );
                }
            }
            agents::validate_session_move_with_config(&self.process_command, &family, project)?;
        } else {
            if archived_only && !root.archived {
                return Err("Only an archived root session can be deleted".into());
            }
            agents::validate_session_delete_with_config(&self.process_command, &family)?;
        }
        let state = self.host.state_store()?;
        state.with(|store| store.validate_session_operation(&family, discard_pending))?;
        let was_selected = self.selected.clone();
        self.stop_family_work(
            Some(root.catalog_key()),
            root.project.clone(),
            None,
            None,
            |this| {
                if was_selected != this.selected {
                    this.generation = this.generation.saturating_add(1);
                }
                this.execute_session_change(&state, &family, destination, discard_pending, selected)
            },
        )
    }

    fn execute_session_change(
        &mut self,
        state: &SharedStateStore,
        family: &Arc<[SessionSummary]>,
        destination: Option<&Path>,
        discard_pending: bool,
        selected: Option<&SessionSummary>,
    ) -> Result<(), String> {
        // Recheck the stored family after worker shutdown. Keep the durable intent
        // until the backend result and all local changes have been committed.
        let operation = match state
            .with(|store| store.begin_session_operation(family, destination, discard_pending))
        {
            Ok(operation) => operation,
            Err(error) => {
                if let Some(row) = selected {
                    self.restore_selected_session_after_failed_move(row);
                }
                return Err(error);
            }
        };
        let mut completed = 0;
        let mut restore = selected;
        let mut receipt_failed = false;
        let mut record = |targets: &[sessions::SessionTarget],
                          transfer: Option<&sessions::SessionTransfer>| {
            completed += targets.len();
            if restore.is_some_and(|row| {
                targets
                    .iter()
                    .any(|target| target.harness == row.harness && target.path == row.path)
            }) {
                restore = None;
            }
            state
                .with(|store| store.record_session_progress(&operation, targets, transfer))
                .inspect_err(|_| receipt_failed = true)
        };
        let mut leftovers = Vec::new();
        let result = match destination {
            Some(project) => agents::move_session_family_with_progress(
                &self.process_command,
                family,
                project,
                |members, transfer| {
                    let targets = members
                        .iter()
                        .map(SessionSummary::target)
                        .collect::<Vec<_>>();
                    record(&targets, Some(transfer))
                },
            )
            .map(|transfer| RuntimeEvent::SessionMoved {
                family: family.clone(),
                target_project: project.to_owned(),
                transfer: Arc::new(transfer),
            }),
            None => agents::delete_session_family_with_progress(
                &self.process_command,
                family,
                |deleted, remaining| {
                    leftovers.extend_from_slice(remaining);
                    record(deleted, None)
                },
            )
            .map(|_| RuntimeEvent::SessionDeleted {
                generation: self.generation,
                family: family.clone(),
            }),
        };
        let cleanup = if leftovers.is_empty() {
            String::new()
        } else {
            let files = leftovers
                .iter()
                .map(|(path, error)| format!("{} ({error})", path.display()))
                .collect::<Vec<_>>()
                .join(", ");
            format!(" Some files remain quarantined: {files}")
        };
        let event = match result {
            Ok(event) => {
                state.with(|store| store.finish_session_operation(operation))
                    .map_err(|error| format!("The backend changed the session family, but local changes failed. Recovery is required: {error}{cleanup}"))?;
                event
            }
            Err(error) => {
                let mut message = if completed == 0 {
                    error
                } else {
                    format!(
                        "The backend changed {} of {} sessions before the operation failed: {error}{cleanup}",
                        completed,
                        family.len()
                    )
                };
                if receipt_failed {
                    return Err(format!(
                        "{message}. Could not record backend progress. Recovery is required."
                    ));
                }
                if let Err(record) =
                    state.with(|store| store.fail_session_operation(operation, &message))
                {
                    message.push_str(&format!(". Could not save the partial result: {record}"));
                }
                if let Some(row) = restore {
                    self.restore_selected_session_after_failed_move(row);
                }
                return Err(message);
            }
        };
        let _ = self.event_tx.send(event);
        if !cleanup.is_empty() {
            return Err(format!("Session deleted.{cleanup}"));
        }
        Ok(())
    }
}

fn session_actor_has_active_work(snapshot: &RuntimeSnapshot, needs_input: bool) -> bool {
    snapshot.conversation.running
        || snapshot.conversation.compacting
        || snapshot.conversation.retrying
        || needs_input
}

#[cfg(test)]
#[path = "family_commands_tests.rs"]
mod tests;
