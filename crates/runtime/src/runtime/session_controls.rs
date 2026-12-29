use super::*;
use crate::agents::Backend;
use farcaster_storage::SessionControlSelection;

#[derive(Default)]
pub(super) struct PendingSessionControls {
    model: Option<(String, String)>,
    thinking: Option<Option<String>>,
    service_tier: Option<String>,
    model_requests: std::collections::HashSet<String>,
    sent_model: Option<(String, String)>,
    model_error: Option<String>,
    thinking_requests: std::collections::HashSet<String>,
    sent_thinking: Option<Option<String>>,
    thinking_error: Option<String>,
    tier_requests: std::collections::HashSet<String>,
    sent_tier: Option<String>,
    tier_error: Option<String>,
    pub(super) restore_preview: bool,
}

impl PendingSessionControls {
    pub(super) fn apply_local_selection(&self, snapshot: &mut RuntimeSnapshot) {
        if let Some(identity) = &self.model {
            if snapshot
                .prefill_model
                .as_ref()
                .is_none_or(|model| (&model.provider, &model.id) != (&identity.0, &identity.1))
            {
                snapshot.prefill_model =
                    HarnessConfigurationStore::history_model(&snapshot.models, Some(identity));
            }
            snapshot.pending_initial_model = true;
        }
        if let Some(level) = &self.thinking {
            snapshot.prefill_thinking_level = level.clone();
            if let Some(session) = snapshot.session.as_mut() {
                session.thinking_level = level.clone();
            }
        }
        if let Some(tier) = &self.service_tier {
            snapshot.prefill_service_tier = Some(tier.clone());
            snapshot.pending_initial_service_tier = true;
        }
    }

    pub(super) fn restore_selection(&mut self, model: Option<&Model>, effort: Option<&str>) {
        if !self.model_pending()
            && let Some(model) = model
        {
            self.set(SessionControl::Model(
                model.provider.clone(),
                model.id.clone(),
            ));
        }
        if !self.thinking_pending()
            && let Some(effort) = effort
        {
            self.set(SessionControl::Thinking(Some(effort.to_owned())));
        }
    }

    fn clear_service_tier(&mut self) {
        self.service_tier = None;
        self.tier_error = None;
    }

    fn retain_supported_service_tier(&mut self, supports: impl Fn(&str) -> bool) {
        if self
            .service_tier
            .as_deref()
            .is_some_and(|tier| !supports(tier))
        {
            self.clear_service_tier();
        }
        if self
            .sent_tier
            .as_deref()
            .is_some_and(|tier| !supports(tier))
        {
            self.sent_tier = None;
            self.tier_requests.clear();
            self.tier_error = None;
        }
    }

    pub(super) fn launched_service_tier(&mut self, tier: &str) {
        if self.service_tier.as_deref() == Some(tier) {
            self.clear_service_tier();
        }
    }

    pub(super) fn model_pending(&self) -> bool {
        self.model.is_some() || !self.model_requests.is_empty()
    }

    pub(super) fn service_tier_pending(&self) -> bool {
        self.service_tier.is_some() || !self.tier_requests.is_empty()
    }

    pub(super) fn thinking_pending(&self) -> bool {
        self.thinking.is_some() || !self.thinking_requests.is_empty()
    }

    pub(super) fn selection_pending(&self) -> bool {
        self.model_pending() || self.thinking_pending() || self.service_tier_pending()
    }

    pub(super) fn selection_error(&self) -> Option<&str> {
        self.model_error
            .as_deref()
            .or(self.thinking_error.as_deref())
            .or(self.tier_error.as_deref())
    }

    pub(super) fn model_sent(&mut self, id: String, model: (String, String)) {
        self.model_requests.insert(id);
        self.sent_model = Some(model);
        self.model_error = None;
    }

    pub(super) fn tier_sent(&mut self, id: String, tier: String) {
        self.tier_requests.insert(id);
        self.sent_tier = Some(tier);
        self.tier_error = None;
    }

    pub(super) fn thinking_sent(&mut self, id: String, level: Option<String>) {
        self.thinking_requests.insert(id);
        self.sent_thinking = Some(level);
        self.thinking_error = None;
    }

    pub(super) fn reset_transport(&mut self) {
        if !self.model_requests.is_empty() {
            if self.model.is_none() {
                self.model = self.sent_model.take();
            }
            self.model_requests.clear();
        }
        if !self.thinking_requests.is_empty() {
            if self.thinking.is_none() {
                self.thinking = self.sent_thinking.take();
            }
            self.thinking_requests.clear();
        }
        if !self.tier_requests.is_empty() {
            if self.service_tier.is_none() {
                self.service_tier = self.sent_tier.take();
            }
            self.tier_requests.clear();
        }
    }

