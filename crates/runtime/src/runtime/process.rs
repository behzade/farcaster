use super::*;

impl RuntimeOwner {
    pub(super) fn start_auto_title_generation(&mut self, prompt: String) {
        if !self.title_generation.new_session
            || self.title_generation.in_flight
            || !agents::supports_auto_title_generation(self.harness)
            || self
                .active_snapshot()
                .session
                .as_ref()
                .and_then(|state| state.session_name.as_ref())
                .is_some()
        {
            return;
        }
        let generation = self.process_generation;
        let revision = self.title_generation.revision;
        let active_model = self
            .active_snapshot()
            .session
            .as_ref()
            .and_then(|session| session.model.clone());
        let config = self.process_command.clone();
        let Some(harness) = self.harness else {
            return;
        };
        let project = self.project.clone();
        let sender = self.title_generation.sender.clone();
        let wake = thread::current();
        self.title_generation.in_flight = true;
        if let Err(error) = thread::Builder::new()
            .name("farcaster-session-title".into())
            .spawn(move || {
                let result = agents::generate_session_title(
                    &config,
                    harness,
                    &project,
                    &prompt,
                    active_model.as_ref(),
                );
                let _ = sender.send(SessionTitleResult {
                    generation,
                    revision,
                    result,
                });
                wake.unpark();
            })
        {
            self.title_generation.in_flight = false;
            zlog::warn!("Failed to start session title generation: {error}");
        }
    }

    pub(super) fn invalidate_auto_title_generation(&mut self) {
        self.title_generation.in_flight = false;
        self.title_generation.revision = self.title_generation.revision.saturating_add(1);
    }

    pub(super) fn apply_generated_session_title(&mut self, result: SessionTitleResult) {
        if result.generation != self.process_generation {
            return;
        }
        if result.revision != self.title_generation.revision {
            return;
        }
        self.title_generation.in_flight = false;
        let title = match result.result {
            Ok(title) => title,
            Err(error) => {
                zlog::warn!("Session title generation failed: {error}");
                return;
            }
        };
        let unnamed = self
            .active_snapshot()
            .session
            .as_ref()
            .is_some_and(|state| state.session_name.is_none());
        if unnamed {
            self.send(SessionCommand::Rename { name: title });
        }
    }

    pub(super) fn backend_name(&self) -> String {
        agents::backend_display_name(self.harness)
    }

    pub(super) fn start_process(&mut self, session: Option<PathBuf>) {
        self.start_process_from(session, None, false);
    }

    pub(super) fn restart_process_preserving_transcript(&mut self) {
        let session = if self.snapshot.history_preview {
            self.snapshot.selected_session.clone()
        } else {
            self.active_session.clone()
        };
        self.start_process_from(session, None, true);
    }

    pub(super) fn start_fork_process(&mut self, source: PathBuf) {
        self.start_process_from(None, Some(source), false);
    }

    pub(super) fn reset_process_runtime(&mut self) {
        self.flush_live_transcript();
        self.live_transcript = None;
        self.reject_renames("Session reset before rename acknowledgment");
        self.idle_retirement = Default::default();
        self.complete_current_delivered_prompt();
        self.finish_current_prompt(false);
        self.fail_pending_queued_prompts("Runtime reset before acknowledgement");
        self.pending_session_controls.reset_transport();
        self.invalidate_history_loads();
        self.process_generation = self.process_generation.saturating_add(1);
        if let Some(mut process) = self.process.take() {
            let _ = process.close();
        }
        self.active_session = None;
        self.unbound_prompt_draft = None;
        self.forked_from = None;
        self.parked_snapshot = None;
        self.startup_state_loaded = false;
        self.startup_history_loaded = false;
        self.resumed_usage_pending = false;
        self.backend_activity = Default::default();
        self.normal_prompt_in_flight = false;
        self.invalidate_auto_title_generation();
        self.title_generation.new_session = false;
    }

