use super::*;
use std::borrow::Cow;

impl ConversationState {
    pub(super) fn tool_index(&self, id: &str) -> Option<usize> {
        self.items.rposition(|item| {
            item.kind == TranscriptKind::Tool && item.tool_call_id.as_deref() == Some(id)
        })
    }

    pub(super) fn start_tool(&mut self, event: &Value) {
        let id = text_field(event, "toolCallId");
        let name = text_field(event, "toolName");
        let args_value = event.get("args");
        let mut details = ToolDetails::from_call(&name, args_value, event.get("toolMetadata"));
        details.state = ToolExecutionState::Running;
        let presentation = args_value.and_then(|args| tool_presentation(&name, args));
        let args = args_value
            .map(|args| format_tool_arguments(&name, args))
            .unwrap_or_default();
        if let Some(index) = self.tool_index(&id) {
            let mut item = self.items[index].clone();
            let value = Arc::make_mut(&mut item);
            value.label = display_tool_name(&name);
            value.text = args;
            value.tool_presentation = presentation;
            if let Some(previous) = &value.tool_details {
                details.result.clone_from(&previous.result);
                if event.get("toolMetadata").is_none() {
                    details.metadata.clone_from(&previous.metadata);
                }
            }
            value.tool_details = Some(Arc::new(details));
            value.streaming = true;
            self.items.set(index, item);
            self.tools.insert(id, index);
            return;
        }
        self.items.push(Arc::new(TranscriptItem {
            kind: TranscriptKind::Tool,
            label: display_tool_name(&name),
            text: args,
            images: Arc::default(),
            files: Arc::default(),
            stream_chunks: Arc::default(),
            git: None,
            streaming: true,
            is_error: false,
            tool_call_id: Some(id.clone()),
            tool_output: String::new(),
            tool_presentation: presentation,
            tool_details: Some(Arc::new(details)),
            tool_review: None,
            invocation: None,
            submission_id: None,
        }));
        self.tools.insert(id, self.items.len() - 1);
    }

    pub(super) fn update_tool_metadata(&mut self, event: &Value) -> bool {
        let id = event
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let Some(index) = self.tool_index(id) else {
            return false;
        };
        let current = &self.items[index];
        let Some(details) = &current.tool_details else {
            return false;
        };
        let metadata = event
            .get("toolMetadata")
            .filter(|metadata| !details.metadata.matches_value(metadata))
            .and_then(|metadata| serde_json::from_value(metadata.clone()).ok())
            .filter(|metadata| *metadata != details.metadata);
        let args = event.get("args");
        let changed_args = args
            .filter(|args| current.text.is_empty() || !json_eq_in_order(args, &details.arguments));
        let arguments_changed = changed_args.is_some_and(|args| *args != details.arguments);
        let text = changed_args
            .map(|args| format_tool_arguments(&details.name, args))
            .filter(|text| *text != current.text);
        let presentation = args.map(|args| tool_presentation(&details.name, args));
        if metadata.is_none()
            && !arguments_changed
            && text.is_none()
            && presentation
                .as_ref()
                .is_none_or(|next| *next == current.tool_presentation)
        {
            return false;
        }
        let mut item = current.clone();
        let value = Arc::make_mut(&mut item);
        let details = Arc::make_mut(value.tool_details.as_mut().expect("checked tool details"));
        if let Some(metadata) = metadata {
            details.metadata = metadata;
        }
        if let Some(args) = changed_args {
            details.arguments = args.clone();
        }
        if let Some(text) = text {
            value.text = text;
        }
        if let Some(presentation) = presentation {
            value.tool_presentation = presentation;
        }
        self.items.set(index, item);
        true
    }

    pub(super) fn update_tool(&mut self, event: &Value) -> bool {
        let id = text_field(event, "toolCallId");
        let Some(index) = self.tools.get(&id).copied() else {
            return false;
        };
        let output = event
            .get("partialResult")
            .map(result_text)
            .unwrap_or_default();
        let Some(item) = self.items.get(index) else {
            return false;
        };
        if item.tool_output == output
            && item
                .tool_details
                .as_ref()
                .and_then(|details| details.result.as_ref())
                == event.get("partialResult")
        {
            return false;
        }
        let item = item.with_tool_output(output, event.get("partialResult"));
        self.items.set(index, Arc::new(item));
        true
    }

    pub(super) fn end_tool(&mut self, event: &Value) {
        let id = text_field(event, "toolCallId");
        let is_error = event
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(index) = self.tools.remove(&id)
            && let Some(item) = self.items.get(index)
        {
            let mut item = event.get("result").map_or_else(
                || item.as_ref().clone(),
                |result| apply_tool_result(item, result, false),
            );
            item.finish_tool(is_error);
            self.items.set(index, Arc::new(item));
        }
    }

