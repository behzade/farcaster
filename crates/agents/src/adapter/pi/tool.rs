use serde_json::Value;

mod edit_diff;

use crate::{ToolCategory, ToolMetadata};

pub(super) fn annotate_pi_value(value: &mut Value) {
    if value.get("type").and_then(Value::as_str) == Some("tool_execution_end")
        && let Some(result) = value.get_mut("result")
    {
        annotate_edit_result(result);
    }
    if value.get("type").and_then(Value::as_str) == Some("tool_execution_start") {
        annotate_tool(value, "toolName", "args");
    }
    if let Some(message) = value.get_mut("message") {
        annotate_pi_message(message);
    }
    if let Some(messages) = value.get_mut("messages").and_then(Value::as_array_mut) {
        for message in messages {
            annotate_pi_message(message);
        }
    }
    if let Some(tool_call) = value.pointer_mut("/assistantMessageEvent/toolCall") {
        annotate_tool_call(tool_call);
    }
    if let Some(entries) = value.get_mut("entries").and_then(Value::as_array_mut) {
        for entry in entries {
            if let Some(message) = entry.get_mut("message") {
                annotate_pi_message(message);
            }
        }
    }
}

pub fn annotate_pi_message(message: &mut Value) {
    if message["role"] == "user"
        && message.get("piUserInvocation").is_none()
        && let Some(invocation) = skill_invocation(&message["content"])
    {
        message["piUserInvocation"] = Value::String(invocation);
    }
    if message.get("role").and_then(Value::as_str) == Some("toolResult") {
        annotate_edit_result(message);
    }
    if message.get("role").and_then(Value::as_str) != Some("assistant") {
        return;
    }
    if message["stopReason"] == "error" && message["errorMessage"] == "This operation was aborted" {
        message["stopReason"] = Value::String("aborted".into());
    }
    let Some(content) = message.get_mut("content").and_then(Value::as_array_mut) else {
        return;
    };
    for block in content {
        annotate_tool_call(block);
    }
}

pub(super) fn prompt_parts(content: &Value) -> Option<(&str, &[Value])> {
    if let Some(text) = content.as_str() {
        return Some((text, &[]));
    }
    let (first, images) = content.as_array()?.split_first()?;
    if first["type"] != "text" || images.iter().any(|block| block["type"] != "image") {
        return None;
    }
    Some((first["text"].as_str()?, images))
}

// Pi expands /skill:name before emitting a user message. Recover the command for
// live events and history while retaining the original content for the session.
fn skill_invocation(content: &Value) -> Option<String> {
    let (text, _) = prompt_parts(content)?;
    let (name, body) = text
        .strip_prefix("<skill name=\"")?
        .split_once("\" location=\"")?;
    if name.is_empty() || name.contains(['"', '<', '>']) || name.contains(char::is_whitespace) {
        return None;
    }
    let (_, body) = body.split_once("\">\nReferences are relative to ")?;
    let (_, suffix) = body.rsplit_once("\n</skill>")?;
    if suffix.is_empty() {
        Some(format!("/skill:{name}"))
    } else {
        Some(format!("/skill:{name} {}", suffix.strip_prefix("\n\n")?))
    }
}

fn annotate_edit_result(result: &mut Value) {
    if let Some(details) = result.get_mut("details")
        && let Some(diff) = details.get("diff").and_then(Value::as_str)
        && let Some(unified) = edit_diff::unified_diff(diff)
    {
        details["unifiedDiff"] = Value::String(unified);
    }
}

fn annotate_tool_call(block: &mut Value) {
    if block.get("type").and_then(Value::as_str) == Some("toolCall") {
        annotate_tool(block, "name", "arguments");
    }
}

fn annotate_tool(value: &mut Value, name_field: &str, args_field: &str) {
    let Some(name) = value.get(name_field).and_then(Value::as_str) else {
        return;
    };
    let args = value.get(args_field).unwrap_or(&Value::Null);
    let metadata = pi_tool_metadata(name, args);
    let mut metadata = serde_json::to_value(metadata).expect("tool metadata serializes");
    let native = value
        .pointer_mut("/toolMetadata/native")
        .map(Value::take)
        .unwrap_or_else(|| value.get(args_field).cloned().unwrap_or(Value::Null));
    metadata["native"] = native;
    value["toolMetadata"] = metadata;
}

fn pi_tool_metadata(name: &str, args: &Value) -> ToolMetadata {
    let name = name.strip_prefix("farcaster_").unwrap_or(name);
    let (category, verb, target_keys): (ToolCategory, Option<&str>, &[&str]) = match name {
        "read" => (ToolCategory::Read, Some("Read"), &["path"]),
        "grep" | "find" => (ToolCategory::Search, Some("Search"), &["path", "directory"]),
        "ls" => (ToolCategory::List, Some("List"), &["path"]),
        "write" => (ToolCategory::Change, Some("Write"), &["path"]),
        "edit" => (ToolCategory::Change, Some("Edit"), &["path"]),
        "bash" => (ToolCategory::Execute, Some("Run command"), &[]),
        "web_search" => (ToolCategory::Fetch, Some("Search web"), &["url"]),
        "web_fetch" | "fetch" => (ToolCategory::Fetch, Some("Fetch"), &["url"]),
        "worker_start" => (ToolCategory::Delegate, Some("Start worker"), &[]),
        "worker_send" => (ToolCategory::Delegate, Some("Message worker"), &[]),
        "worker_wait" => (ToolCategory::Delegate, Some("Wait for worker"), &[]),
        "worker_list" => (ToolCategory::Delegate, Some("List workers"), &[]),
        "worker_notices" => (ToolCategory::Other, Some("Worker notices"), &[]),
        "submit_review" => (ToolCategory::Other, Some("Submit review"), &[]),
        "workgraph_search" => (ToolCategory::Other, Some("Search workgraph"), &[]),
        "workgraph_patch" => (ToolCategory::Other, Some("Patch workgraph"), &[]),
        "workgraph_claim" => (ToolCategory::Other, Some("Claim workgraph task"), &[]),
        "workgraph_release" => (ToolCategory::Other, Some("Release workgraph task"), &[]),
        "workgraph_complete" => (ToolCategory::Other, Some("Complete workgraph task"), &[]),
        _ => (ToolCategory::Other, None, &[]),
    };
    let targets = string_targets(args, target_keys);
    let title = verb.map(|verb| match targets.first() {
        Some(target) => format!("{verb} {target}"),
        None => verb.to_owned(),
    });
    ToolMetadata {
        category: Some(category),
        title,
        targets,
        native: None,
    }
}

fn string_targets(args: &Value, keys: &[&str]) -> Vec<String> {
    keys.iter()
        .filter_map(|key| args.get(*key).and_then(Value::as_str))
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
#[path = "tool_tests.rs"]
mod tests;