    pub(super) fn start_process_from(
        &mut self,
        session: Option<PathBuf>,
        fork: Option<PathBuf>,
        preserve_transcript: bool,
    ) {
        if self.idle_retirement.closing.is_some() {
            self.fail("The previous session process is still closing. Try again shortly.".into());
            return;
        }
        if let Some(path) = session.as_ref().or(fork.as_ref()) {
            self.process_command = match configuration_for_target(
                &self.process_command,
                self.state.as_ref(),
                LaunchTarget::Session(path, self.harness),
            ) {
                Ok(config) => config,
                Err(error) => {
                    self.fail(error);
                    return;
                }
            };
        }
        let preserve_transcript = preserve_transcript
            || self.deferred_prompt().is_some()
            || !self.queued_prompts.is_empty()
            || (!self.pending_session_controls.is_empty() && self.snapshot.history_preview);
        let resume_document = fork.is_none()
            && session.is_some()
            && self.snapshot.selected_session == session
            && self.snapshot.document_ready;
        let preserved_facts = session
            .as_deref()
            .filter(|_| fork.is_none())
            .map(|path| self.session_facts(path));
        let preserve_transcript = preserve_transcript || resume_document;
        let keep_preview = preserve_transcript && self.snapshot.history_preview;
        let preserved_conversation = (resume_document || (preserve_transcript && !keep_preview))
            .then(|| self.snapshot.conversation.clone());
        let use_visible_snapshot = self.snapshot.selected_session == session;
        let sandbox_adapter = self.selected_sandbox_adapter();
        let target_snapshot = if use_visible_snapshot {
            &self.snapshot
        } else {
            self.active_snapshot()
        };
        let available_access_modes = agents::available_access_modes(
            self.harness,
            target_snapshot.access_mode_model(),
            sandbox_adapter.as_deref(),
        );
        let configuration = (use_visible_snapshot
            || fork
                .as_ref()
                .is_some_and(|source| self.snapshot.selected_session.as_ref() == Some(source)))
        .then(|| {
            let snapshot = if use_visible_snapshot {
                &self.snapshot
            } else {
                self.active_snapshot()
            };
            (
                snapshot.models.clone(),
                snapshot.thinking_levels.clone(),
                snapshot.session_identity().model.cloned(),
                snapshot.pending_initial_model,
                snapshot.session_identity().effort.map(str::to_owned),
                snapshot.selected_service_tier().map(str::to_owned),
                snapshot.pending_initial_service_tier,
            )
        });
        let mut waiting_prompt = self
            .deferred_prompt()
            .is_some()
            .then(|| self.pending_prompt.take())
            .flatten();
        if preserved_conversation.is_none()
            && let Some(prompt) = &mut waiting_prompt
        {
            prompt.item = None;
        }
        let retained_inbox = (session.is_some() && session == self.active_session)
            .then(|| self.idle_retirement.inbox.take())
            .flatten();
        let resume_attempted = self.idle_retirement.resume_attempted;
        let retired = self.idle_retirement.retired
            && session.is_some()
            && session == self.active_session
            && fork.is_none();
        self.reset_process_runtime();
        self.forked_from = fork.as_ref().and(self.session_id.clone());
        self.idle_retirement.inbox = retained_inbox;
        self.idle_retirement.resume_attempted = resume_attempted;
        self.idle_retirement.retired = retired;
        self.pending_session_controls.restore_preview = keep_preview;
        self.title_generation.new_session = session.is_none() && fork.is_none();
        if self.title_generation.new_session {
            self.unbound_prompt_draft = waiting_prompt
                .as_ref()
                .and_then(|prompt| crate::sessions::draft_id(&prompt.target))
                .map(str::to_owned);
        }
        self.pending_prompt = waiting_prompt;
        self.active_session = session.clone();
        self.process_command.access_mode = self
            .access_mode_changes
            .take_requested_mode(self.process_command.access_mode);
        let status = if fork.is_some() {
            "Forking session".into()
        } else {
            session.as_ref().map_or_else(
                || "Starting new session".into(),
                |_| "Resuming session".into(),
            )
        };
        if keep_preview {
            let mut loading = RuntimeSnapshot {
                auto_retry: self.snapshot.auto_retry,
                ..RuntimeSnapshot::default()
            };
            reset_snapshot_for_process(&mut loading, self.project.clone(), session.clone(), status);
            self.parked_snapshot = Some(loading);
        } else {
            reset_snapshot_for_process(
                &mut self.snapshot,
                self.project.clone(),
                session.clone(),
                status,
            );
        }
        if let Some(conversation) = preserved_conversation {
            self.active_snapshot_mut().conversation = conversation;
        }
        self.active_snapshot_mut().profile_id = self.process_command.profile_id.clone();
        if let Some(facts) = preserved_facts {
            self.resumed_usage_pending = true;
            let snapshot = self.active_snapshot_mut();
            snapshot.restore_session_facts(facts);
            snapshot.document_ready = resume_document;
        }
        if let Some((
            models,
            thinking_levels,
            selected_model,
            pending_model,
            effort,
            tier,
            pending_tier,
        )) = configuration
        {
            self.pending_session_controls
                .restore_selection(selected_model.as_ref(), effort.as_deref());
            let snapshot = self.active_snapshot_mut();
            snapshot.models = models;
            snapshot.thinking_levels = thinking_levels;
            snapshot.prefill_model = selected_model;
            snapshot.pending_initial_model = pending_model || snapshot.prefill_model.is_some();
            snapshot.prefill_thinking_level = effort;
            snapshot.prefill_service_tier = tier;
            snapshot.pending_initial_service_tier = pending_tier;
        }
        let Some(mode) = self
            .access_mode_changes
            .resolve_available(self.process_command.access_mode, &available_access_modes)
        else {
            self.fail("No access mode is available for this model".into());
            return;
        };
        self.process_command.access_mode = mode;
        self.snapshot.sandbox_adapter = sandbox_adapter;
        self.access_mode_changes.applying = true;
        let _ = self.event_tx.send(RuntimeEvent::SessionReset {
            generation: self.process_generation,
            preserve_submission: preserve_transcript,
        });
        self.replay_child_inputs();
        self.publish();
        self.live_transcript = self
            .harness
            .zip(self.state.as_ref())
            .map(|(harness, store)| {
                live_transcript::LiveTranscript::new(
                    harness,
                    session.as_deref(),
                    &self.project,
                    self.process_command.profile_id.as_deref(),
                    session.is_none() && fork.is_none(),
                    store,
                )
            });
        let start = if let Some(source) = fork {
            SessionStart::Fork(source)
        } else if let Some(session) = session {
            SessionStart::Resume(session)
        } else {
            SessionStart::New(self.unbound_prompt_draft.clone())
        };
        let launch_tier = self
            .active_snapshot()
            .selected_service_tier()
            .map(str::to_owned);
        let process = self
            .harness
            .ok_or_else(|| "Choose a backend before launching a session.".to_owned())
            .and_then(|harness| {
                crate::agents::spawn_session(
                    &self.process_command,
                    SessionLaunch {
                        harness,
                        session_id: self.session_id.clone(),
                        project: self.project.clone(),
                        start,
                        wake: Some(thread::current()),
                        service_tier: launch_tier.clone(),
                    },
                )
            });
        self.access_mode_changes.applying = false;
        match process {
            Ok(process) => {
                self.idle_retirement.retired = false;
                if agents::service_tier_policy(self.harness).application
                    == agents::ServiceTierApplication::OnLaunch
                    && let Some(tier) = launch_tier.as_deref()
                {
                    self.pending_session_controls.launched_service_tier(tier);
                }
                if let Some(mode) = process.sandbox_mode() {
                    self.process_command.access_mode = mode;
                    self.access_mode_changes = Default::default();
                }
                self.process = Some(process);
                let snapshot = self.active_snapshot_mut();
                snapshot.connected = true;
                snapshot.status = "Loading session".into();
                self.send_startup_queries();
            }
            Err(error) => self.fail(error),
        }
        self.publish();
    }