    pub(super) fn model_response(&mut self, response: &crate::agents::SessionResponse) {
        if let Some(id) = &response.id {
            self.model_requests.remove(id);
        }
        // An effort queued for a rejected model must not be sent to the old model.
        if response.result.is_err() && !self.model_pending() {
            self.thinking = None;
        }
        self.model_error = response
            .result
            .as_ref()
            .err()
            .map(|error| error.message.clone());
    }

    pub(super) fn tier_response(&mut self, response: &crate::agents::SessionResponse) {
        if let Some(id) = &response.id {
            self.tier_requests.remove(id);
        }
        self.tier_error = response
            .result
            .as_ref()
            .err()
            .map(|error| error.message.clone());
    }

    pub(super) fn thinking_response(
        &mut self,
        response: &crate::agents::SessionResponse,
    ) -> Option<Option<String>> {
        let matched = response
            .id
            .as_ref()
            .is_some_and(|id| self.thinking_requests.remove(id));
        self.thinking_error = response
            .result
            .as_ref()
            .err()
            .map(|error| error.message.clone());
        if matched && self.thinking_requests.is_empty() && response.result.is_ok() {
            self.sent_thinking.clone()
        } else {
            None
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.model.is_none() && self.thinking.is_none() && self.service_tier.is_none()
    }

    fn set(&mut self, control: SessionControl) {
        match control {
            SessionControl::Model(provider, model_id) => {
                self.model = Some((provider, model_id));
                self.model_error = None;
            }
            SessionControl::Thinking(level) => {
                self.thinking = Some(level);
                self.thinking_error = None;
            }
            SessionControl::ServiceTier(tier) => {
                self.service_tier = Some(tier);
                self.tier_error = None;
            }
        }
    }

    fn replace_if_pending(&mut self, control: SessionControl) -> Option<SessionControl> {
        if self.is_empty() {
            Some(control)
        } else {
            self.set(control);
            None
        }
    }

    fn take(&mut self) -> Vec<SessionControl> {
        let mut controls = Vec::with_capacity(2);
        if let Some((provider, model_id)) = self.model.take() {
            controls.push(SessionControl::Model(provider, model_id));
        }
        if let Some(level) = self.thinking.take() {
            controls.push(SessionControl::Thinking(level));
        }
        if let Some(tier) = self.service_tier.take() {
            controls.push(SessionControl::ServiceTier(tier));
        }
        controls
    }
}

enum SessionControl {
    Model(String, String),
    Thinking(Option<String>),
    ServiceTier(String),
}

impl SessionControl {
    fn supported_by(&self, harness: impl Into<Option<Backend>>) -> bool {
        let Some(harness) = harness.into() else {
            return false;
        };
        match self {
            Self::Thinking(None) => crate::agents::supports_reasoning_reset(harness),
            Self::Thinking(Some(_)) => crate::agents::supports_reasoning_effort(harness),
            _ => true,
        }
    }

    fn command_name(&self) -> &'static str {
        match self {
            Self::Model(..) => "set_model",
            Self::Thinking(_) => "set_thinking_level",
            Self::ServiceTier(_) => "set_service_tier",
        }
    }

    fn into_request(self) -> SessionCommand {
        match self {
            Self::Model(provider, model_id) => SessionCommand::SelectModel { provider, model_id },
            Self::Thinking(Some(level)) => SessionCommand::SelectReasoning { level },
            Self::Thinking(None) => SessionCommand::ResetReasoning,
            Self::ServiceTier(tier) => SessionCommand::SelectServiceTier { tier },
        }
    }
}

impl RuntimeOwner {
    pub(super) fn set_model(&mut self, model: Model) {
        self.set_model_selection(model, None);
    }

    pub(super) fn set_model_with_access_mode(
        &mut self,
        model: Model,
        access_mode: crate::agents::HarnessAccessMode,
    ) {
        self.set_model_selection(model, Some(access_mode));
    }

