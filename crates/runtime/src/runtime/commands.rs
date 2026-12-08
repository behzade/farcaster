use super::*;

impl RuntimeOwner {
    fn clear_prompt_queue(&mut self) -> Result<(), String> {
        self.process
            .as_mut()
            .ok_or("No live queue is connected")?
            .clear_queue()?;
        let local = self
            .queued_prompts
            .iter()
            .filter_map(|prompt| Some((prompt.submission_id.clone()?, prompt.target.clone())))
            .collect::<Vec<_>>();
        self.cancel_recovered_prompts();
        for (id, target) in local {
            self.emit_prompt_result(Some(&id), &target, agents::PromptOutcome::Cancelled);
        }
        Ok(())
    }

    fn cancel_queued_prompt(&mut self, target: &str, id: &str) -> Result<(), String> {
        if let Some(index) = self.queued_prompts.iter().position(|prompt| {
            prompt.target == target && prompt.submission_id.as_deref() == Some(id)
        }) {
            let prompt = &self.queued_prompts[index];
            self.state
                .as_ref()
                .ok_or("State unavailable")?
                .with(|store| store.cancel_queued_prompts(&[prompt.id]))?;
            self.queued_prompts.remove(index);
            self.emit_prompt_result(Some(id), target, agents::PromptOutcome::Cancelled);
            return Ok(());
        }
        let request_id = self
            .pending_queued_prompts
            .iter()
            .find_map(|(request_id, prompt)| {
                (prompt.target == target && (request_id == id || prompt.submission_id == id))
                    .then(|| request_id.clone())
            })
            .or_else(|| {
                let prompt = self.pending_prompt.as_ref()?;
                (prompt.target == target
                    && (prompt.request_id() == Some(id)
                        || prompt.submission_id.as_deref() == Some(id)))
                .then(|| prompt.request_id().map(str::to_owned))
                .flatten()
            });
        if let (Some(request_id), Some(process)) = (request_id, self.process.as_mut()) {
            process.cancel_prompt(&request_id)?;
        }
        Ok(())
    }

    fn remove_saved_prompt(&mut self, target: &str, id: i64) -> Result<(), String> {
        let Some(index) = self
            .saved_prompts
            .iter()
            .position(|prompt| prompt.id == id && prompt.target == target)
        else {
            return Ok(());
        };
        self.state
            .as_ref()
            .ok_or("State unavailable")?
            .with(|store| store.cancel_queued_prompts(&[id]))?;
        self.saved_prompts.remove(index);
        self.publish();
        Ok(())
    }

    fn send_saved_prompt(&mut self, target: &str, id: i64) {
        let Some(index) = self
            .saved_prompts
            .iter()
            .position(|prompt| prompt.id == id && prompt.target == target)
        else {
            return;
        };
        if !self.can_deliver_queued(self.saved_prompts[index].mode) {
            return;
        }
        let Some(mut prompt) = self.saved_prompts.remove(index) else {
            return;
        };
        prompt.submission_id = None;
        self.publish();
        self.deliver_queued(prompt);
    }

    pub(super) fn cancel_recovered_prompts(&mut self) {
        if self.queued_prompts.is_empty() {
            return;
        }
        let ids = self
            .queued_prompts
            .iter()
            .map(|prompt| prompt.id)
            .collect::<Vec<_>>();
        let result = self
            .state
            .as_ref()
            .ok_or_else(|| "State unavailable".to_owned())
            .and_then(|state| state.with(|store| store.cancel_queued_prompts(&ids)));
        self.queued_prompts.clear();
        if let Err(error) = result {
            zlog::error!("Could not persist queue cancellation: {error}");
        }
    }

