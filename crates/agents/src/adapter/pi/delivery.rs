use std::{borrow::Cow, collections::VecDeque};

use serde::Deserialize as _;
use serde_json::{Value, json};

use crate::{
    SessionEvent,
    extensions::{PromptImage, PromptMode},
};

#[derive(Default)]
pub(super) struct Deliveries(VecDeque<(String, PromptMode, Value)>);

impl Deliveries {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn submitted(&mut self, id: String, mode: PromptMode, text: &str, images: &[PromptImage]) {
        let mut content = vec![json!({"type":"text", "text":text})];
        content.extend(images.iter().map(|image| {
            json!({
                "type":"image", "data":image.data, "mimeType":image.mime_type,
            })
        }));
        self.0.push_back((id, mode, content.into()));
    }

    pub fn reject(&mut self, id: &str) {
        self.0.retain(|(pending, _, _)| pending != id);
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn observe(&mut self, event: &Value) -> Option<SessionEvent> {
        if self.is_empty() {
            return None;
        }
        let message = &event["message"];
        if message["role"] != "user" {
            return None;
        }
        let content = if let Some(text) = message["content"].as_str() {
            Cow::Owned(json!([{"type":"text", "text":text}]))
        } else {
            Cow::Borrowed(&message["content"])
        };
        let index =
            self.0
                .iter()
                .enumerate()
                .filter(|(_, (_, _, pending))| pending == content.as_ref())
                .min_by_key(|(_, (_, mode, _))| match mode {
                    PromptMode::Normal => 0,
                    PromptMode::Steer => 1,
                    PromptMode::FollowUp => 2,
                })
                .map(|(index, _)| index)
                .or_else(|| {
                    // Pi resizes attached images before emitting user-message events, which
                    // carry no RPC request ID. Never use queue priority for an inexact match.
                    let mut candidates =
                        self.0.iter().enumerate().filter(|(_, (_, _, pending))| {
                            matches_resized_images(pending, &content)
                        });
                    let (index, _) = candidates.next()?;
                    candidates.next().is_none().then_some(index)
                })?;
        match event["type"].as_str()? {
            "message_start" => Some(SessionEvent::Stderr(String::new())),
            "message_end" => {
                let mut message = crate::DeliveredMessage::deserialize(message).ok()?;
                let (id, mode, _) = self.0.remove(index)?;
                message.queued = mode != PromptMode::Normal;
                message.delivery_tracked = true;
                message.prompt_mode = Some(mode);
                Some(SessionEvent::Activity(
                    crate::contract::PromptDelivery {
                        submission_id: id,
                        status: crate::DeliveryStatus::Delivered,
                        message: Some(message),
                    }
                    .into(),
                ))
            }
            _ => None,
        }
    }
}

fn matches_resized_images(pending: &Value, observed: &Value) -> bool {
    let (Some(pending), Some(observed)) = (pending.as_array(), observed.as_array()) else {
        return false;
    };
    let (Some((original, originals)), Some((rewritten, images))) =
        (pending.split_first(), observed.split_first())
    else {
        return false;
    };
    if originals.is_empty() || originals.len() != images.len() || rewritten["type"] != "text" {
        return false;
    }
    let Some(notes) = original["text"].as_str().and_then(|text| {
        rewritten["text"]
            .as_str()?
            .strip_prefix(text)?
            .strip_prefix("\n\n")
    }) else {
        return false;
    };
    let mut notes = notes.split('\n');
    for (original, image) in originals.iter().zip(images) {
        if original != image
            && (image["type"] != "image"
                || !matches!(image["mimeType"].as_str(), Some("image/png" | "image/jpeg"))
                || image["data"].as_str().is_none_or(str::is_empty)
                || !notes.next().is_some_and(is_resize_note))
        {
            return false;
        }
    }
    notes.next().is_none()
}

// Pi's formatDimensionNote output, not arbitrary text appended to a prompt.
fn is_resize_note(note: &str) -> bool {
    let dimensions = |value: &str| -> Option<(u32, u32)> {
        let (width, height) = value.split_once('x')?;
        let (width, height) = (width.parse().ok()?, height.parse().ok()?);
        (width > 0 && height > 0).then_some((width, height))
    };
    let Some((original, displayed, scale)) = (|| {
        let (original, rest) = note
            .strip_prefix("[Image: original ")?
            .split_once(", displayed at ")?;
        let (displayed, scale) = rest.split_once(". Multiply coordinates by ")?;
        let scale = scale.strip_suffix(" to map to original image.]")?;
        Some((dimensions(original)?, dimensions(displayed)?, scale))
    })() else {
        return false;
    };
    displayed.0 <= original.0
        && displayed.1 <= original.1
        && scale.split_once('.').is_some_and(|(whole, fraction)| {
            !whole.is_empty()
                && whole.bytes().all(|byte| byte.is_ascii_digit())
                && fraction.len() == 2
                && fraction.bytes().all(|byte| byte.is_ascii_digit())
        })
}

#[cfg(test)]
#[path = "delivery_tests.rs"]
mod tests;