    fn set_model_selection(
        &mut self,
        model: Model,
        selected_mode: Option<crate::agents::HarnessAccessMode>,
    ) {
        let available = crate::agents::available_access_modes(
            self.harness,
            Some(self.snapshot.catalog_model(&model)),
            self.selected_sandbox_adapter().as_deref(),
        );
        let current = self.process_command.access_mode;
        let requested = self.access_mode_changes.requested_mode(current);
        if selected_mode.is_some_and(|mode| !available.contains(&mode)) {
            self.command_not_sent(
                "set_model",
                "The chosen access mode is unavailable for this model",
            );
            return;
        }
        let controls = &self.pending_session_controls;
        let effort = if controls.thinking_pending() {
            controls
                .thinking
                .as_ref()
                .or(controls.sent_thinking.as_ref())
                .and_then(Option::as_deref)
        } else {
            self.snapshot.session_identity().effort
        };
        let replacement_effort = super::session_identity::effort_for_model(&model, effort);
        if self.process.is_some() {
            let mode_change = selected_mode.filter(|mode| *mode != current).or_else(|| {
                if available.contains(&current) {
                    None
                } else {
                    available
                        .iter()
                        .copied()
                        .find(|mode| *mode != crate::agents::HarnessAccessMode::Full)
                }
            });
            if let Some(mode) = mode_change {
                if !self.remember_requested_model(&model, replacement_effort.as_deref()) {
                    return;
                }
                self.pending_session_controls.set(SessionControl::Model(
                    model.provider.clone(),
                    model.id.clone(),
                ));
                if let Some(effort) = replacement_effort {
                    self.pending_session_controls
                        .set(SessionControl::Thinking(Some(effort)));
                }
                self.access_mode_changes.queue(mode, current);
                self.publish();
                return;
            }
            if !available.contains(&current) {
                self.command_not_sent(
                    "set_model",
                    "This model requires Full access; choose it in the model picker",
                );
                return;
            }
            if !available.contains(&requested) {
                self.access_mode_changes.queue(current, current);
            }
        } else {
            let mode = if let Some(selected_mode) = selected_mode {
                Some(
                    self.access_mode_changes
                        .choose_available_mode(selected_mode),
                )
            } else {
                self.access_mode_changes
                    .resolve_available(current, &available)
            };
            let Some(mode) = mode else {
                self.command_not_sent("set_model", "No access mode is available for this model");
                return;
            };
            self.process_command.access_mode = mode;
        }
        let control = SessionControl::Model(model.provider.clone(), model.id.clone());
        if !self.remember_requested_model(&model, replacement_effort.as_deref()) {
            return;
        }
        if self.process.is_none() {
            if let Some(tier) = self.snapshot.prefill_service_tier.clone() {
                self.pending_session_controls
                    .set(SessionControl::ServiceTier(tier));
            }
            self.pending_session_controls.set(control);
            if let Some(effort) = replacement_effort {
                self.pending_session_controls
                    .set(SessionControl::Thinking(Some(effort)));
            }
            self.pending_session_controls
                .apply_local_selection(&mut self.snapshot);
            self.publish();
            return;
        }
        self.send_session_control(control);
        if let Some(effort) = replacement_effort {
            self.send_session_control(SessionControl::Thinking(Some(effort)));
        }
    }

    fn reconcile_service_tier(&mut self) {
        let tiers = self.snapshot.available_service_tiers().to_vec();
        let supports = |tier: &str| tiers.iter().any(|supported| supported == tier);
        let clear_snapshot_tier = |snapshot: &mut RuntimeSnapshot| {
            if snapshot
                .prefill_service_tier
                .as_deref()
                .is_some_and(|tier| !supports(tier))
            {
                snapshot.prefill_service_tier = None;
                snapshot.pending_initial_service_tier = false;
            }
            if let Some(session) = snapshot.session.as_mut()
                && session
                    .service_tier
                    .as_deref()
                    .is_some_and(|tier| !supports(tier))
            {
                session.service_tier = None;
            }
        };
        clear_snapshot_tier(&mut self.snapshot);
        if self.snapshot.history_preview
            && self.active_session.as_ref() == self.snapshot.selected_session.as_ref()
            && let Some(loading) = self.parked_snapshot.as_mut()
        {
            clear_snapshot_tier(loading);
        }
        self.pending_session_controls
            .retain_supported_service_tier(supports);
    }

