use super::prompt_receipts::RetiredPrompt;
use super::*;
use crate::agents::{SessionHistory, SessionResponsePayload as Payload};

pub(super) fn stable_session_stats(previous: &Value, next: Value, running: bool) -> Value {
    let meaningful_context = context_usage_is_meaningful(&next);
    let mut next = match next {
        Value::Object(next) => next,
        Value::Null => return previous.clone(),
        other => return other,
    };
    for key in ["tokens", "totalCost"] {
        if !next.contains_key(key)
            && let Some(value) = previous.get(key)
        {
            next.insert(key.into(), value.clone());
        }
    }
    let context_known = next.get("contextUsage").is_some_and(|context| {
        context.get("tokens").and_then(Value::as_u64).is_some()
            || context
                .get("percent")
                .and_then(Value::as_f64)
                .is_some_and(f64::is_finite)
    });
    if !context_known || (running && !meaningful_context) {
        if let Some(context) = previous
            .get("contextUsage")
            .filter(|_| !running || context_usage_is_meaningful(previous))
        {
            next.insert("contextUsage".into(), context.clone());
        } else {
            next.remove("contextUsage");
        }
    }
    Value::Object(next)
}

fn context_usage_is_meaningful(stats: &Value) -> bool {
    let Some(context) = stats.get("contextUsage") else {
        return false;
    };
    context
        .get("tokens")
        .and_then(Value::as_u64)
        .is_some_and(|tokens| tokens > 0)
        || context
            .get("percent")
            .and_then(Value::as_f64)
            .is_some_and(|percent| percent.is_finite() && percent > 0.0)
}

pub(super) fn historical_context_stats(messages: &[Value], models: &[Model]) -> Value {
    let Some(message) = messages.iter().rev().find(|message| {
        message.get("role").and_then(Value::as_str) == Some("assistant")
            && !matches!(
                message.get("stopReason").and_then(Value::as_str),
                Some("aborted" | "error")
            )
    }) else {
        return Value::Null;
    };
    let Some(usage) = message.get("usage") else {
        return Value::Null;
    };
    let tokens = usage
        .get("totalTokens")
        .and_then(Value::as_u64)
        .filter(|tokens| *tokens > 0)
        .or_else(|| {
            ["input", "output", "cacheRead", "cacheWrite"]
                .iter()
                .try_fold(0_u64, |total, key| {
                    total.checked_add(usage.get(*key)?.as_u64()?)
                })
                .filter(|tokens| *tokens > 0)
        });
    let Some(tokens) = tokens else {
        return Value::Null;
    };
    let provider = message.get("provider").and_then(Value::as_str);
    let model_id = message.get("model").and_then(Value::as_str);
    let context_window = models
        .iter()
        .find(|model| {
            Some(model.provider.as_str()) == provider && Some(model.id.as_str()) == model_id
        })
        .map(|model| model.context_window)
        .filter(|window| *window > 0);
    let mut context = json!({"tokens": tokens});
    if let Some(context_window) = context_window {
        context["contextWindow"] = context_window.into();
        context["percent"] = (tokens as f64 * 100.0 / context_window as f64).into();
    }
    json!({"contextUsage": context})
}

pub(super) fn update_context_from_event(stats: &mut Value, event: &Value) -> bool {
    let usage = event
        .get("usage")
        .or_else(|| event.pointer("/message/usage"));
    let tokens = event
        .get("contextUsed")
        .and_then(Value::as_u64)
        .or_else(|| {
            let usage = usage?;
            usage
                .get("totalTokens")
                .and_then(Value::as_u64)
                .filter(|tokens| *tokens > 0)
                .or_else(|| {
                    ["input", "output", "cacheRead", "cacheWrite"]
                        .iter()
                        .try_fold(0_u64, |total, key| {
                            total.checked_add(usage.get(*key)?.as_u64()?)
                        })
                        .filter(|tokens| *tokens > 0)
                })
        });
    let Some(tokens) = tokens else {
        return false;
    };
    let current_window = stats
        .pointer("/contextUsage/contextWindow")
        .and_then(Value::as_u64)
        .filter(|window| *window > 0);
    let Some(context_window) = event
        .get("contextWindow")
        .and_then(Value::as_u64)
        .filter(|window| *window > 0)
        .or(current_window)
    else {
        return false;
    };
    let percent = tokens as f64 * 100.0 / context_window as f64;
    if stats
        .pointer("/contextUsage/tokens")
        .and_then(Value::as_u64)
        == Some(tokens)
        && current_window == Some(context_window)
        && stats
            .pointer("/contextUsage/percent")
            .and_then(Value::as_f64)
            == Some(percent)
    {
        return false;
    }
    stats["contextUsage"]["tokens"] = tokens.into();
    stats["contextUsage"]["contextWindow"] = context_window.into();
    stats["contextUsage"]["percent"] = percent.into();
    true
}

