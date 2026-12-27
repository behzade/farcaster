use super::*;
use base64::Engine as _;
use std::borrow::Cow;

impl ConversationState {
    pub fn cache_usage(&self) -> CacheUsage {
        CacheUsage {
            read_tokens: self.cache_read_tokens,
            prompt_tokens: self.prompt_tokens,
        }
    }

    pub fn restore_cache_usage(&mut self, usage: CacheUsage) {
        if usage.prompt_tokens > self.prompt_tokens {
            self.cache_read_tokens = usage.read_tokens;
            self.prompt_tokens = usage.prompt_tokens;
            self.average_cache_hit_rate =
                Some(usage.read_tokens as f64 / usage.prompt_tokens as f64 * 100.0);
        }
    }

    pub fn from_history(backend: Option<agents::Backend>, messages: &[Value]) -> Self {
        let mut state = Self {
            backend,
            ..Self::default()
        };
        state.replace_history(messages);
        state
    }

    pub fn replace_history(&mut self, messages: &[Value]) {
        let previous_usage = self.cache_usage();
        let history_is_empty = messages.is_empty();
        let history_ids = messages
            .iter()
            .filter_map(|message| message.get("submissionId").and_then(Value::as_str))
            .collect::<std::collections::HashSet<_>>();
        let mut retained = std::mem::take(&mut self.submitted_users)
            .into_iter()
            .filter(|(id, entry)| {
                (entry.delivered && history_ids.contains(id.as_str()))
                    || !entry.delivered
                        && (entry.queued
                            || entry.unknown
                            || entry.delivery_tracked
                            || history_is_empty)
            })
            .filter_map(|(id, entry)| {
                let index = self
                    .items
                    .position(|item| Arc::ptr_eq(item, &entry.item))
                    .or_else(|| (!entry.is_visible()).then_some(usize::MAX))?;
                Some((index, id, entry))
            })
            .collect::<Vec<_>>();
        retained.sort_by_key(|(index, ..)| *index);
        self.items.clear();
        self.optimistic_user = None;
        self.submitted_users.extend(
            retained
                .iter()
                .map(|(_, id, entry)| (id.clone(), entry.clone())),
        );
        self.run_started_at = None;
        self.completed_runs = Arc::default();
        self.average_cache_hit_rate = None;
        self.cache_read_tokens = 0;
        self.prompt_tokens = 0;
        for message in messages {
            if message.get("role").and_then(Value::as_str) == Some("user")
                && let Some(id) = message.get("submissionId").and_then(Value::as_str)
            {
                let status = message
                    .get("deliveryStatus")
                    .cloned()
                    .unwrap_or_else(|| Value::String("delivered".into()));
                if let (Ok(message), Ok(status)) = (
                    serde_json::from_value::<farcaster_agent_protocol::DeliveredMessage>(
                        message.clone(),
                    ),
                    serde_json::from_value::<farcaster_agent_protocol::DeliveryStatus>(status),
                ) {
                    self.record_prompt_delivery(id, Some(&message), status);
                }
                continue;
            }
            if message.get("role").and_then(Value::as_str) == Some("assistant") {
                self.record_cache_hit_rate(message);
            }
            self.project_history_message(message);
        }
        self.restore_cache_usage(previous_usage);
        for (_, id, _) in retained {
            if let Some(entry) = self.submitted_users.get(&id)
                && entry.is_visible()
                && self
                    .items
                    .position(|item| Arc::ptr_eq(item, &entry.item))
                    .is_none()
            {
                self.items.push(entry.item.clone());
            }
        }
        self.live_message = None;
        self.content.clear();
        self.dirty_content.clear();
        self.projected_content.clear();
        self.tools.clear();
        self.optimistic_user = None;
    }

    pub(super) fn project_message(&self, message: &Value, streaming: bool) -> Vec<TranscriptItem> {
        let mut items = project_message_items(message);
        for item in &mut items {
            item.streaming = streaming;
            item.project_assistant(self.backend);
        }
        items
    }