    pub(super) fn send_startup_queries(&mut self) {
        for command in startup_commands() {
            if agents::supports_startup_command(self.harness, &command) {
                self.send(command);
            }
        }
    }

    pub(super) fn reload(&mut self) {
        if !self.access_mode_change_ready() {
            let snapshot = self.active_snapshot_mut();
            conversation_mut(snapshot).push_local_error(
                "Reload not started",
                "Wait for the current response to finish before reloading.".into(),
            );
            snapshot.status = "Reload not started".into();
            self.publish();
            return;
        }
        let session = if self.snapshot.history_preview {
            self.snapshot.selected_session.clone()
        } else {
            self.active_session.clone()
        };
        self.start_process(session);
    }

    pub(super) fn send(&mut self, request: SessionCommand) {
        let selected_model = match &request {
            SessionCommand::SelectModel { provider, model_id } => {
                Some((provider.clone(), model_id.clone()))
            }
            _ => None,
        };
        let selected_tier = match &request {
            SessionCommand::SelectServiceTier { tier } => Some(tier.clone()),
            _ => None,
        };
        let selected_thinking = match &request {
            SessionCommand::SelectReasoning { level } => Some(Some(level.clone())),
            SessionCommand::ResetReasoning => Some(None),
            _ => None,
        };
        let operation = request.operation();
        match self.process.as_mut().map(|process| process.send(request)) {
            Some(Ok(id)) => {
                self.idle_retirement.invalidate();
                self.idle_retirement.requests.insert(id.clone());
                if let Some(model) = selected_model {
                    self.pending_session_controls.model_sent(id, model);
                } else if let Some(tier) = selected_tier {
                    self.pending_session_controls.tier_sent(id, tier);
                } else if let Some(level) = selected_thinking {
                    self.pending_session_controls.thinking_sent(id, level);
                }
            }
            Some(Err(error)) => self.fail(error),
            None => self.fail(format!(
                "Cannot {operation}: {} is not connected",
                self.backend_name()
            )),
        }
    }

