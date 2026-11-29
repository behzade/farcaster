use farcaster_conversation::ConversationState;
use serde_json::{Value, json};

const RECORDED_EVENTS: &str = include_str!("fixtures/recorded_session.jsonl");

const HISTORY: &[(&str, &str)] = &[
    (
        "Where does the session list come from?",
        "The session catalog tracks local and imported conversations. Each row shows the last activity and whether a worker is still running.",
    ),
    (
        "Show me the data flow.",
        "The adapter normalizes events before the conversation reducer updates the transcript. The view reads the resulting rows.\n\n```text\nAdapter → events → conversation → transcript\n```",
    ),
    (
        "Keep my place while I read earlier messages.",
        "When you scroll back, new output should leave your current position alone. Scroll to the end to follow live output again.",
    ),
    (
        "خلاصه را به فارسی بنویس.",
        "با رسیدن پیام‌های جدید، جای شما در متن حفظ می‌شود. برای دنبال کردن پاسخ، به انتهای گفتگو بروید.",
    ),
];

pub(crate) struct Replay {
    pub(crate) conversation: ConversationState,
    pub(crate) cursor: usize,
    events: Vec<Value>,
}

impl Replay {
    pub(crate) fn new(cursor: usize) -> serde_json::Result<Self> {
        let mut conversation = ConversationState::default();
        for (user, assistant) in HISTORY.iter().copied().cycle().take(24) {
            conversation.reduce(&message_end("user", user));
            conversation.reduce(&message_end("assistant", assistant));
        }

        let mut events = RECORDED_EVENTS
            .lines()
            .map(serde_json::from_str)
            .collect::<serde_json::Result<Vec<Value>>>()?;
        // The capture is deliberately short. Add a longer sample turn to exercise
        // changes in row height while streaming and while scrolled away from the tail.
        let reply = "The session is ready to replay. You can scroll up while this answer is still arriving. Your position should stay where you left it.\n\n```rust\nlet mut conversation = ConversationState::default();\nfor event in recorded_events {\n    conversation.reduce(&event);\n}\n```\n\nScroll back to the end to follow the rest of the answer. The draft below stays local to this test app.";
        events.extend([
            message_end("user", "Walk me through how the replay works."),
            json!({"type": "agent_start"}),
            json!({"type": "message_start", "message": {"role": "assistant", "content": []}}),
            json!({"type": "message_update", "assistantMessageEvent": {"type": "text_start", "contentIndex": 0}}),
        ]);
        events.extend(reply.split_inclusive(' ').map(|delta| {
            json!({"type": "message_update", "assistantMessageEvent": {
                "type": "text_delta", "contentIndex": 0, "delta": delta
            }})
        }));
        events.extend([
            message_end("assistant", reply),
            json!({"type": "agent_settled"}),
        ]);

        let cursor = cursor.min(events.len());
        for event in &events[..cursor] {
            conversation.reduce(event);
        }
        Ok(Self {
            conversation,
            cursor,
            events,
        })
    }

    pub(crate) fn advance(&mut self) -> Option<usize> {
        let event = self.events.get(self.cursor)?;
        self.cursor += 1;
        self.conversation.reduce(event)
    }

    pub(crate) fn finished(&self) -> bool {
        self.cursor == self.events.len()
    }
}

fn message_end(role: &str, text: &str) -> Value {
    json!({"type": "message_end", "message": {
        "role": role,
        "content": [{"type": "text", "text": text}]
    }})
}

#[cfg(test)]
#[path = "replay_tests.rs"]
mod tests;