    fn project_history_message(&mut self, message: &Value) {
        if message.get("role").and_then(Value::as_str) == Some("toolResult") {
            let id = message
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let previous = (!id.is_empty()).then(|| self.tool_index(id)).flatten();
            if let Some(call) = message.get("farcasterToolCall").filter(|call| {
                call.get("type").and_then(Value::as_str) == Some("toolCall")
                    && call.get("id").and_then(Value::as_str) == Some(id)
            }) {
                let mut call = call.clone();
                if let Some(details) =
                    previous.and_then(|index| self.items[index].tool_details.as_ref())
                {
                    if call.get("name").is_none() {
                        call["name"] = details.name.as_str().into();
                    }
                    if call.get("arguments").is_none() {
                        call["arguments"] = details.arguments.clone();
                    }
                    if call.get("toolMetadata").is_none() {
                        call["toolMetadata"] = serde_json::json!(details.metadata);
                    }
                }
                let call = serde_json::json!({"role":"assistant","content":[call]});
                if let Some(input) = project_message_items(&call).into_iter().next() {
                    let mut item = apply_tool_result(&input, message, true);
                    if message.get("farcasterToolState").and_then(Value::as_str) == Some("running")
                        && let Some(details) = item.tool_details.as_mut()
                    {
                        Arc::make_mut(details).state = ToolExecutionState::Running;
                    }
                    if let Some(index) = previous {
                        self.items.set(index, Arc::new(item));
                    } else {
                        self.items.push(Arc::new(item));
                    }
                    return;
                }
            }
            if let Some(index) = previous {
                let item = apply_tool_result(&self.items[index], message, true);
                self.items.set(index, Arc::new(item));
                return;
            }
        }
        let mut projected = self.project_message(message, false);
        if message.get("role").and_then(Value::as_str) == Some("toolResult") {
            for item in &mut projected {
                item.tool_output = std::mem::take(&mut item.text);
            }
        }
        self.items.extend(projected.into_iter().map(Arc::new));
    }
}

pub(super) fn peer_transcript_item(peer: PeerMessage) -> TranscriptItem {
    TranscriptItem {
        kind: TranscriptKind::PeerMessage,
        label: format!("Worker · {}", peer.from),
        text: peer.message,
        images: Arc::default(),
        files: Arc::default(),
        stream_chunks: Arc::default(),
        git: None,
        streaming: false,
        is_error: false,
        tool_call_id: None,
        tool_output: String::new(),
        tool_presentation: None,
        tool_details: None,
        tool_review: None,
        invocation: None,
        submission_id: None,
    }
}