    pub(super) fn apply_process_item(&mut self, item: SessionEvent) -> SnapshotChange {
        self.idle_retirement.observe(&item);
        match item {
            SessionEvent::Response(response) => {
                self.apply_response(response);
                SnapshotChange::None
            }
            SessionEvent::Interaction(request) => self.apply_interaction(request),
            SessionEvent::InputResolved { id } => {
                let _ = self.event_tx.send(RuntimeEvent::ExtensionUiDismissed {
                    generation: self.process_generation,
                    id,
                });
                SnapshotChange::None
            }
            SessionEvent::Activity(event) => {
                if event.kind() == &SessionActivityKind::PromptDelivery {
                    let Some(delivery) = event.prompt_delivery() else {
                        zlog::warn!("Ignoring malformed prompt delivery event");
                        return SnapshotChange::None;
                    };
                    if self
                        .retired_prompts
                        .get(&delivery.submission_id)
                        .is_none_or(|prompt| prompt.session == self.active_session)
                        && let Some(capture) = &mut self.live_transcript
                    {
                        capture.observe(&event);
                    }
                    if self.apply_cancelled_prompt(delivery) {
                        return SnapshotChange::Immediate;
                    }
                    if let Some(change) = self.apply_retired_prompt_delivery(delivery) {
                        return change;
                    }
                    self.apply_prompt_delivery_receipt(delivery);
                } else if let Some(capture) = &mut self.live_transcript {
                    capture.observe(&event);
                }
                let settled = event.kind() == &SessionActivityKind::AgentSettled;
                let waiting = event.kind() == &SessionActivityKind::AgentWaiting;
                match event.kind() {
                    SessionActivityKind::AgentStarted => {
                        self.resumed_usage_pending = false;
                        self.backend_activity.turn = ActivityObservation::Started;
                    }
                    SessionActivityKind::AgentWaiting => {
                        self.backend_activity.turn = ActivityObservation::Started;
                    }
                    SessionActivityKind::CompactionStarted => {
                        self.resumed_usage_pending = false;
                        self.backend_activity.compaction = ActivityObservation::Started;
                    }
                    SessionActivityKind::CompactionFinished => {
                        self.backend_activity.compaction = ActivityObservation::Idle
                    }
                    SessionActivityKind::AgentSettled => self.backend_activity = Default::default(),
                    _ => {}
                }
                let conversation = &self.active_snapshot().conversation;
                let notify_completion = settled
                    && conversation.has_active_turn()
                    && !conversation.settled
                    && !conversation.compacting;
                let session_starting = event.kind() == &SessionActivityKind::AgentStarted
                    && self.active_session.is_none()
                    && self.parked_snapshot.is_none();
                let previewing = self.parked_snapshot.is_some();
                let previous_live_status =
                    previewing.then(|| semantic_status(self.active_snapshot()));
                let (snapshot_changed, live_status_changed) = {
                    let harness = self.harness;
                    let snapshot = self.active_snapshot_mut();
                    let (changed_from, conversation_state_changed) =
                        if let Some(delivery) = event.prompt_delivery() {
                            (
                                conversation_mut(snapshot).record_prompt_delivery(
                                    &delivery.submission_id,
                                    delivery.message.as_ref(),
                                    delivery.status,
                                ),
                                false,
                            )
                        } else {
                            let conversation = conversation_mut(snapshot);
                            conversation.set_backend(harness);
                            conversation.reduce_deferred_with_change(event.value())
                        };
                    let context_changed =
                        update_context_from_event(&mut snapshot.stats, event.value());
                    let tokens_changed =
                        update_tokens_from_event(&mut snapshot.stats, event.value());
                    let goal_changed = update_session_goal_from_event(
                        &mut snapshot.session_goal,
                        event.kind(),
                        event.value(),
                    );
                    match event.kind() {
                        SessionActivityKind::AgentStarted => snapshot.run_outcome = None,
                        SessionActivityKind::MessageEnded
                            if event
                                .value()
                                .pointer("/message/role")
                                .and_then(Value::as_str)
                                == Some("assistant") =>
                        {
                            snapshot.run_outcome = Some(
                                match event
                                    .value()
                                    .pointer("/message/stopReason")
                                    .and_then(Value::as_str)
                                {
                                    Some("aborted") => SessionOutcome::Stopped,
                                    Some("error") => SessionOutcome::Failed,
                                    _ => SessionOutcome::Done,
                                },
                            );
                        }
                        SessionActivityKind::AgentSettled => {
                            snapshot.last_outcome =
                                Some(snapshot.run_outcome.unwrap_or_else(|| {
                                    if snapshot.conversation.ended_in_error() {
                                        SessionOutcome::Failed
                                    } else {
                                        SessionOutcome::Done
                                    }
                                }));
                        }
                        _ => {}
                    }
                    let status = run_status(&snapshot.conversation);
                    let status_changed = snapshot.status != status;
                    snapshot.status = status.to_owned();
                    let live_status_changed = previous_live_status
                        .is_some_and(|status| status != semantic_status(snapshot));
                    (
                        changed_from.is_some()
                            || conversation_state_changed
                            || context_changed
                            || tokens_changed
                            || goal_changed
                            || status_changed,
                        live_status_changed,
                    )
                };
                if snapshot_changed && event.kind() == &SessionActivityKind::QueueUpdated {
                    self.link_queue_submissions();
                }
                let should_publish = (!previewing && snapshot_changed) || live_status_changed;
                if session_starting {
                    self.send(SessionCommand::LoadState);
                }
                if matches!(
                    event.kind(),
                    SessionActivityKind::AgentStarted | SessionActivityKind::SessionGoalChanged
                ) {
                    self.publish_session_metadata();
                }
                if event.kind() == &SessionActivityKind::SessionChanged {
                    self.send(SessionCommand::LoadState);
                }
                if event.kind() == &SessionActivityKind::ChildSessionsChanged {
                    self.publish_child_session_metadata(event.value());
                }
                if settled || waiting {
                    self.normal_prompt_in_flight = false;
                    if notify_completion {
                        self.notify_turn_result();
                    }
                    self.send(SessionCommand::LoadState);
                    if settled {
                        self.send(SessionCommand::LoadUsage);
                    }
                    self.publish_session_metadata();
                    self.maybe_send_deferred_prompt();
                }
                if !should_publish {
                    SnapshotChange::None
                } else if self.active_snapshot().conversation.running
                    && matches!(
                        event.kind(),
                        SessionActivityKind::MessageUpdated | SessionActivityKind::ToolUpdated
                    )
                {
                    SnapshotChange::Streaming
                } else {
                    SnapshotChange::Immediate
                }
            }
            SessionEvent::Stderr(chunk) => {
                let previewing = self.parked_snapshot.is_some();
                let snapshot = self.active_snapshot_mut();
                snapshot.stderr.push_str(&chunk);
                if snapshot.stderr.len() > 32 * 1024 {
                    snapshot.stderr.drain(..16 * 1024);
                }
                if previewing {
                    SnapshotChange::None
                } else {
                    SnapshotChange::Streaming
                }
            }
            SessionEvent::Failure(error) => {
                self.fail(error);
                SnapshotChange::None
            }
        }
    }