    fn remember_requested_model(&mut self, model: &Model, effort: Option<&str>) -> bool {
        if !self.persist_session_selection(SessionControlSelection::Model(Box::new(model.clone())))
        {
            return false;
        }
        if let Some(effort) = effort
            && !self.persist_session_selection(SessionControlSelection::Effort(Some(effort.into())))
        {
            return false;
        }
        let update = |snapshot: &mut RuntimeSnapshot| {
            snapshot.prefill_model = Some(model.clone());
            snapshot.pending_initial_model = true;
            if let Some(effort) = effort {
                snapshot.prefill_thinking_level = Some(effort.to_owned());
            }
        };
        update(&mut self.snapshot);
        if self.snapshot.history_preview
            && self.active_session.as_ref() == self.snapshot.selected_session.as_ref()
            && let Some(loading) = self.parked_snapshot.as_mut()
        {
            update(loading);
        }
        self.reconcile_service_tier();
        self.persist_session_selection(SessionControlSelection::ServiceTier(
            self.snapshot.selected_service_tier().map(str::to_owned),
        ))
    }

    fn persist_session_selection(&mut self, selection: SessionControlSelection) -> bool {
        let (Some(state), Some(harness), Some(session)) = (
            self.state.as_ref(),
            self.harness,
            self.snapshot.selected_session.as_ref(),
        ) else {
            return true;
        };
        if let Err(error) = state.with(|store| {
            store.save_session_control_selection(harness, &self.project, session, &selection)
        }) {
            self.command_not_sent("save_session_settings", &error);
            return false;
        }
        true
    }

    pub(super) fn restore_saved_session_controls(&mut self) {
        let saved = match (
            self.state.as_ref(),
            self.harness,
            self.snapshot.selected_session.as_ref(),
        ) {
            (Some(state), Some(harness), Some(session)) => {
                state.with(|store| store.load_session_control_selections(harness, session))
            }
            _ => Ok(Vec::new()),
        };
        let saved = match saved {
            Ok(saved) => saved,
            Err(error) => {
                conversation_mut(&mut self.snapshot)
                    .push_local_error("Load session settings", error);
                return;
            }
        };
        for selection in saved {
            match selection {
                SessionControlSelection::Model(model)
                    if !self.pending_session_controls.model_pending() =>
                {
                    self.pending_session_controls.set(SessionControl::Model(
                        model.provider.clone(),
                        model.id.clone(),
                    ));
                    self.snapshot.prefill_model = Some(*model);
                }
                SessionControlSelection::Effort(level)
                    if !self.pending_session_controls.thinking_pending() =>
                {
                    let control = SessionControl::Thinking(level);
                    if control.supported_by(self.harness) {
                        self.pending_session_controls.set(control);
                    }
                }
                SessionControlSelection::ServiceTier(tier)
                    if !self.pending_session_controls.service_tier_pending() =>
                {
                    if let Some(tier) = tier {
                        self.pending_session_controls
                            .set(SessionControl::ServiceTier(tier));
                    } else {
                        self.snapshot.prefill_service_tier = None;
                        self.snapshot.pending_initial_service_tier = false;
                        if let Some(session) = self.snapshot.session.as_mut() {
                            session.service_tier = None;
                        }
                    }
                }
                _ => {}
            }
        }
        self.pending_session_controls
            .apply_local_selection(&mut self.snapshot);
        if self.pending_session_controls.model_pending()
            || self.pending_session_controls.service_tier_pending()
        {
            self.reconcile_service_tier();
        }
    }

    pub(super) fn set_thinking(&mut self, level: String) {
        self.send_session_control(SessionControl::Thinking(Some(level)));
    }

    pub(super) fn reset_thinking(&mut self) {
        self.send_session_control(SessionControl::Thinking(None));
    }

    pub(super) fn set_service_tier(&mut self, tier: String) {
        if !self.snapshot.available_service_tiers().contains(&tier) {
            self.command_not_sent(
                "set_service_tier",
                "Service tier is not available for this model",
            );
            return;
        }
        if agents::service_tier_policy(self.harness).application
            == agents::ServiceTierApplication::OnLaunch
            && self.process.is_some()
        {
            if !self.access_mode_change_ready() {
                self.command_not_sent(
                    "set_service_tier",
                    "Wait for the current response to finish before changing service tier",
                );
                return;
            }
            let session = if self.snapshot.history_preview {
                self.snapshot.selected_session.clone()
            } else {
                self.active_session
                    .clone()
                    .or_else(|| self.snapshot.selected_session.clone())
            };
            let Some(session) = session else {
                self.command_not_sent("set_service_tier", "No session is selected");
                return;
            };
            if !self
                .persist_session_selection(SessionControlSelection::ServiceTier(Some(tier.clone())))
            {
                return;
            }
            self.queue_launch_only_service_tier(tier);
            let preserve_transcript = self.process.is_some() && !self.snapshot.history_preview;
            self.start_process_from(Some(session), None, preserve_transcript);
            return;
        }
        self.send_session_control(SessionControl::ServiceTier(tier));
    }