    pub(super) fn review_tool(&mut self, event: &Value) {
        let id = text_field(event, "toolCallId");
        let state = match event.get("state").and_then(Value::as_str) {
            Some("reviewing") => ToolReviewState::Reviewing,
            Some("approved") => ToolReviewState::Approved,
            Some("blocked") => ToolReviewState::Blocked,
            _ => return,
        };
        let index = self
            .tools
            .get(&id)
            .copied()
            .or_else(|| self.tool_index(&id));
        let Some(index) = index else {
            return;
        };
        let Some(item) = self.items.get(index) else {
            return;
        };
        let mut item = item.clone();
        Arc::make_mut(&mut item).tool_review = Some(ToolReview {
            state,
            detail: event
                .get("detail")
                .and_then(Value::as_str)
                .map(str::to_owned),
        });
        self.items.set(index, item);
    }
}

pub(super) fn tool_name(value: &Value) -> Option<&str> {
    value
        .get("name")
        .or_else(|| value.get("toolName"))
        .and_then(Value::as_str)
}

pub(super) fn tool_arguments(value: &Value) -> String {
    value
        .get("arguments")
        .map_or_else(String::new, |arguments| {
            format_tool_arguments(tool_name(value).unwrap_or_default(), arguments)
        })
}

fn json_eq_in_order(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left.iter().zip(right).all(|((key, left), (other, right))| {
                    key == other && json_eq_in_order(left, right)
                })
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| json_eq_in_order(left, right))
        }
        _ => left == right,
    }
}

pub(super) fn format_tool_arguments(name: &str, arguments: &Value) -> String {
    if name == "request_user_input"
        && let Some(script) = arguments.get("script").and_then(Value::as_str)
        && !script.is_empty()
    {
        let question = arguments
            .get("question")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        return if question.is_empty() {
            format!("{COMMAND_BLOCK_PREFIX}{script}")
        } else {
            format!("{question}\n\n{COMMAND_BLOCK_PREFIX}{script}")
        };
    }
    readable_json(arguments)
}

const COMMAND_BLOCK_MARKER: &str = "\n\nCommand:\n";
const COMMAND_BLOCK_PREFIX: &str = "Command:\n";

pub fn split_command_block(text: &str) -> Option<(&str, &str)> {
    if let Some(index) = text.rfind(COMMAND_BLOCK_MARKER) {
        return Some((&text[..index], &text[index + COMMAND_BLOCK_MARKER.len()..]));
    }
    text.strip_prefix(COMMAND_BLOCK_PREFIX)
        .map(|command| ("", command))
}

