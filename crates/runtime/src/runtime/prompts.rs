use farcaster_storage::{EnqueuedPrompt, PromptSubmission};

use crate::{
    agents::{self, PromptOutcome, QueuedPrompt, SessionCommand},
    protocol::{PromptImage, PromptMode},
};

use super::{
    PendingPrompt, PromptInput, PromptPhase, RuntimeEvent, RuntimeOwner, can_send_prompt,
    conversation_mut,
};

#[cfg(test)]
#[path = "prompts_tests.rs"]
mod tests;

impl RuntimeOwner {
    pub(super) fn send_prompt_for_submission(
        &mut self,
        submission_id: String,
        target: String,
        mode: PromptMode,
        message: String,
        images: Vec<PromptImage>,
        allow_while_running: bool,
    ) {
        let provisional_title = crate::sessions::draft_id(&target)
            .and_then(|_| crate::sessions::provisional_session_title(&message));
        self.send_prompt_with_presentation_for_submission(
            submission_id,
            target,
            mode,
            message,
            provisional_title,
            None,
            None,
            images,
            allow_while_running,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn send_prompt_with_presentation_for_submission(
        &mut self,
        submission_id: String,
        target: String,
        mut mode: PromptMode,
        message: String,
        provisional_title: Option<String>,
        display_message: Option<String>,
        invocation: Option<String>,
        images: Vec<PromptImage>,
        allow_while_running: bool,
    ) {
        let Some(harness) = self.harness else {
            self.reject_prompt(
                &submission_id,
                &target,
                "Choose a backend before sending a message.".into(),
            );
            return;
        };
        if invocation.is_none()
            && let Some(name) = message.trim().strip_prefix('/')
            && let Some(hint) = agents::cli_command_hint(harness, name)
            && !self
                .snapshot
                .commands
                .iter()
                .any(|command| command.name == name)
        {
            self.reject_prompt(&submission_id, &target, hint.into());
            return;
        }
        if let Some(error) = self.pending_session_controls.selection_error() {
            self.reject_prompt(
                &submission_id,
                &target,
                format!(
                    "Check the selected model, effort, or service tier before sending: {error}"
                ),
            );
            return;
        }
        let queue_behind_pending = self.pending_prompt.is_some();
        if queue_behind_pending && mode == PromptMode::Normal {
            mode = PromptMode::FollowUp;
        }
        let was_running = self.active_snapshot().conversation.running;
        if (mode == PromptMode::Normal && self.normal_prompt_in_flight)
            || !can_send_prompt(mode, was_running, allow_while_running)
        {
            self.reject_prompt(
                &submission_id,
                &target,
                format!("{} is already working on this session", self.backend_name()),
            );
            return;
        }
        let queued = self.session_repository().and_then(|repository| {
            repository.submit_prompt(PromptSubmission {
                client_submission_id: Some(&submission_id),
                target: &target,
                harness,
                project: &self.project,
                session: self.snapshot.selected_session.as_deref(),
                profile_id: self.process_command.profile_id.as_deref(),
                provisional_title: provisional_title.as_deref(),
                mode,
                message: &message,
                display_message: display_message.as_deref(),
                invocation: invocation.as_deref(),
                images: &images,
            })
        });
        let EnqueuedPrompt {
            outbox_id,
            replay,
            app_session_id,
            images,
            bound_session,
        } = match queued {
            Ok(queued) => queued,
            Err(error) => {
                self.reject_prompt(&submission_id, &target, error);
                return;
            }
        };
        if let Some(outcome) = replay {
            let _ = self.event_tx.send(RuntimeEvent::PromptResult {
                submission_id: Some(submission_id),
                target,
                outcome,
                session: bound_session
                    .map(|session| session.path)
                    .or_else(|| self.snapshot.selected_session.clone()),
            });
            return;
        }
        if let Some(draft) = crate::sessions::draft_id(&target) {
            let _ = self.event_tx.send(RuntimeEvent::DraftPromptCommitted {
                draft: draft.to_owned(),
                app_session_id,
                provisional_title,
            });
        }
        if queue_behind_pending {
            let can_dispatch_now = self.process.is_some()
                && self.startup_state_loaded
                && self.startup_history_loaded
                && self.active_session.is_some()
                && !self.pending_session_controls.selection_pending();
            if can_dispatch_now {
                let dispatch = self
                    .state
                    .as_ref()
                    .ok_or_else(|| "State unavailable".to_owned())
                    .and_then(|state| state.with(|store| agents::begin_prompt(store, outbox_id)))
                    .and_then(|()| {
                        self.process.as_mut().expect("checked process").send(
                            SessionCommand::Prompt {
                                mode,
                                message: message.clone(),
                                images: images.clone(),
                            },
                        )
                    });
                match dispatch {
                    Ok(request_id) => {
                        self.save_prompt_dispatch(outbox_id, &request_id);
                        self.pending_queued_prompts.insert(
                            request_id,
                            super::PendingQueuedPrompt {
                                backend_session_id: self.session_id.clone(),
                                submission_id,
                                target,
                                outbox_id,
                                session: self.active_session.clone(),
                                delivery_tracked: self
                                    .process
                                    .as_ref()
                                    .is_some_and(|process| process.tracks_prompt_delivery(mode)),
                                result_emitted: false,
                                harness,
                                project: self.project.clone(),
                                mode,
                                message: message.clone(),
                                display_message: display_message.clone(),
                                invocation: invocation.clone(),
                                images: images.clone(),
                            },
                        );
                    }
                    Err(error) => {
                        zlog::warn!("Prompt dispatch failed: {error}");
                        self.emit_prompt_result(
                            Some(&submission_id),
                            &target,
                            PromptOutcome::DeliveryUnknown,
                        );
                        self.save_outbox_for_recovery(
                            outbox_id,
                            Some(&submission_id),
                            Some(QueuedPrompt {
                                id: outbox_id,
                                submission_id: Some(submission_id.clone()),
                                target,
                                harness,
                                project: self.project.clone(),
                                backend_session_id: self.session_id.clone(),
                                session: self.active_session.clone(),
                                mode,
                                message,
                                display_message,
                                invocation,
                                images,
                            }),
                        );
                        self.publish();
                    }
                }
                return;
            }
            self.queued_prompts.push_back(QueuedPrompt {
                id: outbox_id,
                submission_id: Some(submission_id),
                target,
                harness,
                project: self.project.clone(),
                backend_session_id: bound_session
                    .as_ref()
                    .map(|session| session.id.clone())
                    .or_else(|| self.session_id.clone()),
                session: bound_session
                    .map(|session| session.path)
                    .or_else(|| self.snapshot.selected_session.clone()),
                mode,
                message,
                display_message,
                invocation,
                images,
            });
            return;
        }
        self.snapshot.pending_question = None;
        let native_invocation = self
            .host
            .contains_invocation(&message, &self.snapshot.commands);
        let conversation = conversation_mut(&mut self.snapshot);
        let item = (mode == PromptMode::Normal && !was_running).then(|| {
            match (display_message.as_ref(), invocation.as_ref()) {
                (Some(display), Some(invocation)) => conversation
                    .push_local_invocation_with_prompt_images(
                        display.clone(),
                        &images,
                        invocation.clone(),
                    ),
                _ => conversation.push_local_user_with_prompt_images(
                    message.clone(),
                    &images,
                    native_invocation,
                ),
            }
        });
        conversation.begin_run();
        self.snapshot.status = "Working".into();
        self.pending_prompt = Some(PendingPrompt {
            submission_id: Some(submission_id),
            target,
            outbox_id: Some(outbox_id),
            item,
            phase: PromptPhase::Waiting(PromptInput {
                mode,
                message,
                display_message,
                invocation,
                images,
            }),
        });
        self.publish();
        self.dispatch_prompt(bound_session);
    }

    #[cfg(test)]
    pub(super) fn send_prompt(
        &mut self,
        target: String,
        mode: PromptMode,
        message: String,
        images: Vec<PromptImage>,
        allow_while_running: bool,
    ) {
        self.send_prompt_for_submission(
            uuid::Uuid::new_v4().to_string(),
            target,
            mode,
            message,
            images,
            allow_while_running,
        );
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn send_prompt_with_presentation(
        &mut self,
        target: String,
        mode: PromptMode,
        message: String,
        display_message: Option<String>,
        invocation: Option<String>,
        images: Vec<PromptImage>,
        allow_while_running: bool,
    ) {
        self.send_prompt_with_presentation_for_submission(
            uuid::Uuid::new_v4().to_string(),
            target,
            mode,
            message,
            None,
            display_message,
            invocation,
            images,
            allow_while_running,
        );
    }

    pub(super) fn deliver_queued(&mut self, prompt: QueuedPrompt) {
        if !self.can_deliver_queued(prompt.mode) {
            self.queued_prompts.push_back(prompt);
            return;
        }
        let bound_session = self.queued_prompt_target(&prompt);
        self.project = prompt.project;
        self.snapshot.project = self.project.clone();
        self.snapshot.selected_session = prompt.session.clone();
        let native_invocation = self
            .host
            .contains_invocation(&prompt.message, &self.snapshot.commands);
        let conversation = conversation_mut(&mut self.snapshot);
        let item = (prompt.mode == PromptMode::Normal).then(|| {
            match (&prompt.display_message, &prompt.invocation) {
                (Some(display), Some(invocation)) => conversation
                    .push_local_invocation_with_prompt_images(
                        display.clone(),
                        &prompt.images,
                        invocation.clone(),
                    ),
                _ => conversation.push_local_user_with_prompt_images(
                    prompt.message.clone(),
                    &prompt.images,
                    native_invocation,
                ),
            }
        });
        conversation.begin_run();
        self.snapshot.status = "Working".into();
        self.pending_prompt = Some(PendingPrompt {
            submission_id: prompt.submission_id,
            target: prompt.target,
            outbox_id: Some(prompt.id),
            item,
            phase: PromptPhase::Waiting(PromptInput {
                mode: prompt.mode,
                message: prompt.message,
                display_message: prompt.display_message,
                invocation: prompt.invocation,
                images: prompt.images,
            }),
        });
        self.publish();
        match bound_session {
            Ok(target) => self.dispatch_prompt(target),
            Err(error) => self.fail(error),
        }
    }

    fn queued_prompt_target(
        &self,
        prompt: &QueuedPrompt,
    ) -> Result<Option<crate::sessions::SessionTarget>, String> {
        if self.process.is_some() && !self.snapshot.history_preview {
            return Ok(None);
        }
        if let Some(path) = &prompt.session {
            return Ok(Some(crate::sessions::SessionTarget {
                harness: prompt.harness,
                id: prompt
                    .backend_session_id
                    .clone()
                    .unwrap_or_else(|| path.to_string_lossy().into_owned()),
                path: path.clone(),
            }));
        }
        self.session_repository()?.pending_prompt_target(prompt.id)
    }

    pub(super) fn cancel_outbox_or_park(&mut self, id: i64) -> bool {
        let result = self
            .state
            .as_ref()
            .ok_or("State unavailable".to_owned())
            .and_then(|state| state.with(|store| store.reject_queued_prompt(id)));
        if let Err(error) = result {
            zlog::error!("Could not cancel unsent prompt {id}: {error}");
            self.park_pending_outbox(id);
            return false;
        }
        true
    }

    pub(super) fn settle_deferred_prompt(&mut self) {
        let Some(pending) = self.pending_prompt.as_ref() else {
            return;
        };
        let Some(input) = pending.waiting() else {
            return;
        };
        let outbox_id = pending.outbox_id;
        let fallback = outbox_id
            .zip(self.harness)
            .map(|(id, harness)| QueuedPrompt {
                id,
                submission_id: pending.submission_id.clone(),
                target: pending.target.clone(),
                harness,
                project: self.project.clone(),
                session: self.active_session.clone(),
                backend_session_id: self.session_id.clone(),
                mode: input.mode,
                message: input.message.clone(),
                display_message: input.display_message.clone(),
                invocation: input.invocation.clone(),
                images: input.images.clone(),
            });
        self.settle_unsent_prompt(outbox_id, fallback);
    }

    fn settle_unsent_prompt(
        &mut self,
        outbox_id: Option<i64>,
        fallback: Option<QueuedPrompt>,
    ) -> PromptOutcome {
        let submission_id = self
            .pending_prompt
            .as_ref()
            .and_then(|prompt| prompt.submission_id.clone());
        let outcome =
            self.settle_undelivered_outbox(outbox_id, submission_id.as_deref(), false, fallback);
        if let Some(prompt) = &self.pending_prompt {
            self.emit_prompt_result(prompt.submission_id.as_deref(), &prompt.target, outcome);
        }
        self.finish_current_prompt(true);
        let running = self
            .active_snapshot()
            .session
            .as_ref()
            .is_some_and(|session| session.is_streaming);
        conversation_mut(self.active_snapshot_mut()).running = running;
        outcome
    }

    fn finish_unsent_prompt(&mut self, outbox_id: Option<i64>, error: String) {
        if self.settle_unsent_prompt(outbox_id, None) == PromptOutcome::RejectedBeforeAcceptance {
            let snapshot = self.active_snapshot_mut();
            conversation_mut(snapshot).push_local_error("Prompt not sent", error);
            snapshot.status = "Prompt not sent".into();
        } else if !self.active_snapshot().conversation.running {
            self.active_snapshot_mut().status = "Done".into();
        }
        self.publish();
    }

    pub(super) fn can_deliver_queued(&self, mode: PromptMode) -> bool {
        if self.pending_prompt.is_some() {
            return false;
        }
        if mode != PromptMode::Normal {
            return true;
        }
        let snapshot = self.active_snapshot();
        !self.normal_prompt_in_flight
            && !snapshot.conversation.running
            && !snapshot.conversation.compacting
            && !snapshot.conversation.retrying
            && snapshot.pending_question.is_none()
    }

    fn dispatch_prompt(&mut self, bound_session: Option<crate::sessions::SessionTarget>) {
        let Some(pending) = self.pending_prompt.as_ref() else {
            return;
        };
        let Some(input) = pending.waiting() else {
            return;
        };
        let outbox_id = pending.outbox_id;
        let mode = input.mode;
        if let Some(error) = self
            .pending_session_controls
            .selection_error()
            .map(str::to_owned)
        {
            self.finish_unsent_prompt(
                outbox_id,
                format!(
                    "Check the selected model, effort, or service tier before sending: {error}"
                ),
            );
            return;
        }
        let start_process = self.snapshot.history_preview || self.process.is_none();
        if start_process
            || !self.startup_state_loaded
            || !self.startup_history_loaded
            || self.pending_session_controls.selection_pending()
        {
            if start_process {
                let session = if let Some(target) = bound_session {
                    if self.harness != Some(target.harness) {
                        self.fail("The prompt belongs to another backend".into());
                        return;
                    }
                    self.session_id = Some(target.id);
                    self.bind_external_session_identity(&target.path);
                    Some(target.path)
                } else {
                    self.snapshot.selected_session.clone()
                };
                self.start_process(session);
            }
            return;
        }
        if self.active_session.is_none() {
            let error = format!("{} did not provide a session locator", self.backend_name());
            self.finish_unsent_prompt(outbox_id, error);
            return;
        }
        if let Some(id) = outbox_id
            && let Some(state) = &self.state
            && let Err(error) = state.with(|store| agents::begin_prompt(store, id))
        {
            self.finish_unsent_prompt(Some(id), error);
            return;
        }
        let was_running = self
            .active_snapshot()
            .session
            .as_ref()
            .is_some_and(|state| state.is_streaming);
        let input = self.deferred_prompt().expect("waiting prompt");
        let title_prompt = self
            .should_generate_automatic_title(mode, was_running)
            .then(|| input.message.clone());
        let request = SessionCommand::Prompt {
            mode,
            message: input.message.clone(),
            images: input.images.clone(),
        };
        let delivery_tracked = self
            .process
            .as_ref()
            .is_some_and(|process| process.tracks_prompt_delivery(mode));
        match self.process.as_mut().map(|process| process.send(request)) {
            Some(Ok(id)) => {
                if let Some(outbox_id) = outbox_id {
                    self.save_prompt_dispatch(outbox_id, &id);
                }
                if let Some(item) = self
                    .pending_prompt
                    .as_ref()
                    .and_then(|prompt| prompt.item.clone())
                {
                    conversation_mut(self.active_snapshot_mut())
                        .bind_submitted_prompt_with_evidence(&id, &item, delivery_tracked);
                }
                self.pending_prompt
                    .as_mut()
                    .expect("waiting prompt")
                    .mark_dispatched(id, delivery_tracked);
                self.normal_prompt_in_flight |= mode == PromptMode::Normal;
                if let Some(prompt) = title_prompt {
                    self.start_auto_title_generation(prompt);
                }
            }
            Some(Err(error)) => {
                self.finish_unsent_prompt(outbox_id, error);
            }
            None => {
                self.release_pending_outbox();
                self.finish_current_prompt(true);
                self.normal_prompt_in_flight = false;
                let running = self
                    .active_snapshot()
                    .session
                    .as_ref()
                    .is_some_and(|session| session.is_streaming);
                conversation_mut(self.active_snapshot_mut()).running = running;
                if !running {
                    self.snapshot.status = "Done".into();
                }
                if self.parked_snapshot.is_none() {
                    self.publish();
                }
            }
        }
    }

    fn save_prompt_dispatch(&self, outbox_id: i64, request_id: &str) {
        if let Some(state) = self.state.as_ref()
            && let Err(error) =
                state.with(|store| store.record_prompt_dispatch(outbox_id, request_id))
        {
            zlog::error!("Save prompt dispatch {outbox_id}: {error}");
        }
    }

    fn should_generate_automatic_title(&self, mode: PromptMode, was_running: bool) -> bool {
        mode == PromptMode::Normal
            && !was_running
            && self.title_generation.new_session
            && self.startup_state_loaded
            && self.startup_history_loaded
            && self
                .active_snapshot()
                .session
                .as_ref()
                .is_some_and(|state| state.message_count == 0 && state.session_name.is_none())
            && !self.title_generation.in_flight
            && agents::supports_auto_title_generation(self.harness)
    }

    pub(super) fn reject_prompt(&mut self, submission_id: &str, target: &str, message: String) {
        conversation_mut(&mut self.snapshot).push_local_error("Prompt not sent", message);
        self.snapshot.status = "Prompt not sent".into();
        self.emit_prompt_result(
            (!submission_id.is_empty()).then_some(submission_id),
            target,
            PromptOutcome::RejectedBeforeAcceptance,
        );
        self.publish();
    }

    pub(super) fn emit_prompt_result(
        &self,
        submission_id: Option<&str>,
        target: &str,
        mut outcome: PromptOutcome,
    ) {
        let session = self.active_session.clone();
        if outcome == PromptOutcome::Accepted && session.is_none() {
            outcome = PromptOutcome::RejectedBeforeAcceptance;
        }
        let _ = self.event_tx.send(RuntimeEvent::PromptResult {
            submission_id: submission_id.map(str::to_owned),
            target: target.to_owned(),
            outcome,
            session,
        });
    }

    pub(super) fn maybe_send_deferred_prompt(&mut self) {
        self.send_resumed_commands();
        if !self.startup_state_loaded
            || !self.startup_history_loaded
            || self.pending_session_controls.selection_pending()
            || self.pending_session_controls.selection_error().is_some()
        {
            return;
        }
        if self.deferred_prompt().is_none()
            && self
                .queued_prompts
                .front()
                .is_some_and(|prompt| self.can_deliver_queued(prompt.mode))
            && let Some(prompt) = self.queued_prompts.pop_front()
        {
            self.deliver_queued(prompt);
        }
        if let Some(prompt) = self.deferred_prompt().cloned() {
            if prompt.mode == PromptMode::Normal
                && self
                    .pending_prompt
                    .as_ref()
                    .is_some_and(|pending| pending.item.is_none())
            {
                let optimistic = match (&prompt.display_message, &prompt.invocation) {
                    (Some(display), Some(invocation)) => {
                        conversation_mut(self.active_snapshot_mut())
                            .push_local_invocation_with_prompt_images(
                                display.clone(),
                                &prompt.images,
                                invocation.clone(),
                            )
                    }
                    _ => {
                        let invocation = self
                            .host
                            .contains_invocation(&prompt.message, &self.active_snapshot().commands);
                        conversation_mut(self.active_snapshot_mut())
                            .push_local_user_with_prompt_images(
                                prompt.message.clone(),
                                &prompt.images,
                                invocation,
                            )
                    }
                };
                self.pending_prompt.as_mut().expect("waiting prompt").item = Some(optimistic);
            }
            let snapshot = self.active_snapshot_mut();
            conversation_mut(snapshot).begin_run();
            snapshot.status = "Working".into();
            if self.snapshot.history_preview
                && let Some(snapshot) = self.parked_snapshot.take()
            {
                self.snapshot = snapshot;
            }
            self.dispatch_prompt(None);
        }
    }

    pub(super) fn cancel_deferred_prompt(&mut self) {
        if self.deferred_prompt().is_none() {
            return;
        }
        let prompt = self.pending_prompt.as_ref().expect("waiting prompt");
        if let Some(outbox_id) = prompt.outbox_id
            && let Some(state) = &self.state
            && let Err(error) = state.with(|store| store.cancel_queued_prompts(&[outbox_id]))
        {
            zlog::error!("Save deferred prompt cancellation: {error}");
            return;
        }
        self.release_pending_outbox();
        if let Some(prompt) = &self.pending_prompt {
            self.emit_prompt_result(
                prompt.submission_id.as_deref(),
                &prompt.target,
                PromptOutcome::Cancelled,
            );
        }
        self.finish_current_prompt(true);
        let running = self
            .active_snapshot()
            .session
            .as_ref()
            .is_some_and(|session| session.is_streaming);
        conversation_mut(self.active_snapshot_mut()).running = running;
        self.snapshot.status = "Stopped".into();
        self.publish();
    }
}