    pub(super) fn active_snapshot_mut(&mut self) -> &mut RuntimeSnapshot {
        self.parked_snapshot.as_mut().unwrap_or(&mut self.snapshot)
    }

    pub(super) fn active_snapshot(&self) -> &RuntimeSnapshot {
        self.parked_snapshot.as_ref().unwrap_or(&self.snapshot)
    }

    pub(super) fn fail(&mut self, error: String) {
        let details = failure_details(&error);
        self.reject_renames(&details);
        if self.active_snapshot().status != "Failed" {
            self.notify_turn(NotificationKind::Failed, failure_summary(&details));
        }
        let starting = !self.startup_state_loaded || !self.startup_history_loaded;
        let preserve_history = !self.pending_session_controls.is_empty()
            && self.snapshot.history_preview
            && self.parked_snapshot.is_some();
        zlog::error!("agent runtime failed: {details}");
        self.complete_current_delivered_prompt();
        self.fail_pending_queued_prompts(&details);
        let prompt_was_delivered = self
            .pending_prompt
            .as_ref()
            .is_some_and(PendingPrompt::delivered);
        if let Some(prompt) = self
            .pending_prompt
            .as_ref()
            .filter(|prompt| prompt.waiting().is_some())
            && let Some(outbox_id) = prompt.outbox_id
        {
            let submission_id = prompt.submission_id.clone();
            let target = prompt.target.clone();
            if submission_id.is_none() {
                self.park_pending_outbox(outbox_id);
            } else if self.cancel_outbox_or_park(outbox_id) {
                self.emit_prompt_result(
                    submission_id.as_deref(),
                    &target,
                    agents::PromptOutcome::RejectedBeforeAcceptance,
                );
            }
        }
        if !prompt_was_delivered {
            if self.deferred_prompt().is_some() {
                self.pending_prompt
                    .as_mut()
                    .expect("waiting prompt")
                    .outbox_id = None;
            } else {
                self.release_pending_outbox();
            }
            self.rollback_pending_prompt();
        }
        let queued = self.queued_prompts.drain(..).collect::<Vec<_>>();
        for prompt in queued {
            self.emit_prompt_result(
                prompt.submission_id.as_deref(),
                &prompt.target,
                agents::PromptOutcome::DeliveryUnknown,
            );
            self.saved_prompts.push_back(prompt);
        }
        self.finish_current_prompt(false);
        self.normal_prompt_in_flight = false;
        let activity = std::mem::take(&mut self.backend_activity);
        if activity.turn.is_active() || activity.compaction.is_active() {
            conversation_mut(self.active_snapshot_mut()).settle_run();
            self.active_snapshot_mut().last_outcome = Some(SessionOutcome::Failed);
        } else {
            conversation_mut(self.active_snapshot_mut()).running = false;
        }
        self.publish_session_metadata();
        self.process_command.access_mode = self
            .access_mode_changes
            .take_requested_mode(self.process_command.access_mode);
        if preserve_history {
            let label = format!("Couldn’t start {}", self.backend_name());
            self.fail_session_control_resume("Failed", &label, details);
            return;
        }
        if !starting || self.snapshot.selected_session.is_some() {
            self.pending_session_controls = PendingSessionControls::default();
        }
        if let Some(mut process) = self.process.take() {
            let _ = process.close();
        }
        let previewing = self.parked_snapshot.is_some();
        if self.idle_retirement.inbox.is_some() {
            self.idle_retirement.retired = true;
        }
        let label = if starting {
            format!("Couldn’t start {}", self.backend_name())
        } else {
            format!("{} stopped", self.backend_name())
        };
        let snapshot = self.active_snapshot_mut();
        snapshot.connected = false;
        snapshot.status = "Failed".into();
        let conversation = conversation_mut(snapshot);
        conversation.diagnostics.push(details.clone());
        conversation.push_local_error_with_details(&label, failure_summary(&details), details);
        if previewing && let Some(snapshot) = self.parked_snapshot.take() {
            self.snapshot = snapshot;
        }
        self.publish();
    }

