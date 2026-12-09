use crate::Backend;
mod responses;
use super::prompt_input::{prompt_mode, worker_mode};
use super::stream_text::TextUpdate;
use responses::CatalogQuery;

use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
};

use serde_json::{Value, json};

use crate::{
    DeliveredMessage, DeliveryStatus, MessageSource, SessionCommand, SessionEvent, SessionHistory,
    SessionOperation, SessionResponse, SessionResponsePayload as Payload, SessionTransport,
    TokenUsage, ToolReviewState, WorkerActivity, WorkerEvent, WorkerInput, WorkerInputResponse,
    WorkerSendMode, WorkerSession, WorkerUsage,
    extensions::{ExtensionUiRequest, ExtensionUiResponse, PromptMode},
};

#[derive(Default)]
pub(super) struct MainSessionMetadata {
    pub default_model: Option<crate::CatalogDefault>,
    pub account: Option<crate::accounts::AccountIdentity>,
    pub session_name: Option<String>,
    pub service_tier: Option<String>,
    pub service_tiers: Vec<String>,
    pub models: Vec<Value>,
    pub efforts: Vec<String>,
    pub commands: Vec<Value>,
    pub modes: Vec<Value>,
}

fn activity(value: Value) -> SessionEvent {
    SessionEvent::Activity(value.into())
}

fn finished_tool_result(result: Value) -> Value {
    if result.get("content").is_some() || result.get("details").is_some() {
        result
    } else {
        json!({"content": result})
    }
}

