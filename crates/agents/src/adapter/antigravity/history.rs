use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
    sync::Arc,
};

use serde::Deserialize;
use serde_json::{Value, json};

const MAX_LOG_BYTES: u64 = 64 * 1024 * 1024;

pub(super) fn recover_text_tail(
    home: &Path,
    app_dir: &str,
    id: &str,
    replay: &mut crate::DiscoveredHistory,
) {
    let path = home
        .join(app_dir)
        .join("brain")
        .join(id)
        .join(".system_generated/logs/transcript_full.jsonl");
    let Ok(file) = File::open(path) else { return };
    if !file
        .metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_LOG_BYTES)
    {
        return;
    }
    let Some(tail) = missing_text_tail(
        BufReader::new(file.take(MAX_LOG_BYTES + 1)),
        &replay.messages,
    ) else {
        return;
    };
    if !tail.is_empty() {
        Arc::make_mut(&mut replay.messages).extend(tail);
    }
}

#[derive(Deserialize)]
struct Step {
    step_index: u64,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    content: Option<Value>,
}

fn missing_text_tail(log: impl BufRead, replay: &[Value]) -> Option<Vec<Value>> {
    // Keep ACP's richer prefix, including tools and attachments. Only append when
    // all visible ACP turns agree with the corresponding native turns in order.
    let mut prefix = replay
        .iter()
        .filter_map(|message| {
            let role = message["role"].as_str()?;
            if !matches!(role, "user" | "assistant") {
                return None;
            }
            let text = message["content"]
                .as_array()?
                .iter()
                .filter_map(|block| {
                    (block["type"] == "text")
                        .then(|| block["text"].as_str())
                        .flatten()
                })
                .collect::<String>();
            (!text.is_empty()).then_some((role, text))
        })
        .peekable();
    if !matches!(prefix.peek(), Some(("user", _))) {
        return None;
    }
    let mut previous_step = None;
    let mut tail = Vec::new();
    let mut bytes = 0;
    for line in log.split(b'\n') {
        let line = line.ok()?;
        bytes += line.len() as u64 + 1;
        if bytes > MAX_LOG_BYTES {
            return None;
        }
        let step: Step = serde_json::from_slice(&line).ok()?;
        if previous_step.is_some_and(|previous| step.step_index <= previous) {
            return None;
        }
        previous_step = Some(step.step_index);
        let (role, text) = match (
            step.kind.as_str(),
            step.status.as_str(),
            step.content.as_ref(),
        ) {
            ("USER_INPUT", "DONE", Some(Value::String(content))) => {
                let request = content.strip_prefix("<USER_REQUEST>\n")?;
                let (text, _) = request.rsplit_once("\n</USER_REQUEST>")?;
                ("user", text)
            }
            ("USER_INPUT", _, _) => return None,
            ("PLANNER_RESPONSE", "DONE", Some(Value::String(text))) => ("assistant", text.as_str()),
            _ => continue,
        };
        if text.is_empty() {
            continue;
        }
        if let Some((expected_role, expected_text)) = prefix.next() {
            if expected_role != role || expected_text != text {
                return None;
            }
        } else {
            tail.push(json!({"role":role,"content":[{"type":"text","text":text}]}));
        }
    }
    prefix.next().is_none().then_some(tail)
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