/// Visible prompt and reply text, excluding tool calls, output and reasoning.
pub fn searchable_text(message: &Value, backend: Option<agents::Backend>) -> Vec<String> {
    let visible = |text: &str| adapter::searchable_reply(backend, text);
    match message.get("role").and_then(Value::as_str) {
        Some("user") => project_message_items(message)
            .into_iter()
            .filter(|item| item.kind == TranscriptKind::User && !item.text.is_empty())
            .map(|item| item.text)
            .collect(),
        Some("assistant") => match &message["content"] {
            Value::String(text) => visible(text).into_iter().collect(),
            Value::Array(parts) => parts
                .iter()
                .filter(|part| part["type"] == "text")
                .filter_map(|part| part["text"].as_str())
                .filter(|text| !text.is_empty())
                .filter_map(visible)
                .collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

pub(super) fn project_message_items(message: &Value) -> Vec<TranscriptItem> {
    let Some(role) = message.get("role").and_then(Value::as_str) else {
        return Vec::new();
    };
    let is_error = message
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || message.get("stopReason").and_then(Value::as_str) == Some("error");
    if role == "assistant" {
        let mut items: Vec<TranscriptItem> = message
            .get("content")
            .and_then(Value::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter_map(|block| {
                        let (kind, label, text) = match block.get("type").and_then(Value::as_str) {
                            Some("text") => (
                                TranscriptKind::Assistant,
                                String::new(),
                                block.get("text").and_then(Value::as_str)?.to_owned(),
                            ),
                            Some("thinking") => {
                                let thinking = block
                                    .get("thinking")
                                    .and_then(Value::as_str)
                                    .filter(|thinking| !thinking.trim().is_empty())?;
                                (TranscriptKind::Thinking, String::new(), thinking.to_owned())
                            }
                            Some("image") => {
                                (TranscriptKind::Assistant, String::new(), String::new())
                            }
                            Some("toolCall") => (
                                TranscriptKind::Tool,
                                tool_name(block)
                                    .map(display_tool_name)
                                    .unwrap_or_else(|| "Tool".into()),
                                tool_arguments(block),
                            ),
                            _ => return None,
                        };
                        Some(TranscriptItem {
                            kind,
                            label,
                            text,
                            images: if block.get("type").and_then(Value::as_str) == Some("image") {
                                content_images(block)
                            } else {
                                Arc::default()
                            },
                            files: Arc::default(),
                            stream_chunks: Arc::default(),
                            git: None,
                            streaming: false,
                            is_error: false,
                            tool_call_id: block
                                .get("id")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            tool_output: String::new(),
                            tool_presentation: tool_name(block).and_then(|name| {
                                block
                                    .get("arguments")
                                    .and_then(|arguments| tool_presentation(name, arguments))
                            }),
                            tool_details: (kind == TranscriptKind::Tool).then(|| {
                                Arc::new(ToolDetails::from_call(
                                    tool_name(block).unwrap_or("tool"),
                                    block.get("arguments"),
                                    block.get("toolMetadata"),
                                ))
                            }),
                            tool_review: None,
                            invocation: None,
                            submission_id: None,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if is_error && let Some(error) = assistant_error_text(message, !items.is_empty()) {
            items.push(model_error_item(error));
        }
        return items;
    }
    let projected_user = (role == "user").then(|| projected_user_message_text(message, true));
    if let Some(text) = projected_user.as_deref()
        && (PeerMessage::prompt_parts(text).is_some()
            || PeerMessage::sender_from_heading(text).is_some())
        && let Some(peer) = PeerMessage::from_prompt(&projected_user_message_text(message, false))
    {
        return vec![peer_transcript_item(peer)];
    }
    let (kind, label, display) = match role {
        "user" => (TranscriptKind::User, String::new(), true),
        "toolResult" => (
            TranscriptKind::Tool,
            message
                .get("toolName")
                .and_then(Value::as_str)
                .map(display_tool_name)
                .unwrap_or_else(|| "Tool".into()),
            true,
        ),
        "bashExecution" => (TranscriptKind::Tool, "Shell".into(), true),
        "custom" => (
            if message.get("customType").and_then(Value::as_str) == Some("subagent-result") {
                TranscriptKind::AgentResult
            } else {
                TranscriptKind::Custom
            },
            if message.get("customType").and_then(Value::as_str) == Some("subagent-result") {
                "Subagent result".into()
            } else {
                "Extension".into()
            },
            message.get("customType").and_then(Value::as_str) != Some("background-job-result")
                && message
                    .get("display")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
        ),
        "branchSummary" | "compactionSummary" => (TranscriptKind::Notice, "Summary".into(), true),
        _ => return Vec::new(),
    };
    if !display {
        return Vec::new();
    }
    let invocation = if kind == TranscriptKind::User {
        message
            .get("farcasterInvocationResolution")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                message
                    .get("piUserInvocation")
                    .and_then(Value::as_str)
                    .map(|_| message_text(message).into_owned())
            })
    } else {
        None
    };
    let (user_text, mut files) = projected_user
        .as_deref()
        .map(|text| {
            let (body, files) = super::split_pasted_files(text);
            ((body.len() != text.len()).then(|| body.to_owned()), files)
        })
        .unwrap_or_default();
    if kind == TranscriptKind::User {
        files.extend(super::attachments::result_files(message));
    }
    vec![TranscriptItem {
        kind: if is_error && kind != TranscriptKind::Tool {
            TranscriptKind::Error
        } else {
            kind
        },
        label,
        text: user_text.unwrap_or_else(|| {
            projected_user.map_or_else(|| message_text(message).into_owned(), Cow::into_owned)
        }),
        files: Arc::new(if kind == TranscriptKind::Tool {
            super::attachments::result_files(message)
        } else {
            files
        }),
        images: content_images(message),
        stream_chunks: Arc::default(),
        git: None,
        streaming: false,
        is_error,
        tool_call_id: message
            .get("toolCallId")
            .and_then(Value::as_str)
            .map(str::to_owned),
        tool_output: String::new(),
        tool_presentation: None,
        tool_details: None,
        tool_review: None,
        invocation,
        submission_id: (kind == TranscriptKind::User)
            .then(|| {
                message
                    .get("submissionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .flatten(),
    }]
}

pub(super) fn message_text(message: &Value) -> Cow<'_, str> {
    join_message_parts(message_text_parts(message), usize::MAX)
}

fn join_message_parts<'a>(
    mut parts: impl Iterator<Item = &'a str> + Clone,
    limit: usize,
) -> Cow<'a, str> {
    let Some(first) = parts.next() else {
        return Cow::Borrowed("");
    };
    if limit <= first.len() {
        return Cow::Borrowed(&first[..limit]);
    }
    let remaining_len = parts.clone().map(|part| part.len() + 1).sum::<usize>();
    if remaining_len == 0 {
        return Cow::Borrowed(first);
    }
    let capacity = (first.len() + remaining_len).min(limit);
    let mut text = String::with_capacity(capacity);
    text.push_str(first);
    for part in parts {
        if text.len() == capacity {
            break;
        }
        text.push('\n');
        text.push_str(&part[..part.len().min(capacity - text.len())]);
    }
    Cow::Owned(text)
}

fn projected_user_message_text(message: &Value, compact: bool) -> Cow<'_, str> {
    if let Some(text) = message
        .get("farcasterUserInvocation")
        .and_then(Value::as_str)
        .or_else(|| message.get("piUserInvocation").and_then(Value::as_str))
    {
        return Cow::Borrowed(if compact {
            super::attachments::pasted_file_summary(text)
        } else {
            text
        });
    }
    let parts = message_text_parts(message);
    let limit = if compact {
        super::attachments::pasted_file_summary_length(parts.clone().enumerate().flat_map(
            |(index, part)| {
                (index > 0)
                    .then_some("\n")
                    .into_iter()
                    .chain(std::iter::once(part))
            },
        ))
        .unwrap_or(usize::MAX)
    } else {
        usize::MAX
    };
    join_message_parts(parts, limit)
}

fn message_text_parts(message: &Value) -> impl Iterator<Item = &str> + Clone {
    let content = message.get("content");
    let mut parts = content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .peekable();
    let first = parts.next();
    let use_blocks = first.is_some_and(|text| !text.is_empty())
        || parts.peek().is_some()
        || content.and_then(Value::as_array).is_some_and(|blocks| {
            blocks
                .iter()
                .any(|block| block.get("type").and_then(Value::as_str) == Some("image"))
        });
    let first = match content.and_then(Value::as_str) {
        Some(text) => Some(text),
        None if use_blocks => first,
        None => message
            .get("summary")
            .and_then(Value::as_str)
            .or_else(|| message.get("output").and_then(Value::as_str)),
    };
    first.into_iter().chain(parts.filter(move |_| use_blocks))
}

fn message_text_equals(message: &Value, expected: &str) -> bool {
    let mut remaining = expected;
    for (index, part) in message_text_parts(message).enumerate() {
        if index > 0 {
            let Some(rest) = remaining.strip_prefix('\n') else {
                return false;
            };
            remaining = rest;
        }
        let Some(rest) = remaining.strip_prefix(part) else {
            return false;
        };
        remaining = rest;
    }
    remaining.is_empty()
}

pub fn matches_unlinked_prompt(message: &Value, resolved: &str) -> bool {
    message["role"] == "user"
        && message.get("submissionId").is_none()
        && message.get("farcasterUserInvocation").is_none()
        && message_text_equals(message, resolved)
}

pub fn annotate_prompt_presentations(
    messages: &mut [Value],
    presentations: &[farcaster_agent_protocol::PromptPresentation],
) {
    let submitted = messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            if message["role"] != "user" {
                return None;
            }
            Some((message.get("submissionId")?.as_str()?.to_owned(), index))
        })
        .collect::<HashMap<_, _>>();
    let mut cursor = 0;
    for presentation in presentations {
        let exact = presentation
            .submission_id
            .as_ref()
            .and_then(|id| submitted.get(id))
            .copied();
        let index = if let Some(index) = exact {
            index
        } else {
            let mut matches = messages[cursor..]
                .iter()
                .enumerate()
                .filter(|(_, message)| {
                    matches_unlinked_prompt(message, &presentation.resolved_message)
                });
            let Some((offset, _)) = matches.next() else {
                continue;
            };
            // Older backends may omit submission ids. A single match may restore the
            // display annotation, but must never attribute a repeated prompt by text.
            if presentation.submission_id.is_some() && matches.next().is_some() {
                continue;
            }
            cursor += offset + 1;
            cursor - 1
        };
        let message = &mut messages[index];
        let Some(message) = message.as_object_mut() else {
            continue;
        };
        message.insert(
            "farcasterUserInvocation".into(),
            presentation.display_message.clone().into(),
        );
        message.insert(
            "farcasterInvocationResolution".into(),
            presentation.invocation.clone().into(),
        );
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn user_message_text(message: &str, image_count: usize) -> String {
    let message = pasted_file_summary(message);
    if image_count == 0 {
        return message.to_owned();
    }
    let attachment = if image_count == 1 {
        "Attached image".to_owned()
    } else {
        format!("Attached {image_count} images")
    };
    if message.is_empty() {
        attachment
    } else {
        format!("{message}\n\n{attachment}")
    }
}

pub(super) fn decode_prompt_images(images: &[PromptImage]) -> Arc<Vec<Arc<EncodedImage>>> {
    Arc::new(
        images
            .iter()
            .filter_map(EncodedImage::from_prompt)
            .map(Arc::new)
            .collect(),
    )
}

pub(super) fn content_images(content: &Value) -> Arc<Vec<Arc<EncodedImage>>> {
    decode_images(
        super::attachments::content_blocks(content)
            .unwrap_or_else(|| std::slice::from_ref(content))
            .iter()
            .filter(|block| block.get("type").and_then(Value::as_str) == Some("image"))
            .filter_map(|block| {
                block
                    .get("data")
                    .and_then(Value::as_str)
                    .zip(block.get("mimeType").and_then(Value::as_str))
            }),
    )
}

fn decode_images<'a>(
    images: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Arc<Vec<Arc<EncodedImage>>> {
    Arc::new(
        images
            .into_iter()
            .filter_map(|(data, mime_type)| decode_image(data, mime_type))
            .collect(),
    )
}

fn decode_image(data: &str, mime_type: &str) -> Option<Arc<EncodedImage>> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    EncodedImage::new(bytes, mime_type).map(Arc::new)
}

fn assistant_error_text(message: &Value, has_content: bool) -> Option<String> {
    message
        .get("errorMessage")
        .and_then(Value::as_str)
        .filter(|error| !error.is_empty())
        .map(str::to_owned)
        .or_else(|| has_content.then(|| "Unknown error".into()))
}

fn model_error_item(text: String) -> TranscriptItem {
    TranscriptItem {
        kind: TranscriptKind::Error,
        label: "Model error".into(),
        text,
        images: Arc::default(),
        files: Arc::default(),
        stream_chunks: Arc::default(),
        git: None,
        streaming: false,
        is_error: true,
        tool_call_id: None,
        tool_output: String::new(),
        tool_presentation: None,
        tool_details: None,
        tool_review: None,
        invocation: None,
        submission_id: None,
    }
}