struct PendingPrompt {
    requested_mode: PromptMode,
    state: PendingPromptState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingPromptState {
    AwaitingAdmission,
    Admitted,
    Unknown,
}

struct PromptDelivery {
    request_id: String,
    mode: PromptMode,
    message: String,
    content: Value,
    delivery_tracked: bool,
    defer_response_until_delivery: bool,
    acknowledged: bool,
    delivered: bool,
    aborted: bool,
}

impl PromptDelivery {
    fn event(&self, status: DeliveryStatus) -> SessionEvent {
        SessionEvent::Activity(
            crate::contract::PromptDelivery {
                submission_id: self.request_id.clone(),
                status,
                message: Some(DeliveredMessage::user(
                    self.content.clone(),
                    self.mode,
                    self.delivery_tracked,
                )),
            }
            .into(),
        )
    }
}

pub(super) struct WorkerSessionTransport {
    harness: Backend,
    locator: String,
    path: PathBuf,
    worker: Box<dyn WorkerSession>,
    pending: VecDeque<SessionEvent>,
    next_id: u64,
    request_namespace: uuid::Uuid,
    pending_prompts: BTreeMap<String, PendingPrompt>,
    prompt_deliveries: VecDeque<PromptDelivery>,
    running: bool,
    steering: Vec<String>,
    follow_up: Vec<String>,
    steering_ids: Vec<String>,
    follow_up_ids: Vec<String>,
    assistant_message: AssistantMessage,
    observed_text: String,
    last_native_text_start: Option<usize>,
    model: Option<(String, String)>,
    effort: Option<String>,
    metadata: MainSessionMetadata,
    history: Option<std::sync::Arc<Vec<Value>>>,
    history_prompt_deliveries: Option<farcaster_sessions::PromptDeliveryReconciliation>,
    message_count: usize,
    selected_mode: Option<String>,
    usage: WorkerUsage,
}

impl WorkerSessionTransport {
    pub(super) fn new(
        locator_root: &std::path::Path,
        harness: Backend,
        locator: String,
        worker: Box<dyn WorkerSession>,
        metadata: MainSessionMetadata,
        history: Option<crate::DiscoveredHistory>,
    ) -> Result<Self, String> {
        let path = external_session_path(locator_root, harness, &locator);
        let selection = worker
            .model_selection()
            .unwrap_or_else(|| crate::WorkerModelSelection {
                model: history
                    .as_ref()
                    .and_then(|history| history.model.clone())
                    .or_else(|| {
                        metadata.models.first().and_then(|model| {
                            Some((
                                model.get("provider")?.as_str()?.to_owned(),
                                model.get("id")?.as_str()?.to_owned(),
                            ))
                        })
                    }),
                effort: history
                    .as_ref()
                    .and_then(|history| history.thinking_level.clone())
                    .filter(|level| !level.is_empty())
                    .or_else(|| metadata.efforts.first().cloned()),
            });
        let selected_mode = metadata
            .modes
            .first()
            .and_then(|mode| mode.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let context_window = selection
            .model
            .as_ref()
            .and_then(|(provider, id)| {
                metadata
                    .models
                    .iter()
                    .find(|model| model["provider"] == *provider && model["id"] == *id)
            })
            .and_then(|model| model.get("contextWindow"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let (history, history_prompt_deliveries) = history.map_or((None, None), |history| {
            (Some(history.messages), history.prompt_deliveries)
        });
        Ok(Self {
            harness,
            locator,
            path,
            worker,
            pending: VecDeque::new(),
            next_id: 0,
            request_namespace: uuid::Uuid::new_v4(),
            pending_prompts: BTreeMap::new(),
            prompt_deliveries: VecDeque::new(),
            running: false,
            steering: Vec::new(),
            follow_up: Vec::new(),
            steering_ids: Vec::new(),
            follow_up_ids: Vec::new(),
            assistant_message: AssistantMessage::default(),
            observed_text: String::new(),
            last_native_text_start: None,
            model: selection.model,
            effort: selection.effort,
            metadata,
            message_count: history.as_ref().map_or(0, |messages| messages.len()),
            history,
            history_prompt_deliveries,
            selected_mode,
            usage: WorkerUsage {
                context_window,
                ..WorkerUsage::default()
            },
        })
    }

    fn finish_prompt_ack(&mut self, id: String, result: Result<(), crate::PromptRejection>) {
        if result.is_err()
            && self
                .pending_prompts
                .get(&id)
                .is_some_and(|prompt| prompt.state == PendingPromptState::Unknown)
        {
            return;
        }
        let Some(PendingPrompt { requested_mode, .. }) = self.pending_prompts.remove(&id) else {
            return;
        };
        let result = if self
            .prompt_deliveries
            .iter()
            .any(|delivery| delivery.request_id == id && delivery.delivered)
        {
            Ok(())
        } else {
            result
        };
        if let Err(error) = result {
            if let Some(delivery) = self
                .prompt_deliveries
                .iter()
                .find(|delivery| delivery.request_id == id)
            {
                self.pending
                    .push_back(delivery.event(DeliveryStatus::Rejected));
            }
            self.prompt_deliveries
                .retain(|delivery| delivery.request_id != id);
            let response = SessionResponse::prompt_rejected(id, requested_mode, error);
            self.pending.push_back(SessionEvent::Response(response));
            return;
        }
        let mut enqueue = None;
        let mut awaiting_delivery_proof = false;
        if let Some(delivery) = self
            .prompt_deliveries
            .iter_mut()
            .find(|delivery| delivery.request_id == id)
        {
            let newly_admitted = !delivery.acknowledged;
            delivery.acknowledged = true;
            if newly_admitted && !delivery.delivered {
                self.pending
                    .push_back(delivery.event(DeliveryStatus::Accepted));
                if !delivery.aborted {
                    enqueue = Some((delivery.mode, delivery.message.clone()));
                }
            }
            awaiting_delivery_proof = delivery.defer_response_until_delivery && !delivery.delivered;
        }
        if let Some((mode, message)) = enqueue {
            self.enqueue_message(mode, message, id.clone());
        }
        if awaiting_delivery_proof {
            self.pending_prompts.insert(
                id,
                PendingPrompt {
                    requested_mode,
                    state: PendingPromptState::Admitted,
                },
            );
            return;
        }
        self.finish_prompt_success(&id, requested_mode);
        self.prompt_deliveries.retain(|delivery| {
            !(delivery.request_id == id && delivery.acknowledged && delivery.delivered)
        });
    }

    fn finish_prompt_success(&mut self, id: &str, requested_mode: PromptMode) {
        self.message_count = self.message_count.saturating_add(1);
        self.pending
            .push_back(SessionEvent::Response(SessionResponse::success(
                Some(id.to_owned()),
                Payload::Prompt(requested_mode),
            )));
    }

    fn finish_prompt_unknown(&mut self, id: String, error: String) {
        if self
            .prompt_deliveries
            .iter()
            .any(|delivery| delivery.request_id == id && delivery.delivered)
        {
            self.finish_prompt_ack(id, Ok(()));
            return;
        }
        let Some(prompt) = self.pending_prompts.get_mut(&id) else {
            return;
        };
        if std::mem::replace(&mut prompt.state, PendingPromptState::Unknown)
            == PendingPromptState::Unknown
        {
            return;
        }
        let mode = prompt.requested_mode;
        if let Some(delivery) = self
            .prompt_deliveries
            .iter_mut()
            .find(|delivery| delivery.request_id == id)
        {
            delivery.aborted = true;
            self.pending
                .push_back(delivery.event(DeliveryStatus::Unknown));
        }
        self.pending.push_back(SessionEvent::Response(
            SessionResponse::prompt_delivery_unknown(id, mode, error),
        ));
    }

    fn finish_prompt_cancelled(&mut self, id: String) {
        if self
            .prompt_deliveries
            .iter()
            .any(|delivery| delivery.request_id == id && delivery.delivered)
        {
            self.finish_prompt_ack(id, Ok(()));
            return;
        }
        if self
            .pending_prompts
            .get(&id)
            .is_some_and(|prompt| prompt.state == PendingPromptState::Unknown)
        {
            self.pending_prompts.remove(&id);
            self.prompt_deliveries
                .retain(|delivery| delivery.request_id != id);
            return;
        }
        let Some(PendingPrompt { requested_mode, .. }) = self.pending_prompts.remove(&id) else {
            return;
        };
        if let Some(delivery) = self
            .prompt_deliveries
            .iter_mut()
            .find(|delivery| delivery.request_id == id)
        {
            delivery.aborted = true;
            self.pending
                .push_back(delivery.event(DeliveryStatus::Rejected));
        }
        self.prompt_deliveries
            .retain(|delivery| delivery.request_id != id);
        self.pending
            .push_back(SessionEvent::Response(SessionResponse::cancelled(
                id,
                SessionOperation::Prompt(requested_mode),
                "Prompt cancelled before delivery".into(),
            )));
    }

    fn drain_prompt_acks(&mut self) {
        while let Some((id, result)) = self.worker.poll_prompt_ack() {
            self.finish_prompt_ack(id, result);
        }
    }

    fn enqueue_queue_update(&mut self) {
        self.pending.push_back(activity(json!({
            "type": "queue_update",
            "steering": self.steering,
            "followUp": self.follow_up,
            "steeringIds": self.steering_ids,
            "followUpIds": self.follow_up_ids,
        })));
    }

    fn enqueue_message(&mut self, mode: PromptMode, message: String, id: String) {
        match mode {
            PromptMode::Normal => return,
            PromptMode::Steer => {
                self.steering.push(message);
                self.steering_ids.push(id);
            }
            PromptMode::FollowUp => {
                self.follow_up.push(message);
                self.follow_up_ids.push(id);
            }
        }
        self.enqueue_queue_update();
    }

    fn acknowledge_delivery(
        &mut self,
        submission_id: Option<&str>,
        mode: WorkerSendMode,
        message: &str,
    ) -> Option<String> {
        let delivery_mode = prompt_mode(mode);
        let matched = self
            .prompt_deliveries
            .iter_mut()
            .find(|delivery| {
                !delivery.delivered
                    && match submission_id {
                        Some(id) => delivery.request_id == id,
                        None => delivery.mode == delivery_mode && delivery.message == message,
                    }
            })
            .map(|delivery| {
                delivery.delivered = true;
                (
                    delivery.request_id.clone(),
                    delivery.acknowledged,
                    delivery.mode,
                    delivery.message.clone(),
                )
            });
        if let Some((id, true, mode, text)) = &matched {
            self.remove_queued_message(*mode, text, Some(id));
        } else if matched.is_none() && submission_id.is_none() {
            self.remove_queued_message(delivery_mode, message, None);
        }
        self.prompt_deliveries
            .retain(|delivery| !(delivery.acknowledged && delivery.delivered));
        let submission_id = matched
            .map(|(id, ..)| id)
            .or_else(|| submission_id.map(str::to_owned));
        if let Some(id) = submission_id.as_deref()
            && self
                .pending_prompts
                .get(id)
                .is_some_and(|prompt| prompt.state == PendingPromptState::Admitted)
            && let Some(PendingPrompt { requested_mode, .. }) = self.pending_prompts.remove(id)
        {
            self.finish_prompt_success(id, requested_mode);
        }
        submission_id
    }

    fn remove_queued_message(&mut self, mode: PromptMode, message: &str, id: Option<&str>) {
        let (queue, ids) = match mode {
            PromptMode::Normal => return,
            PromptMode::Steer => (&mut self.steering, &mut self.steering_ids),
            PromptMode::FollowUp => (&mut self.follow_up, &mut self.follow_up_ids),
        };
        let index = match id {
            Some(id) => ids.iter().position(|queued| queued == id),
            None => queue.iter().position(|queued| queued == message),
        };
        if let Some(index) = index {
            queue.remove(index);
            if index < ids.len() {
                ids.remove(index);
            }
            self.enqueue_queue_update();
        }
    }

    fn stop_queue(&mut self) {
        for delivery in &mut self.prompt_deliveries {
            delivery.aborted = true;
            if !delivery.acknowledged && !delivery.delivered {
                self.pending
                    .push_back(delivery.event(DeliveryStatus::Unknown));
            }
        }
        if self.steering.is_empty() && self.follow_up.is_empty() {
            return;
        }
        self.steering.clear();
        self.follow_up.clear();
        self.steering_ids.clear();
        self.follow_up_ids.clear();
        self.enqueue_queue_update();
    }

    fn enqueue_worker_event(&mut self, event: WorkerEvent) {
        match event {
            WorkerEvent::Started => {
                if !self.running {
                    self.running = true;
                    self.assistant_message.clear();
                    self.observed_text.clear();
                    self.last_native_text_start = None;
                    self.usage.turn = TokenUsage::default();
                    self.pending
                        .push_back(activity(json!({"type": "agent_start"})));
                }
            }
            WorkerEvent::Waiting | WorkerEvent::Settled { .. } => {
                self.running = false;
                let kind = if let WorkerEvent::Settled { output } = event {
                    self.reconcile_completed_output(&output);
                    self.observed_text.clear();
                    self.last_native_text_start = None;
                    "agent_settled"
                } else {
                    "agent_waiting"
                };
                if self.assistant_message.started {
                    self.finish_assistant_message(Some(self.usage.turn));
                }
                self.pending.push_back(activity(json!({"type": kind})));
            }
            WorkerEvent::SessionChanged { locator } => {
                self.locator = locator;
                self.pending
                    .push_back(activity(json!({"type": "session_info_changed"})));
            }
            WorkerEvent::NeedsInput(input) => {
                self.pending
                    .push_back(SessionEvent::Interaction(interaction(input)));
            }
            WorkerEvent::QuestionsRequested(request) => {
                self.pending
                    .push_back(SessionEvent::Interaction(ExtensionUiRequest::Questions(
                        request,
                    )))
            }
            WorkerEvent::InputResolved { id } => {
                self.pending.push_back(SessionEvent::InputResolved { id });
            }
            WorkerEvent::Activity(activity) => self.enqueue_activity(activity),
            WorkerEvent::RequestFailed { operation, error } => {
                self.pending.push_back(activity(json!({
                    "type": "extension_error",
                    "error": format!("{operation}: {error}"),
                })));
            }
            WorkerEvent::PromptDeliveryUnknown {
                submission_id,
                error,
            } => {
                self.finish_prompt_unknown(submission_id, error);
            }
            WorkerEvent::PromptCancelled { submission_id } => {
                self.finish_prompt_cancelled(submission_id);
            }
            WorkerEvent::Failed(error) => {
                for id in self.pending_prompts.keys().cloned().collect::<Vec<_>>() {
                    self.finish_prompt_unknown(id, error.clone());
                }
                self.stop_queue();
                self.pending.push_back(SessionEvent::Failure(error));
            }
        }
    }

    fn enqueue_activity(&mut self, worker_activity: WorkerActivity) {
        let event = match worker_activity {
            WorkerActivity::CommandCompleted { submission_id } => {
                if self
                    .prompt_deliveries
                    .iter()
                    .any(|delivery| delivery.request_id == submission_id && !delivery.delivered)
                {
                    self.acknowledge_delivery(Some(&submission_id), WorkerSendMode::Prompt, "");
                    self.pending.push_back(SessionEvent::Activity(
                        crate::contract::PromptDelivery {
                            submission_id,
                            status: DeliveryStatus::Delivered,
                            message: None,
                        }
                        .into(),
                    ));
                }
                return;
            }
            WorkerActivity::InputDelivered {
                source,
                submission_id,
                mode,
                message,
                images,
            } => {
                let content = if images.is_empty() {
                    json!(message)
                } else {
                    let mut content = vec![json!({"type":"text","text":message})];
                    content.extend(images.into_iter().map(|image| {
                        json!({
                            "type":"image", "data":image.data, "mimeType":image.mime_type,
                        })
                    }));
                    json!(content)
                };
                self.input_delivered(submission_id.as_deref(), mode, &message, content, source);
                return;
            }
            WorkerActivity::PeerInputDelivered { message } => {
                self.finish_assistant_message(None);
                json!({
                    "type": "peer_message",
                    "from": message.from,
                    "message": message.message,
                })
            }
            WorkerActivity::TurnStarted => json!({"type": "turn_start"}),
            WorkerActivity::AssistantItem {
                source,
                final_content,
            } => {
                self.assistant_item(source, final_content);
                return;
            }
            WorkerActivity::TextDelta {
                content_index,
                delta,
            } => {
                self.start_assistant_message();
                self.assistant_message
                    .append_delta(content_index, "text", "text", &delta);
                self.observed_text.push_str(&delta);
                json!({
                    "type": "message_update",
                    "assistantMessageEvent": {
                        "type": "text_delta",
                        "contentIndex": content_index,
                        "delta": delta,
                    }
                })
            }
            WorkerActivity::ThinkingStarted { content_index } => {
                self.start_assistant_message();
                json!({
                    "type": "message_update",
                    "assistantMessageEvent": {
                        "type": "thinking_start",
                        "contentIndex": content_index,
                    }
                })
            }
            WorkerActivity::ThinkingDelta {
                content_index,
                delta,
            } => {
                self.start_assistant_message();
                self.assistant_message
                    .append_delta(content_index, "thinking", "thinking", &delta);
                json!({
                    "type": "message_update",
                    "assistantMessageEvent": {
                        "type": "thinking_delta",
                        "contentIndex": content_index,
                        "delta": delta,
                    }
                })
            }
            WorkerActivity::ToolStarted {
                id,
                name,
                args,
                metadata,
            } => {
                self.finish_assistant_message(None);
                json!({
                    "type": "tool_execution_start",
                    "toolCallId": id,
                    "toolName": name,
                    "args": args,
                    "toolMetadata": metadata,
                })
            }
            WorkerActivity::ChildSessionsChanged {
                id,
                title,
                is_running,
                outcome,
                execution,
            } => {
                let execution = execution.unwrap_or_else(|| crate::WorkerModelSelection {
                    model: self.model.clone(),
                    effort: self.effort.clone(),
                });
                let path = self
                    .path
                    .parent()
                    .and_then(|path| path.parent())
                    .map(|root| external_session_path(root, self.harness, &id));
                json!({"type": "child_sessions_changed", "child": {
                    "id": id, "path": path, "title": title,
                    "parent_session": self.locator, "is_running": is_running,
                    "outcome": outcome.map(|outcome| outcome.as_str()),
                    "model": execution.model,
                    "thinking_level": execution.effort,
                }})
            }
            WorkerActivity::ToolMetadataChanged { id, args, metadata } => {
                let mut event = json!({
                    "type": "tool_metadata_changed",
                    "toolCallId": id,
                    "toolMetadata": metadata,
                });
                if let Some(args) = args {
                    event["args"] = args;
                }
                event
            }
            WorkerActivity::ToolUpdated { id, content } => json!({
                "type": "tool_execution_update",
                "toolCallId": id,
                "partialResult": {"content": content},
            }),
            WorkerActivity::ToolFinished {
                id,
                result,
                is_error,
            } => json!({
                "type": "tool_execution_end",
                "toolCallId": id,
                "result": finished_tool_result(result),
                "isError": is_error,
            }),
            WorkerActivity::ToolReviewChanged { id, state, detail } => json!({
                "type": "tool_review_changed",
                "toolCallId": id,
                "state": match state {
                    ToolReviewState::Reviewing => "reviewing",
                    ToolReviewState::Approved => "approved",
                    ToolReviewState::Blocked => "blocked",
                },
                "detail": detail,
            }),
            WorkerActivity::Usage(usage) => {
                if let Some(used) = usage.context_used
                    && usage.turn == TokenUsage::default()
                    && usage.session == TokenUsage::default()
                {
                    self.usage.context_used = Some(used);
                    self.usage.context_window = usage.context_window;
                    json!({"type":"context_usage_update","contextUsed":used,"contextWindow":usage.context_window})
                } else {
                    self.usage = usage;
                    json!({
                        "type": "turn_end",
                        "contextWindow": usage.context_window,
                        "contextUsed": usage.context_used,
                        "usage": usage_json(usage.turn),
                        "sessionUsage": usage_json(usage.session),
                    })
                }
            }
            WorkerActivity::SelectionChanged { model, effort } => {
                if let Some(model) = model {
                    self.usage.context_window = self
                        .metadata
                        .models
                        .iter()
                        .find(|entry| entry["provider"] == model.0 && entry["id"] == model.1)
                        .and_then(|entry| entry["contextWindow"].as_u64())
                        .unwrap_or(0);
                    self.model = Some(model);
                }
                if let Some(effort) = effort {
                    self.effort = effort;
                }
                self.response(None, Payload::ListReasoningLevels(self.reasoning_levels()));
                self.response(None, Payload::LoadState(Box::new(self.state())));
                return;
            }
            WorkerActivity::CommandsChanged { commands } => {
                self.metadata.commands.clone_from(&commands);
                self.catalog_response(None, CatalogQuery::Commands);
                return;
            }
            WorkerActivity::TitleChanged(title) => {
                self.metadata.session_name = Some(title);
                self.response(None, Payload::LoadState(Box::new(self.state())));
                return;
            }
            WorkerActivity::ServiceTierChanged { selected, options } => {
                self.metadata.service_tier = selected;
                self.metadata.service_tiers = options;
                self.response(None, Payload::LoadState(Box::new(self.state())));
                return;
            }
            WorkerActivity::ModeChanged(mode) => {
                self.selected_mode = Some(mode);
                self.catalog_response(None, CatalogQuery::Modes);
                return;
            }
            WorkerActivity::ConfigurationChanged {
                models,
                efforts,
                modes,
                selected_model,
                selected_effort,
            } => {
                if let Some(model) = selected_model {
                    self.model = model
                        .get("provider")
                        .and_then(Value::as_str)
                        .zip(model.get("id").and_then(Value::as_str))
                        .map(|(provider, id)| (provider.into(), id.into()));
                    self.usage.context_window = model
                        .get("contextWindow")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                }
                self.effort = selected_effort;
                self.metadata.models.clone_from(&models);
                self.metadata.efforts.clone_from(&efforts);
                self.metadata.modes.clone_from(&modes);
                self.catalog_response(None, CatalogQuery::Models);
                self.response(None, Payload::ListReasoningLevels(efforts));
                self.catalog_response(None, CatalogQuery::Modes);
                self.response(None, Payload::LoadState(Box::new(self.state())));
                return;
            }
            WorkerActivity::ServiceStatusChanged {
                name,
                status,
                error,
                failure_reason,
            } => json!({
                "type": "service_status_changed",
                "name": name,
                "status": status,
                "error": error,
                "failureReason": failure_reason,
            }),
            WorkerActivity::SessionGoalChanged(goal) => json!({
                "type": "session_goal_changed",
                "goal": goal,
            }),
            WorkerActivity::RetryStarted { message } => json!({
                "type": "auto_retry_start",
                "message": message,
            }),
            WorkerActivity::RetryFinished => json!({"type": "auto_retry_end"}),
            WorkerActivity::CompactionStarted => json!({
                "type": "compaction_start",
            }),
            WorkerActivity::ManualCompactionEnded { confirmed } => json!({
                "type": "compaction_end", "confirmed": confirmed,
            }),
            WorkerActivity::CompactionFinished { aborted, error } => json!({
                "type": "compaction_end",
                "aborted": aborted,
                "errorMessage": error,
            }),
        };
        self.pending.push_back(activity(event));
    }

    fn input_delivered(
        &mut self,
        submission_id: Option<&str>,
        mode: WorkerSendMode,
        text: &str,
        content: Value,
        source: Option<MessageSource>,
    ) {
        let submission_id = self.acknowledge_delivery(submission_id, mode, text);
        self.finish_assistant_message(None);
        let mut metadata = serde_json::Map::new();
        if let Some(source) = source {
            source.insert_into(&mut metadata);
        }
        if let Some(id) = submission_id {
            self.pending.push_back(SessionEvent::Activity(
                crate::contract::PromptDelivery {
                    submission_id: id,
                    status: DeliveryStatus::Delivered,
                    message: Some(DeliveredMessage {
                        role: Some(crate::contract::DeliveredRole::User),
                        content,
                        queued: mode != WorkerSendMode::Prompt,
                        metadata,
                        ..Default::default()
                    }),
                }
                .into(),
            ));
            return;
        }
        let mut message = Value::Object(metadata);
        message["role"] = "user".into();
        message["content"] = content;
        message["queued"] = (mode != WorkerSendMode::Prompt).into();
        for event_type in ["message_start", "message_end"] {
            self.pending
                .push_back(activity(json!({"type":event_type, "message":message})));
        }
    }

    fn assistant_item(&mut self, source: MessageSource, final_content: Option<Value>) {
        if self
            .assistant_message
            .source
            .as_ref()
            .is_some_and(|previous| previous != &source)
        {
            self.finish_assistant_message(None);
        }
        let mixed = self.assistant_message.source.is_none()
            && final_content.as_ref().is_some_and(|block| {
                self.assistant_message
                    .content
                    .values()
                    .any(|part| part["type"] != block["type"])
            });
        if mixed {
            return;
        }
        self.assistant_message.source = Some(source);
        if let Some(block) = final_content {
            let text = block["text"]
                .as_str()
                .or_else(|| block["thinking"].as_str());
            if let Some(text) = text.filter(|text| !text.is_empty()) {
                self.assistant_message.completed = false;
                self.start_assistant_message();
                if block["type"] == "text" {
                    let partial = self.assistant_message.text().unwrap_or_default();
                    let prefix = self
                        .observed_text
                        .strip_suffix(partial)
                        .map_or(self.observed_text.len(), str::len);
                    self.observed_text.truncate(prefix);
                    self.last_native_text_start = Some(prefix);
                    self.observed_text.push_str(text);
                }
                self.assistant_message.content.clear();
                self.assistant_message.content.insert(0, block);
            }
            self.assistant_message.completed = self.assistant_message.started;
        }
    }

    fn start_assistant_message(&mut self) {
        if self.assistant_message.completed {
            self.finish_assistant_message(None);
        }
        if self.assistant_message.started {
            return;
        }
        self.assistant_message.started = true;
        let mut message = json!({"role": "assistant", "content": []});
        self.assistant_message.add_source(&mut message);
        self.pending.push_back(activity(
            json!({"type": "message_start", "message": message}),
        ));
    }

    fn finish_assistant_message(&mut self, usage: Option<TokenUsage>) {
        if !self.assistant_message.started {
            self.assistant_message.clear();
            return;
        }
        self.message_count = self.message_count.saturating_add(1);
        let mut message = json!({
            "role": "assistant",
            "content": self.assistant_message.content(),
        });
        self.assistant_message.add_source(&mut message);
        if let Some(usage) = usage {
            message["usage"] = usage_json(usage);
        }
        self.pending.push_back(activity(json!({
            "type": "message_end",
            "message": message,
        })));
        self.assistant_message.clear();
    }

    fn reconcile_completed_output(&mut self, output: &str) {
        let current_text = self.assistant_message.text().unwrap_or_default();
        if output == current_text
            || self
                .last_native_text_start
                .and_then(|start| self.observed_text.get(start..))
                == Some(output)
        {
            return;
        }
        match TextUpdate::between(&self.observed_text, output) {
            TextUpdate::Unchanged => {}
            TextUpdate::Append(suffix) => self.append_completed_text(suffix),
            TextUpdate::Replace(text) if current_text.is_empty() => {
                self.append_completed_text(text)
            }
            TextUpdate::Replace(text) => self.assistant_message.replace_text(text),
        }
    }

    fn append_completed_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.start_assistant_message();
        let content_index = self.assistant_message.append_text(text);
        self.pending.push_back(activity(json!({
            "type": "message_update",
            "assistantMessageEvent": {
                "type": "text_delta",
                "contentIndex": content_index,
                "delta": text,
            }
        })));
        self.observed_text.push_str(text);
    }
}

impl SessionTransport for WorkerSessionTransport {
    fn has_exited(&mut self) -> bool {
        self.worker.has_exited()
    }

    fn retain_inbox(&self) -> Result<Option<Box<dyn crate::SessionInbox>>, String> {
        self.worker.retain_inbox()
    }

    fn can_retire(&self) -> bool {
        !self.running
            && self.pending.is_empty()
            && self.pending_prompts.is_empty()
            && self.prompt_deliveries.is_empty()
            && self.steering.is_empty()
            && self.follow_up.is_empty()
            && self.worker.can_retire()
    }

    fn steer_error_recovery(&self, error: &str) -> crate::SteerErrorRecovery {
        self.worker.steer_error_recovery(error)
    }

    fn tracks_prompt_delivery(&self, mode: PromptMode) -> bool {
        self.worker.tracks_prompt_delivery(worker_mode(mode))
    }

    fn send(&mut self, command: SessionCommand) -> Result<String, String> {
        self.next_id = self.next_id.saturating_add(1);
        let id = format!(
            "{}-{}-{}",
            self.harness, self.request_namespace, self.next_id
        );
        match command {
            SessionCommand::ConfigureSteering => {
                self.response(Some(id.clone()), Payload::ConfigureSteering)
            }
            SessionCommand::ApplySteering => {
                self.worker.apply_steering()?;
                self.response(Some(id.clone()), Payload::ApplySteering);
            }
            SessionCommand::LoadState => {
                self.response(Some(id.clone()), Payload::LoadState(Box::new(self.state())))
            }
            SessionCommand::LoadHistory => {
                let history = self
                    .history
                    .as_ref()
                    .map_or(SessionHistory::Preserve, |messages| {
                        SessionHistory::Replace {
                            messages: messages.as_ref().clone(),
                            prompt_deliveries: self.history_prompt_deliveries.clone(),
                        }
                    });
                self.response(Some(id.clone()), Payload::LoadHistory(history));
            }
            SessionCommand::LoadUsage => {
                self.response(Some(id.clone()), Payload::LoadUsage(self.session_usage()))
            }
            SessionCommand::ListModels => {
                self.catalog_response(Some(id.clone()), CatalogQuery::Models)
            }
            SessionCommand::ListModes => {
                self.catalog_response(Some(id.clone()), CatalogQuery::Modes)
            }
            SessionCommand::ListCommands => {
                self.catalog_response(Some(id.clone()), CatalogQuery::Commands)
            }
            SessionCommand::ListReasoningLevels => self.response(
                Some(id.clone()),
                Payload::ListReasoningLevels(self.reasoning_levels()),
            ),
            SessionCommand::Prompt {
                mode,
                message,
                images,
            } => {
                let requested_mode = mode;
                let mode = if mode == PromptMode::Steer && !super::supports_steering(self.harness) {
                    PromptMode::FollowUp
                } else {
                    mode
                };
                let worker_mode = worker_mode(mode);
                let images = images
                    .into_iter()
                    .map(|image| image.into_inline())
                    .collect::<Result<Vec<_>, _>>()?;
                let (tracked_message, content) = {
                    let mut content = vec![json!({"type": "text", "text": message})];
                    content.extend(images.iter().map(|image| json!({"type": "image", "data": image.data, "mimeType": image.mime_type})));
                    (message.clone(), json!(content))
                };
                let delivery_tracked = self.worker.tracks_prompt_delivery(worker_mode);
                let defer_response_until_delivery =
                    delivery_tracked && self.worker.can_cancel_prompt_before_delivery(worker_mode);
                let accepted =
                    match self
                        .worker
                        .submit_prompt(id.clone(), message, worker_mode, images)
                    {
                        Ok(accepted) => accepted,
                        Err(rejection) if rejection.reason == crate::RejectionReason::Other => {
                            return Err(rejection.message);
                        }
                        Err(rejection) => {
                            self.pending.push_back(SessionEvent::Response(
                                SessionResponse::prompt_rejected(
                                    id.clone(),
                                    requested_mode,
                                    rejection,
                                ),
                            ));
                            return Ok(id);
                        }
                    };
                self.pending_prompts.insert(
                    id.clone(),
                    PendingPrompt {
                        requested_mode,
                        state: PendingPromptState::AwaitingAdmission,
                    },
                );
                self.prompt_deliveries.push_back(PromptDelivery {
                    request_id: id.clone(),
                    mode,
                    message: tracked_message,
                    content,
                    delivery_tracked,
                    defer_response_until_delivery,
                    acknowledged: false,
                    delivered: false,
                    aborted: false,
                });
                if accepted {
                    self.finish_prompt_ack(id.clone(), Ok(()));
                }
            }
            SessionCommand::Abort => {
                self.worker.abort()?;
                self.stop_queue();
                self.response(Some(id.clone()), Payload::Abort);
            }
            SessionCommand::SelectModel { provider, model_id } => {
                self.worker.select_model(&provider, &model_id)?;
                self.model = Some((provider.clone(), model_id.clone()));
                self.sync_model_selection();
                let selected_model = self.catalog_model(&provider, &model_id);
                if !selected_model.service_tiers.is_empty() {
                    if self
                        .metadata
                        .service_tier
                        .as_ref()
                        .is_some_and(|tier| !selected_model.service_tiers.contains(tier))
                    {
                        self.metadata.service_tier = None;
                    }
                    self.metadata.service_tiers = selected_model.service_tiers.clone();
                }
                self.usage.context_window = self
                    .model
                    .as_ref()
                    .and_then(|(provider, id)| {
                        self.metadata
                            .models
                            .iter()
                            .find(|model| model["provider"] == *provider && model["id"] == *id)
                    })
                    .and_then(|model| model.get("contextWindow"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                self.response(Some(id.clone()), Payload::SelectModel(selected_model));
            }
            SessionCommand::SelectReasoning { level } => {
                self.worker.select_effort(&level)?;
                self.effort = Some(level);
                self.sync_model_selection();
                self.response(Some(id.clone()), Payload::SelectReasoning);
            }
            SessionCommand::ResetReasoning => {
                self.worker.reset_effort()?;
                self.effort = None;
                self.sync_model_selection();
                self.response(Some(id.clone()), Payload::SelectReasoning);
            }
            SessionCommand::SelectServiceTier { tier } => {
                if !self.metadata.service_tiers.contains(&tier) {
                    return Err("Service tier is not available for the selected model".into());
                }
                self.worker.select_service_tier(&tier)?;
                self.metadata.service_tier = Some(tier);
                self.response(Some(id.clone()), Payload::SelectServiceTier);
            }
            SessionCommand::SelectMode { mode } => {
                self.worker.select_mode(&mode)?;
                self.selected_mode = Some(mode);
                self.response(Some(id.clone()), Payload::SelectMode);
            }
            SessionCommand::Compact { .. } => {
                self.worker.compact()?;
                self.response(Some(id.clone()), Payload::Compact);
            }
            SessionCommand::Rename { name } => {
                self.worker.rename(&name)?;
                self.metadata.session_name = Some(name);
                self.response(Some(id.clone()), Payload::Rename);
            }
            SessionCommand::ExportHtml { .. } | SessionCommand::ForkAt { .. } => {
                return Err(format!(
                    "{} does not expose this command through its main-session bridge yet",
                    self.harness
                ));
            }
        }
        Ok(id)
    }

    fn respond(&mut self, response: ExtensionUiResponse) -> Result<(), String> {
        let response = match response {
            ExtensionUiResponse::Questions(response) => {
                return self.worker.respond_questions(response);
            }
            ExtensionUiResponse::Value { id, value } => WorkerInputResponse {
                id,
                value: Some(value),
                cancel: false,
            },
            ExtensionUiResponse::Confirmed { id, confirmed } => WorkerInputResponse {
                id,
                value: Some(if confirmed { "allow" } else { "decline" }.into()),
                cancel: false,
            },
            ExtensionUiResponse::Cancelled { id, .. } => WorkerInputResponse {
                id,
                value: None,
                cancel: true,
            },
        };
        self.worker.respond(response)
    }

    fn poll(&mut self) -> Option<SessionEvent> {
        if let Some(event) = self.pending.pop_front() {
            return Some(event);
        }
        self.drain_prompt_acks();
        if let Some(event) = self.pending.pop_front() {
            return Some(event);
        }
        for _ in 0..super::MAX_FILTERED_EVENTS_PER_POLL {
            let event = self.worker.poll();
            self.drain_prompt_acks();
            let Some(event) = event else {
                return self.pending.pop_front();
            };
            self.enqueue_worker_event(event);
            if let Some(event) = self.pending.pop_front() {
                return Some(event);
            }
        }
        std::thread::current().unpark();
        None
    }

    fn close(&mut self) -> Result<(), String> {
        self.worker.close()
    }
}

#[derive(Default)]
struct AssistantMessage {
    started: bool,
    source: Option<MessageSource>,
    completed: bool,
    content: BTreeMap<usize, Value>,
}

impl AssistantMessage {
    fn add_source(&self, message: &mut Value) {
        if let Some(source) = &self.source {
            source.insert_into(message.as_object_mut().expect("assistant message object"));
        }
    }

    fn clear(&mut self) {
        self.source = None;
        self.completed = false;
        self.started = false;
        self.content.clear();
    }

    fn append_delta(&mut self, index: usize, kind: &str, field: &str, delta: &str) {
        let part = self
            .content
            .entry(index)
            .or_insert_with(|| json!({"type": kind, field: ""}));
        append_content_text(part, field, delta);
    }

    fn text(&self) -> Option<&str> {
        self.content.values().rev().find_map(|part| {
            (part.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| part.get("text").and_then(Value::as_str))
                .flatten()
        })
    }

    fn append_text(&mut self, text: &str) -> usize {
        if let Some((index, part)) = self
            .content
            .iter_mut()
            .rev()
            .find(|(_, part)| part.get("type").and_then(Value::as_str) == Some("text"))
        {
            append_content_text(part, "text", text);
            return *index;
        }
        let index = self
            .content
            .last_key_value()
            .map_or(0, |(index, _)| index + 1);
        self.content
            .insert(index, json!({"type": "text", "text": text}));
        index
    }

    fn replace_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Some((_, part)) = self
            .content
            .iter_mut()
            .rev()
            .find(|(_, part)| part.get("type").and_then(Value::as_str) == Some("text"))
        {
            part["text"] = Value::String(text.to_owned());
        }
    }

    fn content(&self) -> Vec<Value> {
        self.content.values().cloned().collect()
    }
}

fn append_content_text(part: &mut Value, field: &str, delta: &str) {
    match part.get_mut(field) {
        Some(Value::String(text)) => text.push_str(delta),
        _ => part[field] = Value::String(delta.to_owned()),
    }
}

fn usage_json(usage: TokenUsage) -> Value {
    json!({
        "input": usage.input,
        "output": usage.output,
        "cacheRead": usage.cache_read,
        "cacheWrite": usage.cache_write,
        "totalTokens": usage.total(),
    })
}

fn interaction(input: WorkerInput) -> ExtensionUiRequest {
    ExtensionUiRequest::from_worker_input(input)
}

pub fn external_session_path(
    locator_root: &std::path::Path,
    harness: Backend,
    locator: &str,
) -> PathBuf {
    let encoded = url::form_urlencoded::byte_serialize(locator.as_bytes()).collect::<String>();
    locator_root.join(harness.as_str()).join(encoded)
}

pub(super) fn caller_session_path(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    locator: &str,
) -> Option<PathBuf> {
    config
        .locator_root()
        .map(|root| external_session_path(&root, harness, locator))
}

pub fn external_session_locator(harness: Backend, path: &std::path::Path) -> Option<String> {
    (path.parent()?.file_name()?.to_str()? == harness.as_str())
        .then(|| percent_decode(path.file_name()?.to_str()?))
        .flatten()
}

pub fn launch_session_locator(launch: &crate::SessionLaunch) -> Option<String> {
    match &launch.start {
        crate::SessionStart::New(_) => launch.session_id.clone(),
        crate::SessionStart::Resume(path) | crate::SessionStart::Fork(path) => {
            external_session_locator(launch.harness, path).or_else(|| launch.session_id.clone())
        }
    }
}

fn percent_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(bytes.get(index + 1).copied()?)?;
            let low = hex(bytes.get(index + 2).copied()?)?;
            decoded.push((high << 4) | low);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

const fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
#[path = "main_session_tests.rs"]
mod tests;