    pub(super) fn apply_command(&mut self, runtime_command: RuntimeCommand) {
        match runtime_command {
            RuntimeCommand::SystemWake => self.poll_idle_retirement(Instant::now(), true),
            RuntimeCommand::ClearQueue => {
                if let Err(error) = self.clear_prompt_queue() {
                    zlog::error!("Could not clear queue: {error}");
                }
                self.publish();
            }
            RuntimeCommand::CancelQueued { target, id } => {
                if let Err(error) = self.cancel_queued_prompt(&target, &id) {
                    zlog::error!("Could not cancel queued prompt: {error}");
                }
                self.publish();
            }
            RuntimeCommand::DismissReceipt { session, id } => {
                if self.snapshot.selected_session.as_ref() != Some(&session)
                    || !self.snapshot.history_preview
                {
                    return;
                }
                let result = self
                    .state
                    .as_ref()
                    .ok_or_else(|| "State unavailable".to_owned())
                    .and_then(|state| {
                        farcaster_storage::SessionRepository::dismiss_transcript_receipt(
                            state,
                            farcaster_storage::TranscriptSession {
                                harness: self.harness.ok_or("Session backend unavailable")?,
                                path: &session,
                                project: &self.snapshot.project,
                                profile_id: self.snapshot.profile_id.as_deref(),
                            },
                            &id,
                        )
                    });
                match result {
                    Ok(()) => conversation_mut(&mut self.snapshot).dismiss_pending_receipt(&id),
                    Err(error) => {
                        zlog::error!("Could not dismiss prompt receipt: {error}");
                    }
                }
                self.publish();
            }
            RuntimeCommand::InspectSession { .. }
            | RuntimeCommand::AnswerSessionQuestions { .. } => {}
            RuntimeCommand::StopSessionTurn { session, reply } => {
                let active = self.active_snapshot();
                let path = self
                    .active_session
                    .as_ref()
                    .or(active.selected_session.as_ref());
                let result = if path == Some(&session.path)
                    && self.harness == Some(session.harness)
                    && active.matches_lone_row(&session)
                {
                    self.apply_signal(RuntimeSignal::Abort);
                    Ok(())
                } else {
                    Err("This run is no longer active.".into())
                };
                let _ = reply.try_send(result);
            }
            RuntimeCommand::ApplySessionControls {
                session,
                model,
                effort,
                reply,
            } => {
                // A history preview can change after the supervisor enqueues this command.
                let result = if self.snapshot.selected_session.as_ref() != Some(&session.path)
                    || self.harness != Some(session.harness)
                    || !self.snapshot.matches_lone_row(&session)
                {
                    Err("Session selection changed.".into())
                } else if self.snapshot.conversation.running {
                    Err("Wait for this response to finish.".into())
                } else if !agents::available_access_modes(
                    session.harness,
                    Some(&model),
                    self.snapshot.sandbox_adapter.as_deref(),
                )
                .contains(&self.snapshot.access_mode)
                {
                    Err("This model needs a different desktop access mode.".into())
                } else {
                    self.set_model_with_access_mode(model, self.snapshot.access_mode);
                    if let Some(level) = effort {
                        self.set_thinking(level);
                    } else if agents::supports_reasoning_reset(Some(session.harness)) {
                        self.reset_thinking();
                    }
                    Ok(())
                };
                let _ = reply.try_send(result);
            }
            RuntimeCommand::SendToSession {
                submission_id,
                target,
                message,
                images,
                mode,
                ..
            } => {
                let mode = if !self.active_snapshot().conversation.running {
                    PromptMode::Normal
                } else {
                    match mode {
                        Some(PromptMode::FollowUp) => PromptMode::FollowUp,
                        _ if agents::supports_steering(self.harness) => PromptMode::Steer,
                        _ => PromptMode::FollowUp,
                    }
                };
                self.send_prompt_for_submission(
                    submission_id,
                    target,
                    mode,
                    message,
                    images,
                    false,
                );
            }
            RuntimeCommand::Prompt {
                submission_id,
                target,
                mode,
                message,
                provisional_title,
                display_message,
                invocation,
                images,
                allow_while_running,
            } => self.send_prompt_with_presentation_for_submission(
                submission_id,
                target,
                mode,
                message,
                provisional_title,
                display_message,
                invocation,
                images,
                allow_while_running,
            ),
            RuntimeCommand::RecoverPending(prompt) => {
                if !self.saved_prompts.iter().any(|saved| saved.id == prompt.id) {
                    self.saved_prompts.push_back(prompt);
                    self.publish();
                }
            }
            RuntimeCommand::SendSaved { target, id } => self.send_saved_prompt(&target, id),
            RuntimeCommand::RemoveSaved { target, id } => {
                if let Err(error) = self.remove_saved_prompt(&target, id) {
                    zlog::error!("Could not remove saved prompt {id}: {error}");
                }
            }
            RuntimeCommand::UpdateConfigurationCatalog {
                harness,
                project,
                catalog,
            } => {
                if self.harness == Some(harness) && self.project == project {
                    let mut changed = false;
                    for snapshot in
                        std::iter::once(&mut self.snapshot).chain(self.parked_snapshot.iter_mut())
                    {
                        if snapshot.models != catalog.models {
                            snapshot.models.clone_from(&catalog.models);
                            changed = true;
                        }
                        if snapshot.thinking_levels != catalog.efforts {
                            snapshot.thinking_levels.clone_from(&catalog.efforts);
                            changed = true;
                        }
                        if !snapshot.connected
                            && snapshot.sandbox_adapter != catalog.sandbox_adapter
                        {
                            snapshot
                                .sandbox_adapter
                                .clone_from(&catalog.sandbox_adapter);
                            changed = true;
                        }
                        if snapshot.configuration_status != ConfigurationStatus::Loaded {
                            snapshot.configuration_status = ConfigurationStatus::Loaded;
                            changed = true;
                        }
                    }
                    if changed {
                        self.publish();
                    }
                }
            }
            RuntimeCommand::Reload => self.reload(),
            RuntimeCommand::Compact {
                custom_instructions,
            } => self.send_idle_aware(SessionCommand::Compact {
                instructions: custom_instructions,
            }),
            RuntimeCommand::ExportHtml { output_path } => {
                self.send_idle_aware(SessionCommand::ExportHtml { output_path })
            }
            RuntimeCommand::SetSessionName(name) => {
                self.invalidate_auto_title_generation();
                if let Some(state) = self.active_snapshot_mut().session.as_mut() {
                    state.session_name = Some(name.clone());
                }
                self.send_idle_aware(SessionCommand::Rename { name })
            }
            RuntimeCommand::RenameSession {
                path,
                harness,
                session_id,
                project,
                name,
            } => {
                let result = configuration_for_target(
                    &self.process_command,
                    self.state.as_ref(),
                    LaunchTarget::Session(&path, Some(harness)),
                )
                .and_then(|config| {
                    crate::agents::rename_session(
                        &config,
                        harness,
                        &project,
                        &path,
                        &session_id,
                        &name,
                    )?;
                    self.update_session_metadata(&agents::SessionMetadata {
                        harness,
                        profile_id: config.profile_id,
                        id: session_id,
                        path,
                        project,
                        title: Some(name),
                        first_user_message: None,
                        parent_session: None,
                        forked_from: None,
                        message_count: None,
                        model: None,
                        thinking_level: None,
                        service_tier: None,
                        access_mode: None,
                        usage: None,
                        is_running: false,
                    })
                });
                if let Err(message) = result {
                    let _ = self.event_tx.send(RuntimeEvent::SessionsFailed {
                        generation: self.session_generation,
                        message,
                    });
                }
            }
            RuntimeCommand::MoveSession { .. }
            | RuntimeCommand::StopSessionFamily { .. }
            | RuntimeCommand::StopAndArchiveDraft { .. }
            | RuntimeCommand::StopAndDeleteSessionFamily { .. }
            | RuntimeCommand::StopAndMoveSession { .. }
            | RuntimeCommand::DeleteSessionFamily { .. } => {}
            RuntimeCommand::NewSession {
                profile_id,
                harness,
                project,
                ..
            } => self.stage_draft(
                LaunchTarget::NewDraft(profile_id.as_deref()),
                harness,
                project,
            ),
            RuntimeCommand::ForkSession {
                path,
                harness,
                session_id,
                project,
            } => {
                self.project = project;
                self.harness = Some(harness);
                self.session_id = Some(session_id);
                self.start_fork_process(path);
            }
            RuntimeCommand::ResumeDraft {
                id,
                harness,
                project,
                ..
            } => self.stage_draft(LaunchTarget::Draft(&id), harness, project),
            RuntimeCommand::SelectSession {
                display_stamp,
                path,
                harness,
                session_id,
                project,
                ..
            } => {
                let session_id = if session_id == path.to_string_lossy() {
                    agents::external_session_identity(&path)
                        .filter(|(backend, _)| *backend == harness)
                        .map_or(session_id, |(_, native_id)| native_id)
                } else {
                    session_id
                };
                if self.history_selection_generation == Some(self.history_generation)
                    && (self.snapshot.status == "Loading history"
                        || self.snapshot.saved_history == Some(SavedHistory::RefreshingPartial)
                            && !self.snapshot.needs_saved_revision(display_stamp))
                    && self.snapshot.selected_session.as_ref() == Some(&path)
                    && self.snapshot.project == project
                    && self.harness == Some(harness)
                    && self.session_id.as_ref() == Some(&session_id)
                    && configuration_for_target(
                        &self.process_command,
                        self.state.as_ref(),
                        LaunchTarget::Session(&path, Some(harness)),
                    )
                    .is_ok_and(|config| config.profile_id == self.snapshot.profile_id)
                {
                    return;
                }
                self.harness = Some(harness);
                self.session_id = Some(session_id);
                self.select_document(path, project, display_stamp);
            }
            RuntimeCommand::RestartSession {
                path,
                harness,
                session_id,
                project,
                ..
            } => {
                self.project = project;
                self.harness = Some(harness);
                self.session_id = Some(session_id);
                self.start_process(Some(path));
            }
            RuntimeCommand::RefreshSessionDocument {
                path,
                project,
                harness,
            } => {
                if harness.is_some() {
                    self.harness = harness;
                }
                self.bind_external_session_identity(&path);
                self.refresh_session_document(path, project)
            }
            RuntimeCommand::SetModel(model) => self.set_model(model),
            RuntimeCommand::SetModelWithAccessMode { model, access_mode } => {
                self.set_model_with_access_mode(model, access_mode)
            }
            RuntimeCommand::SetThinking(level) => self.set_thinking(level),
            RuntimeCommand::ResetThinking => self.reset_thinking(),
            RuntimeCommand::SetServiceTier(tier) => self.set_service_tier(tier),
            RuntimeCommand::SetAccessMode(mode) => self.set_access_mode(mode),
            RuntimeCommand::RestoreAccessMode(mode) => {
                self.process_command.access_mode = mode;
                self.access_mode_changes = Default::default();
                self.snapshot.access_mode = mode;
            }
            RuntimeCommand::SetAppProxy(proxy) => self.set_app_proxy(proxy),
            RuntimeCommand::ExtensionResponse(response) => {
                self.idle_retirement.responded(&response);
                if self.respond_to_child_input(&response) {
                    return;
                }
                if let Some(process) = self.process.as_mut()
                    && let Err(error) = process.respond(response)
                {
                    self.fail(error);
                }
            }
            RuntimeCommand::SetSessionArchived {
                request,
                draft_saved,
            } => {
                self.set_catalog_archive(request, draft_saved);
            }
            RuntimeCommand::LoadSessions(query) => self.load_sessions(query),
            RuntimeCommand::RefreshSessions => self.refresh_sessions(),
            RuntimeCommand::RefreshWorkerStatus(id) => self.refresh_worker_status(&id),
            RuntimeCommand::UpdateSessionMetadata(metadata) => {
                if let Err(error) = self.update_session_metadata(&metadata) {
                    zlog::warn!(
                        "Could not save background session metadata for {}: {error}",
                        metadata.path.display()
                    );
                }
            }
            RuntimeCommand::PreviewImport {
                harness,
                profile_id,
                generation,
            } => self.preview_import(harness, profile_id, generation),
            RuntimeCommand::CommitImport { sessions } => self.commit_import(sessions),
            RuntimeCommand::LoadConfiguration { .. }
            | RuntimeCommand::StartTask { .. }
            | RuntimeCommand::RefreshAccounts
            | RuntimeCommand::RefreshStaleAccounts
            | RuntimeCommand::Shutdown => {}
        }
    }
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod tests;