    fn queue_launch_only_service_tier(&mut self, tier: String) {
        if self.process.is_some() && !self.snapshot.history_preview {
            let model = self.active_snapshot().session_identity().model.cloned();
            let effort = self
                .active_snapshot()
                .session_identity()
                .effort
                .map(str::to_owned);
            self.pending_session_controls
                .restore_selection(model.as_ref(), effort.as_deref());
        }
        self.snapshot.prefill_service_tier = Some(tier.clone());
        self.snapshot.pending_initial_service_tier = true;
        self.pending_session_controls
            .set(SessionControl::ServiceTier(tier));
    }

    fn send_session_control(&mut self, control: SessionControl) {
        if !control.supported_by(self.harness) {
            return;
        }
        let selection = match &control {
            SessionControl::Thinking(level) => Some(SessionControlSelection::Effort(level.clone())),
            SessionControl::ServiceTier(tier) => {
                Some(SessionControlSelection::ServiceTier(Some(tier.clone())))
            }
            SessionControl::Model(..) => None,
        };
        if let Some(selection) = selection
            && !self.persist_session_selection(selection)
        {
            return;
        }
        if !self.snapshot.history_preview && self.process.is_some() {
            if let Some(control) = self.pending_session_controls.replace_if_pending(control) {
                self.dispatch_session_control(control);
            }
            return;
        }
        if self.process.is_none() {
            self.pending_session_controls.set(control);
            self.pending_session_controls
                .apply_local_selection(&mut self.snapshot);
            self.publish();
            return;
        }
        let Some(session) = self.snapshot.selected_session.clone() else {
            self.command_not_sent(control.command_name(), "No session is selected");
            return;
        };
        let reconnecting = !self.pending_session_controls.is_empty() && self.process.is_some();
        self.pending_session_controls.set(control);
        if !reconnecting {
            self.start_process(Some(session));
        }
    }

    pub(super) fn maybe_send_pending_session_controls(&mut self) {
        if !self.startup_state_loaded || !self.startup_history_loaded {
            return;
        }
        let resuming_preview = self.snapshot.history_preview
            && self.parked_snapshot.is_some()
            && self.pending_session_controls.restore_preview;
        if self.pending_session_controls.is_empty() && !resuming_preview {
            self.pending_session_controls.restore_preview = false;
            return;
        }
        let controls = self.pending_session_controls.take();
        if resuming_preview && let Some(snapshot) = self.parked_snapshot.take() {
            self.snapshot = snapshot;
        }
        self.pending_session_controls.restore_preview = false;
        for control in controls {
            if self.process.is_none() {
                break;
            }
            if control.supported_by(self.harness) {
                self.dispatch_session_control(control);
            }
        }
    }

    fn dispatch_session_control(&mut self, control: SessionControl) {
        // Selecting a model can reset its reasoning level before the backend acknowledges it.
        if matches!(
            control,
            SessionControl::Model(..) | SessionControl::Thinking(_)
        ) && !self.pending_session_controls.model_requests.is_empty()
        {
            self.pending_session_controls.set(control);
        } else {
            self.send(control.into_request());
        }
    }

    pub(super) fn fail_session_control_resume(
        &mut self,
        status: &str,
        label: &str,
        details: String,
    ) {
        self.settle_deferred_prompt();
        self.reject_renames("Session resume failed before rename acknowledgment");
        self.pending_session_controls = PendingSessionControls::default();
        if let Some(mut process) = self.process.take() {
            let _ = process.close();
        }
        self.active_session = None;
        self.parked_snapshot = None;
        self.snapshot.connected = false;
        self.snapshot.status = status.into();
        let conversation = conversation_mut(&mut self.snapshot);
        conversation.diagnostics.push(details.clone());
        conversation.push_local_error_with_details(label, failure_summary(&details), details);
        self.publish();
    }

    fn command_not_sent(&mut self, command_name: &str, reason: &str) {
        let snapshot = &mut self.snapshot;
        conversation_mut(snapshot)
            .push_local_error("Command not sent", format!("{command_name}: {reason}"));
        snapshot.status = "Command not sent".into();
        self.publish();
    }
}

#[cfg(test)]
#[path = "session_controls_tests.rs"]
mod tests;