pub(super) fn update_tokens_from_event(stats: &mut Value, event: &Value) -> bool {
    let Some(tokens) = event.get("sessionUsage").filter(|tokens| {
        ["input", "output", "cacheRead", "cacheWrite", "totalTokens"]
            .iter()
            .all(|key| tokens.get(*key).and_then(Value::as_u64).is_some())
    }) else {
        return false;
    };
    if stats.get("tokens") == Some(tokens) {
        return false;
    }
    stats["tokens"] = tokens.clone();
    true
}

impl RuntimeOwner {
    fn update_running_from_backend(&mut self, prompt_active: bool) -> bool {
        let active = self.backend_activity.turn.is_active();
        let conversation = conversation_mut(self.active_snapshot_mut());
        conversation.running = prompt_active || (active && !conversation.waiting);
        active
    }

    pub(super) fn apply_response(&mut self, response: crate::agents::SessionResponse) {
        if matches!(response.operation(), SessionOperation::Prompt(_))
            && let Some(id) = response.id.as_deref()
            && self.retired_prompts.contains_key(id)
        {
            if response.result.is_ok() {
                self.reconcile_retired_prompt(id, false);
            }
            return;
        }
        let operation = response.operation();
        if operation == SessionOperation::Rename && self.apply_rename_response(&response) {
            return;
        }
        if matches!(
            operation,
            SessionOperation::Abort | SessionOperation::ApplySteering
        ) && let Err(error) = &response.result
        {
            zlog::debug!("Signal was not applied: {}", error.message);
            return;
        }
        let success = response.result.is_ok();
        if matches!(operation, SessionOperation::Prompt(_))
            && response.result.as_ref().is_err_and(|error| {
                error.kind == crate::agents::SessionResponseErrorKind::Cancelled
            })
            && response.id.as_deref() != self.pending_request_id()
            && !response
                .id
                .as_ref()
                .is_some_and(|id| self.pending_queued_prompts.contains_key(id))
        {
            return;
        }
        if matches!(operation, SessionOperation::Prompt(_))
            && let Some(request_id) = response.id.as_deref()
            && let Some(pending) = self.pending_queued_prompts.remove(request_id)
        {
            let outcome = self.settle_prompt_response(
                &response,
                RetiredPrompt {
                    outbox_id: Some(pending.outbox_id),
                    target: pending.target.clone(),
                    session: pending.session.clone(),
                    delivery_tracked: pending.delivery_tracked,
                    submission_id: Some(pending.submission_id.clone()),
                    delivered: pending.result_emitted,
                },
                Some(&pending),
            );
            if outcome.is_none() {
                self.pending_queued_prompts
                    .insert(request_id.to_owned(), pending);
            }
            if self.parked_snapshot.is_none() {
                self.publish();
            }
            return;
        }
        if operation == SessionOperation::SelectModel {
            self.pending_session_controls.model_response(&response);
            if !success && !self.pending_session_controls.model_pending() {
                self.active_snapshot_mut().pending_initial_model = false;
                self.settle_deferred_prompt();
                self.send(SessionCommand::LoadState);
            }
            self.maybe_send_pending_session_controls();
        }
        if operation == SessionOperation::SelectServiceTier {
            self.pending_session_controls.tier_response(&response);
            if !success && !self.pending_session_controls.service_tier_pending() {
                self.active_snapshot_mut().pending_initial_service_tier = false;
                self.settle_deferred_prompt();
                self.send(SessionCommand::LoadState);
            }
        }
        if operation == SessionOperation::SelectReasoning {
            let selected = self.pending_session_controls.thinking_response(&response);
            if let Some(level) = selected
                && let Some(state) = self.active_snapshot_mut().session.as_mut()
            {
                state.thinking_level = level;
            }
            if !success && !self.pending_session_controls.thinking_pending() {
                self.settle_deferred_prompt();
                self.send(SessionCommand::LoadState);
            }
        }
        let is_prompt_response = matches!(operation, SessionOperation::Prompt(_))
            && response.id.is_some()
            && response.id.as_deref() == self.pending_request_id();
        let prompt_was_delivered = is_prompt_response
            && self
                .pending_prompt
                .as_ref()
                .is_some_and(PendingPrompt::delivered);
        if is_prompt_response {
            let Some(outcome) = self.settle_prompt_response(
                &response,
                self.pending_prompt
                    .as_ref()
                    .expect("matched prompt")
                    .receipt(self.active_session.clone()),
                None,
            ) else {
                return;
            };
            let rollback = outcome != crate::agents::PromptOutcome::Accepted;
            if rollback {
                self.normal_prompt_in_flight = false;
                self.invalidate_auto_title_generation();
            }
            self.finish_current_prompt(rollback);
            if outcome == crate::agents::PromptOutcome::DeliveryUnknown {
                if !self.update_running_from_backend(false) {
                    self.active_snapshot_mut().status = "Done".into();
                }
                if self.parked_snapshot.is_none() {
                    self.publish();
                }
                return;
            }
        }
        if prompt_was_delivered && response.result.is_err() {
            if self.parked_snapshot.is_none() {
                self.publish();
            }
            return;
        }
        if let Err(error) = &response.result {
            if is_prompt_response
                && error.kind == crate::agents::SessionResponseErrorKind::Cancelled
            {
                if !self.update_running_from_backend(false) {
                    self.active_snapshot_mut().status = "Stopped".into();
                    self.active_snapshot_mut().last_outcome = Some(SessionOutcome::Stopped);
                    self.publish_session_metadata();
                }
                self.maybe_send_deferred_prompt();
                if self.parked_snapshot.is_none() {
                    self.publish();
                }
                return;
            }
            let startup_query = matches!(
                operation,
                SessionOperation::LoadState | SessionOperation::LoadHistory
            );
            if (operation == SessionOperation::LoadState && !self.startup_state_loaded)
                || (operation == SessionOperation::LoadHistory && !self.startup_history_loaded)
            {
                for request in self.idle_retirement.queued_renames.drain(..) {
                    let _ = self
                        .event_tx
                        .send(request.result(Err(error.message.clone())));
                }
            }
            let blocks_resume = self.deferred_prompt().is_some() && startup_query;
            let blocks_session_command_resume =
                !self.pending_session_controls.is_empty() && startup_query;
            if error.kind == crate::agents::SessionResponseErrorKind::Cancelled
                && (startup_query || operation == SessionOperation::LoadUsage)
                && !blocks_resume
                && !blocks_session_command_resume
            {
                return;
            }
            if blocks_session_command_resume {
                let details = format!("{operation:?}: {}", error.message);
                self.fail_session_control_resume("Command not sent", "Command not sent", details);
                return;
            }
            let snapshot = self.active_snapshot_mut();
            conversation_mut(snapshot).push_local_error(
                "Command failed",
                format!("{operation:?}: {}", error.message),
            );
            snapshot.status = "Command failed".into();
            if blocks_resume {
                self.settle_deferred_prompt();
                if let Some(snapshot) = self.parked_snapshot.take() {
                    self.snapshot = snapshot;
                }
            }
            if is_prompt_response {
                self.update_running_from_backend(false);
                self.maybe_send_deferred_prompt();
                if self.backend_activity.turn == ActivityObservation::Sampled {
                    self.send(SessionCommand::LoadState);
                }
            }
            if self.parked_snapshot.is_none() {
                self.publish();
            }
            return;
        }
        let Ok(payload) = response.result else { return };
        match payload {
            Payload::LoadState(state) => {
                let model_change_sent = !self.pending_session_controls.model_pending();
                let tier_change_sent = !self.pending_session_controls.service_tier_pending();
                let normal_prompt_active = self.normal_prompt_in_flight
                    || self
                        .deferred_prompt()
                        .is_some_and(|prompt| prompt.mode == PromptMode::Normal);
                let selected_session = state
                    .session_file
                    .as_ref()
                    .map(PathBuf::from)
                    .map(|path| crate::sessions::normalize_session_path(&path))
                    .or_else(|| self.active_session.clone());
                self.active_snapshot_mut().observed_service_tier = state.service_tier.clone();
                if let Some(path) = &selected_session {
                    if let Err(error) =
                        self.save_observed_facts(path, self.unbound_prompt_draft.as_deref())
                    {
                        if self.unbound_prompt_draft.is_some() {
                            self.fail(format!("Bind new chat to its session: {error}"));
                            return;
                        }
                        zlog::warn!("Save session facts: {error}");
                    }
                    if let (Some(capture), Some(store)) = (&mut self.live_transcript, &self.state) {
                        capture.bind(path, store);
                    }
                    self.unbound_prompt_draft = None;
                }
                if !state.session_id.is_empty() {
                    self.session_id = Some(state.session_id.clone());
                }
                self.active_session = selected_session.clone();
                self.backend_activity.turn.sample(state.is_streaming);
                self.backend_activity.compaction.sample(state.is_compacting);
                self.update_running_from_backend(normal_prompt_active);
                let snapshot = self.active_snapshot_mut();
                snapshot.selected_session = selected_session;
                snapshot.session = Some(*state);
                let model_confirmed = snapshot
                    .session
                    .as_ref()
                    .and_then(|session| session.model.as_ref())
                    .zip(snapshot.prefill_model.as_ref())
                    .is_some_and(|(current, requested)| {
                        let current = snapshot.catalog_model(current);
                        current.provider == requested.provider && current.id == requested.id
                    });
                if snapshot.pending_initial_model && model_change_sent && model_confirmed {
                    snapshot.pending_initial_model = false;
                }
                if snapshot.pending_initial_service_tier
                    && tier_change_sent
                    && snapshot
                        .session
                        .as_ref()
                        .and_then(|session| session.service_tier.as_ref())
                        == snapshot.prefill_service_tier.as_ref()
                {
                    snapshot.pending_initial_service_tier = false;
                }
                snapshot.status =
                    if snapshot.conversation.waiting && !snapshot.conversation.running {
                        "Waiting"
                    } else {
                        "Ready"
                    }
                    .into();
                self.startup_state_loaded = true;
                self.active_snapshot_mut().document_ready |= self.startup_history_loaded;
                self.send_session_metadata();
            }
            Payload::LoadHistory(history) => {
                if let SessionHistory::Replace {
                    messages,
                    prompt_deliveries,
                } = history
                {
                    let mut messages = Arc::new(messages);
                    if let Some(capture) = &mut self.live_transcript {
                        capture.replace_startup_history(&messages);
                    }
                    if let (Some(state), Some(path), Some(harness)) =
                        (&self.state, self.active_session.as_deref(), self.harness)
                    {
                        let _ = history::annotate_session_prompts(
                            state,
                            farcaster_storage::TranscriptSession {
                                harness,
                                path,
                                project: &self.project,
                                profile_id: self.process_command.profile_id.as_deref(),
                            },
                            prompt_deliveries.as_ref(),
                            &mut messages,
                        );
                    }
                    self.reconcile_saved_prompts();
                    let harness = self.harness;
                    let conversation = conversation_mut(self.active_snapshot_mut());
                    conversation.set_backend(harness);
                    conversation.replace_history(&messages);
                    if let Some(prompt) = &mut self.pending_prompt {
                        if prompt.waiting().is_some() {
                            if let Some(item) = prompt.item.clone() {
                                let conversation = conversation_mut(self.active_snapshot_mut());
                                conversation.append_local_user(item);
                                conversation.begin_run();
                            }
                        } else {
                            prompt.item = None;
                        }
                    }
                }
                self.startup_history_loaded = true;
                self.active_snapshot_mut().document_ready |= self.startup_state_loaded;
                self.publish_session_metadata();
            }
            Payload::ListModels(models) => self.active_snapshot_mut().models = models,
            Payload::ListReasoningLevels(levels) => {
                self.active_snapshot_mut().thinking_levels = levels
            }
            Payload::ListModes { modes, selected } => {
                let snapshot = self.active_snapshot_mut();
                snapshot.modes = modes;
                snapshot.selected_mode = selected;
            }
            Payload::LoadUsage(usage) => {
                let running = self.active_snapshot().conversation.running;
                let previous = self.active_snapshot().stats.clone();
                let resuming = self.resumed_usage_pending;
                let mut next = json!(usage);
                if usage.tokens.total_tokens > 0 || context_usage_is_meaningful(&next) {
                    self.resumed_usage_pending = false;
                }
                if resuming
                    && usage.tokens.total_tokens == 0
                    && previous
                        .pointer("/tokens/totalTokens")
                        .and_then(Value::as_u64)
                        .is_some_and(|total| total > 0)
                {
                    next["tokens"] = previous["tokens"].clone();
                    if let Some(cost) = previous.get("totalCost") {
                        next["totalCost"] = cost.clone();
                    }
                }
                self.active_snapshot_mut().stats =
                    stable_session_stats(&previous, next, running || resuming);
                self.publish_session_metadata();
            }
            Payload::ListCommands(commands) => self.active_snapshot_mut().commands = commands,
            Payload::SelectModel(model) => {
                if let Some(state) = self.active_snapshot_mut().session.as_mut() {
                    state.model = Some(model);
                }
                self.send(SessionCommand::ListReasoningLevels);
                self.send(SessionCommand::LoadState);
                self.send(SessionCommand::LoadUsage);
            }
            Payload::SelectReasoning | Payload::SelectServiceTier => {
                self.send(SessionCommand::LoadState);
            }
            Payload::SelectMode => {
                self.send(SessionCommand::ListModes);
                self.send(SessionCommand::LoadState);
            }
            Payload::Prompt(_) => {
                self.active_snapshot_mut().status = "Accepted".into();
                self.send(SessionCommand::LoadState);
            }
            Payload::Abort => {
                self.active_snapshot_mut().status = "Stopping".into();
                self.active_snapshot_mut().run_outcome = Some(SessionOutcome::Stopped);
            }
            Payload::Compact => self.send(SessionCommand::LoadState),
            Payload::Rename => {
                self.active_snapshot_mut().status = "Session named".into();
                self.send(SessionCommand::LoadState);
                self.publish_session_metadata();
            }
            Payload::ExportHtml { path } => {
                self.active_snapshot_mut().status = format!("Exported to {path}");
            }
            _ => {}
        }
        if matches!(
            operation,
            SessionOperation::LoadState | SessionOperation::LoadHistory
        ) {
            self.maybe_send_pending_session_controls();
            self.maybe_send_deferred_prompt();
        }
        if self.parked_snapshot.is_none() {
            self.publish();
        }
    }
}

pub(super) fn update_session_goal_from_event(
    goal: &mut Option<crate::agents::SessionGoal>,
    kind: &SessionActivityKind,
    event: &Value,
) -> bool {
    if kind != &SessionActivityKind::SessionGoalChanged {
        return false;
    }
    let Some(value) = event.get("goal") else {
        return false;
    };
    let Ok(updated) = serde_json::from_value::<Option<crate::agents::SessionGoal>>(value.clone())
    else {
        return false;
    };
    if *goal == updated {
        return false;
    }
    *goal = updated;
    true
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