    fn link_queue_submissions(&mut self) {
        let queue = &self.active_snapshot().conversation.queue;
        let submissions = queue
            .steering_ids
            .iter()
            .chain(&queue.follow_up_ids)
            .filter_map(|id| {
                let submission = match &self.pending_prompt {
                    Some(prompt) if prompt.request_id() == Some(id) => {
                        prompt.submission_id.as_ref()?
                    }
                    _ => &self.pending_queued_prompts.get(id)?.submission_id,
                };
                Some((id.clone(), submission.clone()))
            })
            .collect();
        let queue = &mut conversation_mut(self.active_snapshot_mut()).queue;
        queue.client_submission_ids = submissions;
    }

    fn update_prompt_queue(&mut self) {
        if self.saved_prompts.is_empty() && self.queued_prompts.is_empty() {
            self.snapshot.prompt_queue = None;
            return;
        }
        let source = &self.snapshot.conversation.queue;
        let unchanged = self.snapshot.prompt_queue.as_ref().is_some_and(|previous| {
            previous.steering == source.steering
                && previous.follow_up == source.follow_up
                && previous.steering_ids == source.steering_ids
                && previous.follow_up_ids == source.follow_up_ids
                && previous.client_submission_ids == source.client_submission_ids
                && previous
                    .cancellable_ids
                    .iter()
                    .map(String::as_str)
                    .eq(source.cancellable_ids.iter().map(String::as_str).chain(
                        self.queued_prompts
                            .iter()
                            .filter_map(|prompt| prompt.submission_id.as_deref()),
                    ))
                && previous.saved.len() == self.saved_prompts.len()
                && previous
                    .saved
                    .iter()
                    .zip(&self.saved_prompts)
                    .all(|(saved, prompt)| {
                        saved.id == prompt.id
                            && saved.target == prompt.target
                            && saved.text
                                == prompt.display_message.as_deref().unwrap_or(&prompt.message)
                            && saved.image_count == prompt.images.len()
                            && saved.sendable == self.can_deliver_queued(prompt.mode)
                    })
        });
        if unchanged {
            return;
        }
        let mut queue = source.clone();
        queue.cancellable_ids.extend(
            self.queued_prompts
                .iter()
                .filter_map(|prompt| prompt.submission_id.clone()),
        );
        queue.saved = self
            .saved_prompts
            .iter()
            .map(|prompt| crate::conversation::SavedPrompt {
                id: prompt.id,
                target: prompt.target.clone(),
                text: prompt
                    .display_message
                    .as_deref()
                    .unwrap_or(&prompt.message)
                    .to_owned(),
                image_count: prompt.images.len(),
                sendable: self.can_deliver_queued(prompt.mode),
            })
            .collect();
        self.snapshot.prompt_queue = Some(Arc::new(queue));
    }