pub(super) fn tool_presentation(name: &str, arguments: &Value) -> Option<ToolPresentation> {
    let path = arguments
        .get("path")
        .or_else(|| arguments.get("file_path"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    match CommonTool::from_name(name) {
        Some(CommonTool::Edit) => {
            Some(ToolPresentation::edit(path, preview_edit_counts(arguments)))
        }
        Some(CommonTool::Write) => arguments
            .get("content")
            .and_then(Value::as_str)
            .map(|content| ToolPresentation::write(path, content)),
        Some(CommonTool::Read | CommonTool::Bash) | None => None,
    }
}

fn preview_edit_counts(arguments: &Value) -> (usize, usize) {
    if let Some(diff) = arguments.get("diff").and_then(Value::as_str) {
        return change_counts(diff);
    }
    if let Some(changes) = arguments.get("changes").and_then(Value::as_array) {
        return changes.iter().fold((0usize, 0usize), |counts, change| {
            let (additions, deletions) = change
                .get("diff")
                .and_then(Value::as_str)
                .map(change_counts)
                .unwrap_or_default();
            (
                counts.0.saturating_add(additions),
                counts.1.saturating_add(deletions),
            )
        });
    }
    let edits = arguments.get("edits").and_then(Value::as_array);
    let legacy = arguments
        .get("oldText")
        .and_then(Value::as_str)
        .zip(arguments.get("newText").and_then(Value::as_str));
    if let Some(edits) = edits {
        return edit_pair_counts(edits.iter().filter_map(|edit| {
            edit.get("oldText")
                .and_then(Value::as_str)
                .zip(edit.get("newText").and_then(Value::as_str))
        }));
    }
    edit_pair_counts(legacy)
}

fn edit_pair_counts<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> (usize, usize) {
    pairs
        .into_iter()
        .fold((0, 0), |(additions, deletions), (old, new)| {
            (
                additions.saturating_add(new.lines().count()),
                deletions.saturating_add(old.lines().count()),
            )
        })
}

impl TranscriptItem {
    fn with_tool_output(&self, output: String, result: Option<&Value>) -> Self {
        Self {
            kind: self.kind,
            label: self.label.clone(),
            text: self.text.clone(),
            images: self.images.clone(),
            files: self.files.clone(),
            stream_chunks: self.stream_chunks.clone(),
            git: self.git.clone(),
            streaming: self.streaming,
            is_error: self.is_error,
            tool_call_id: self.tool_call_id.clone(),
            tool_output: output,
            tool_presentation: self.tool_presentation.clone(),
            tool_details: self.tool_details.as_ref().map(|details| {
                Arc::new(ToolDetails {
                    name: details.name.clone(),
                    arguments: details.arguments.clone(),
                    result: result.cloned(),
                    metadata: details.metadata.clone(),
                    state: details.state,
                    viewport: None,
                })
            }),
            tool_review: self.tool_review.clone(),
            invocation: self.invocation.clone(),
            submission_id: self.submission_id.clone(),
        }
    }
}

pub(super) fn apply_tool_result(
    item: &TranscriptItem,
    result: &Value,
    message: bool,
) -> TranscriptItem {
    let normalized = super::attachments::content_blocks(result)
        .map(farcaster_agent_protocol::normalize_tool_output)
        .and_then(|blocks| match blocks {
            Cow::Owned(blocks) => Some(serde_json::json!({"content": blocks})),
            Cow::Borrowed(_) => None,
        });
    let content = normalized.as_ref().unwrap_or(result);
    let output = if message {
        message_text(content).into_owned()
    } else {
        result_text(content)
    };
    let mut item = item.with_tool_output(output, Some(result));
    item.images = super::history::content_images(content);
    item.files = Arc::new(super::attachments::result_files(content));
    item.finish_tool(
        result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    );
    let details = result.get("details");
    if let Some(diff) = details
        .and_then(|details| details.get("diff"))
        .and_then(Value::as_str)
        .filter(|diff| !diff.is_empty())
        && let Some(presentation) = item.tool_presentation.as_mut()
    {
        let first_changed_line = details
            .and_then(|details| details.get("firstChangedLine"))
            .and_then(Value::as_u64);
        presentation.apply_edit_result(diff, first_changed_line);
    }
    item
}

pub fn display_tool_name(name: &str) -> String {
    let title = name
        .trim()
        .split('_')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ");
    if title.is_empty() {
        "Tool".into()
    } else {
        title
    }
}

fn result_text(value: &Value) -> String {
    if let Some(blocks) = super::attachments::content_blocks(value) {
        let content_blocks = blocks
            .iter()
            .all(|block| block.get("type").and_then(Value::as_str).is_some());
        if !content_blocks {
            return readable_json(value);
        }
        return blocks
            .iter()
            .filter_map(|block| match block.get("type").and_then(Value::as_str) {
                Some("image" | "resource_link") => None,
                _ => Some(
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                        .unwrap_or_else(|| readable_json(block)),
                ),
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    readable_json(value)
}

fn readable_json(value: &Value) -> String {
    if let Some(raw) = value.as_str()
        && let Ok(parsed) = serde_json::from_str::<Value>(raw)
    {
        return readable_json(&parsed);
    }
    let mut output = String::new();
    write_readable_json(value, 0, &mut output);
    if output.is_empty() {
        "None".into()
    } else {
        output
    }
}

fn write_readable_json(value: &Value, depth: usize, output: &mut String) {
    match value {
        Value::Object(fields) if fields.is_empty() => output.push_str("None"),
        Value::Object(fields) => {
            for (index, (key, value)) in fields.iter().enumerate() {
                if index > 0 {
                    output.push('\n');
                }
                push_indent(output, depth);
                output.push_str(&display_field_name(key));
                output.push(':');
                if let Some(value) = readable_scalar(value) {
                    output.push(' ');
                    output.push_str(&value);
                } else {
                    output.push('\n');
                    write_readable_json(value, depth.saturating_add(1), output);
                }
            }
        }
        Value::Array(items) if items.is_empty() => output.push_str("None"),
        Value::Array(items) => {
            for (index, value) in items.iter().enumerate() {
                if index > 0 {
                    output.push('\n');
                }
                push_indent(output, depth);
                output.push('-');
                if let Some(value) = readable_scalar(value) {
                    output.push(' ');
                    output.push_str(&value);
                } else {
                    output.push('\n');
                    write_readable_json(value, depth.saturating_add(1), output);
                }
            }
        }
        value => output.push_str(&readable_scalar(value).unwrap_or_default()),
    }
}

fn readable_scalar(value: &Value) -> Option<Cow<'_, str>> {
    match value {
        Value::Null => Some("None".into()),
        Value::Bool(value) => Some(if *value { "Yes" } else { "No" }.into()),
        Value::Number(value) => Some(Cow::Owned(value.to_string())),
        Value::String(value) => Some(Cow::Borrowed(value)),
        Value::Array(_) | Value::Object(_) => None,
    }
}

fn push_indent(output: &mut String, depth: usize) {
    output.extend(std::iter::repeat_n(' ', depth.saturating_mul(2)));
}

fn display_field_name(name: &str) -> String {
    let mut words = String::with_capacity(name.len());
    let mut previous_was_lowercase = false;
    for character in name.chars() {
        if character == '_' {
            if !words.ends_with(' ') {
                words.push(' ');
            }
            previous_was_lowercase = false;
        } else {
            if character.is_uppercase() && previous_was_lowercase {
                words.push(' ');
            }
            words.extend(character.to_lowercase());
            previous_was_lowercase = character.is_lowercase();
        }
    }
    let mut characters = words.trim().chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}