    pub(super) fn publish(&mut self) {
        self.host.count_snapshot();
        self.snapshot.harness.clone_from(&self.harness);
        self.reconcile_access_mode();
        self.snapshot.access_mode = self
            .access_mode_changes
            .requested_mode(self.process_command.access_mode);
        self.snapshot.sandbox_adapter = self.selected_sandbox_adapter();
        self.snapshot.sandbox_state = self.sandbox_state();
        if self.active_snapshot().conversation.has_pending_projection() {
            conversation_mut(self.active_snapshot_mut()).flush_live_projection();
        }
        self.update_prompt_queue();
        let active_snapshot = self.active_snapshot();
        let mut snapshot = self.snapshot.clone();
        snapshot.pending_user = self.pending_user();
        snapshot.harness.clone_from(&self.harness);
        snapshot.live_session = self
            .active_session
            .clone()
            .or_else(|| active_snapshot.selected_session.clone());
        snapshot.live_status = semantic_status(active_snapshot);
        self.review_projection.apply(&mut snapshot);
        let _ = self.event_tx.send(RuntimeEvent::Snapshot {
            generation: self.process_generation,
            snapshot: Arc::new(snapshot),
        });
    }
}

pub(super) fn conversation_mut(snapshot: &mut RuntimeSnapshot) -> &mut ConversationState {
    snapshot.transcript_stamp = None;
    Arc::make_mut(&mut snapshot.conversation)
}

pub(super) fn reset_snapshot_for_process(
    snapshot: &mut RuntimeSnapshot,
    project: PathBuf,
    selected_session: Option<PathBuf>,
    status: String,
) {
    let auto_retry = snapshot.auto_retry;
    *snapshot = RuntimeSnapshot {
        status,
        project,
        selected_session,
        auto_retry,
        ..RuntimeSnapshot::default()
    };
}

pub(super) fn startup_commands() -> [SessionCommand; 8] {
    [
        SessionCommand::ConfigureSteering,
        SessionCommand::LoadState,
        SessionCommand::LoadHistory,
        SessionCommand::LoadUsage,
        SessionCommand::ListModels,
        SessionCommand::ListReasoningLevels,
        SessionCommand::ListModes,
        SessionCommand::ListCommands,
    ]
}

pub(super) const fn can_send_prompt(
    mode: PromptMode,
    running: bool,
    allow_while_running: bool,
) -> bool {
    allow_while_running || !running || !matches!(mode, PromptMode::Normal)
}
