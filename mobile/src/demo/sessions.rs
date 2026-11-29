use farcaster_conversation::ConversationState;
use serde_json::{Value, json};

use super::replay::Replay;

pub(crate) const REPLAY_SESSION_ID: &str = "replay";
pub(crate) const SHOWCASE_SESSION_ID: &str = "showcase";

pub(crate) const STARTER_PROMPTS: &[&str] = &[
    "Explain how Farcaster streams transcripts",
    "Show a Rust example with syntax highlighting",
    "خلاصه وضعیت رابط کاربری را به فارسی بنویس",
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SessionKind {
    Replay,
    Showcase,
    Local,
}

pub(crate) struct DemoSession {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) project: String,
    pub(crate) branch: String,
    pub(crate) kind: SessionKind,
    pub(crate) conversation: ConversationState,
    pending_events: Vec<Value>,
    pending_cursor: usize,
    replay: Option<Replay>,
}

impl DemoSession {
    pub(crate) fn new_replay(cursor: usize) -> Self {
        let replay = Replay::new(cursor).expect("the bundled replay is valid JSONL");
        let conversation = replay.conversation.clone();
        Self {
            id: REPLAY_SESSION_ID.to_owned(),
            title: "Recorded replay".to_owned(),
            project: "farcaster".to_owned(),
            branch: "mobile-ui".to_owned(),
            kind: SessionKind::Replay,
            conversation,
            pending_events: Vec::new(),
            pending_cursor: 0,
            replay: Some(replay),
        }
    }

    pub(crate) fn new_showcase() -> Self {
        let mut conversation = ConversationState::default();
        for event in showcase_events() {
            conversation.reduce(&event);
        }
        Self {
            id: SHOWCASE_SESSION_ID.to_owned(),
            title: "Mobile UI & themes".to_owned(),
            project: "farcaster".to_owned(),
            branch: "main".to_owned(),
            kind: SessionKind::Showcase,
            conversation,
            pending_events: Vec::new(),
            pending_cursor: 0,
            replay: None,
        }
    }

    pub(crate) fn new_local(number: usize) -> Self {
        Self {
            id: format!("local-{number}"),
            title: "New chat".to_owned(),
            project: "farcaster".to_owned(),
            branch: "local-demo".to_owned(),
            kind: SessionKind::Local,
            conversation: ConversationState::default(),
            pending_events: Vec::new(),
            pending_cursor: 0,
            replay: None,
        }
    }

    pub(crate) fn replay_cursor(&self) -> usize {
        self.replay.as_ref().map_or(0, |replay| replay.cursor)
    }

    pub(crate) fn replay_finished(&self) -> bool {
        self.replay.as_ref().is_some_and(Replay::finished)
    }

    pub(crate) fn has_pending_stream(&self) -> bool {
        self.pending_cursor < self.pending_events.len()
            || self
                .replay
                .as_ref()
                .is_some_and(|replay| !replay.finished())
    }

    pub(crate) fn is_streaming(&self) -> bool {
        self.pending_cursor < self.pending_events.len()
    }

    pub(crate) fn restart_replay(&mut self) {
        if self.kind != SessionKind::Replay {
            return;
        }
        let replay = Replay::new(0).expect("the bundled replay is valid JSONL");
        self.conversation = replay.conversation.clone();
        self.replay = Some(replay);
        self.pending_events.clear();
        self.pending_cursor = 0;
    }

    pub(crate) fn submit_user_message(&mut self, prompt: &str) -> Option<usize> {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return None;
        }
        if self.kind == SessionKind::Local && self.conversation.items.is_empty() {
            self.title = summarize_title(trimmed);
        }
        let start = self.conversation.items.len();
        self.conversation.reduce(&message_end("user", trimmed));
        self.pending_events = demo_reply_events(trimmed);
        self.pending_cursor = 0;
        Some(start)
    }

    pub(crate) fn stop_stream(&mut self) -> Option<usize> {
        if self.pending_cursor < self.pending_events.len() {
            self.pending_events.clear();
            self.pending_cursor = 0;
            return self.conversation.reduce(&json!({"type": "agent_settled"}));
        }
        None
    }

    /// Advances either an interactive demo reply stream or the recorded replay.
    /// Returns `(changed_from, still_has_more)`.
    pub(crate) fn advance_stream(&mut self) -> (Option<usize>, bool) {
        if let Some(event) = self.pending_events.get(self.pending_cursor) {
            self.pending_cursor += 1;
            let changed = self.conversation.reduce(event);
            let more = self.pending_cursor < self.pending_events.len();
            return (changed, more);
        }
        if let Some(replay) = &mut self.replay {
            let changed = replay.advance();
            if changed.is_some() || replay.finished() {
                self.conversation = replay.conversation.clone();
            }
            return (changed, !replay.finished());
        }
        (None, false)
    }

    pub(crate) fn preview_text(&self) -> String {
        self.conversation
            .items
            .iter_rev()
            .find(|item| {
                matches!(
                    item.kind,
                    farcaster_conversation::TranscriptKind::User
                        | farcaster_conversation::TranscriptKind::Assistant
                )
            })
            .map(|item| {
                let text = item.complete_text();
                let first_line = text
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("");
                truncate_chars(first_line.trim(), 56)
            })
            .unwrap_or_else(|| "Empty local draft".to_owned())
    }
}

pub(crate) struct SessionStore {
    pub(crate) sessions: Vec<DemoSession>,
    pub(crate) active: usize,
    next_local_id: usize,
}

impl SessionStore {
    pub(crate) fn new(replay_cursor: usize, initial_session_id: Option<&str>) -> Self {
        let sessions = vec![
            DemoSession::new_replay(replay_cursor),
            DemoSession::new_showcase(),
        ];
        let active = initial_session_id
            .and_then(|id| sessions.iter().position(|session| session.id == id))
            .unwrap_or(0);
        Self {
            sessions,
            active,
            next_local_id: 1,
        }
    }

    pub(crate) fn active_session(&self) -> &DemoSession {
        &self.sessions[self.active]
    }

    pub(crate) fn active_session_mut(&mut self) -> &mut DemoSession {
        &mut self.sessions[self.active]
    }

    pub(crate) fn replay_cursor(&self) -> usize {
        self.sessions
            .iter()
            .find(|session| session.kind == SessionKind::Replay)
            .map_or(0, DemoSession::replay_cursor)
    }

    pub(crate) fn create_local_session(&mut self) -> usize {
        let session = DemoSession::new_local(self.next_local_id);
        self.next_local_id += 1;
        self.sessions.push(session);
        self.active = self.sessions.len() - 1;
        self.active
    }

    pub(crate) fn select(&mut self, index: usize) -> bool {
        if index < self.sessions.len() && index != self.active {
            self.active = index;
            return true;
        }
        false
    }
}

fn summarize_title(prompt: &str) -> String {
    let first_line = prompt
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("New chat")
        .trim();
    truncate_chars(first_line, 34)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let collected: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn message_end(role: &str, text: &str) -> Value {
    json!({
        "type": "message_end",
        "message": {
            "role": role,
            "content": [{"type": "text", "text": text}]
        }
    })
}

fn showcase_events() -> Vec<Value> {
    vec![
        message_end(
            "user",
            "Audit the mobile shell against Farcaster's themes and typography.",
        ),
        json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "thinking",
                    "thinking": "Checking Farcaster's official CSS theme tokens and transcript rhythm.\n\n1. Canvas (#1b1f20), Panel (#222321), Composer (#242522), Highlight (#383734), Text (#d6caad), Accent (#a3b86c).\n2. Bundle IBM Plex Sans, Lilex monospace, and Vazirmatn for Persian fallback.\n3. Replace boxy chat cards with Farcaster's calm editorial layout."
                }]
            }
        }),
        json!({
            "type": "tool_execution_start",
            "toolCallId": "call_read_theme",
            "toolName": "read",
            "args": { "path": "assets/themes/farcaster.css" }
        }),
        json!({
            "type": "tool_execution_end",
            "toolCallId": "call_read_theme",
            "toolName": "read",
            "isError": false,
            "result": {
                "content": [{
                    "type": "text",
                    "text": "--canvas: #1b1f20;\n--panel: #222321;\n--composer: #242522;\n--highlight: #383734;\n--text: #d6caad;\n--accent: #a3b86c;"
                }]
            }
        }),
        json!({
            "type": "tool_execution_start",
            "toolCallId": "call_edit_screen",
            "toolName": "edit",
            "args": {
                "path": "mobile/src/screen.rs",
                "oldText": "div().bg(rgb(0x16191d))",
                "newText": "div().bg(theme.colors.canvas)\n    .text_color(theme.colors.text)\n    .font(ui_font())"
            }
        }),
        json!({
            "type": "tool_execution_end",
            "toolCallId": "call_edit_screen",
            "toolName": "edit",
            "isError": false,
            "result": {
                "details": {
                    "diff": "-div().bg(rgb(0x16191d))\n+div().bg(theme.colors.canvas)\n+    .text_color(theme.colors.text)\n+    .font(ui_font())",
                    "firstChangedLine": 182
                }
            }
        }),
        json!({
            "type": "tool_execution_start",
            "toolCallId": "call_bash_test",
            "toolName": "bash",
            "args": { "command": "cargo test --manifest-path mobile/Cargo.toml" }
        }),
        json!({
            "type": "tool_execution_end",
            "toolCallId": "call_bash_test",
            "toolName": "bash",
            "isError": false,
            "result": {
                "content": [{
                    "type": "text",
                    "text": "test result: ok. 7 passed; 0 failed; 0 ignored"
                }]
            }
        }),
        message_end(
            "assistant",
            "The mobile app now uses all five official Farcaster themes parsed directly from `assets/themes/*.css`.\n\n### What changed\n- **Editorial transcript** — user prompts sit in a warm `highlight` surface while replies flow cleanly on `canvas`.\n- **Code blocks** — rendered in `Lilex` with live theme syntax colors and one-tap copy.\n- **Live theme switching** — tap the palette icon in the top bar to preview *Farcaster*, *Everforest*, and *Rosé Pine*.\n\n```rust\nlet theme = theme::find_theme(&checkpoint.theme);\ntheme.install(cx); // updates UI, syntax colors & Android system bars\n```",
        ),
        message_end("user", "نمایش متن فارسی روی موبایل چطور شده؟"),
        message_end(
            "assistant",
            "متن‌های فارسی اکنون با فونت وزیرمتن، چینش راست‌به‌چپ و شکستن خط دقیق نمایش داده می‌شوند تا هیچ بخشی از جمله از لبه صفحه بیرون نزند.",
        ),
        json!({"type": "agent_settled"}),
    ]
}

fn demo_reply_events(prompt: &str) -> Vec<Value> {
    let is_farsi = crate::rtl::contains_rtl(prompt);
    let reply = if is_farsi {
        "پیام شما در این نشست آزمایشی محلی دریافت شد. پس از اتصال به بک‌اند واقعی، پاسخ عامل کدنویسی به‌صورت زنده در همین ستون نمایش داده می‌شود."
    } else if prompt.to_ascii_lowercase().contains("rust")
        || prompt.to_ascii_lowercase().contains("code")
    {
        "Here is a syntax-highlighted Rust snippet styled with your active Farcaster theme:\n\n```rust\npub fn apply_theme(name: &str, cx: &mut App) {\n    let theme = find_theme(name);\n    theme.install(cx);\n}\n```\n\nTry switching between **Farcaster**, **Everforest Light**, and **Rosé Pine** from the top-right theme button."
    } else {
        "Received locally in demo mode. Farcaster normalizes backend events into a shared `ConversationState`, so this mobile transcript will stream live tool calls, thinking blocks, and code diffs identically once wired to a live backend.\n\n```bash\n./mobile/build-android.sh\n```"
    };

    let mut events = vec![
        json!({"type": "agent_start"}),
        json!({
            "type": "message_end",
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "thinking",
                    "thinking": format!("Preparing local demo reply for: {}", truncate_chars(prompt, 80))
                }]
            }
        }),
        json!({"type": "message_start", "message": {"role": "assistant", "content": []}}),
        json!({"type": "message_update", "assistantMessageEvent": {"type": "text_start", "contentIndex": 0}}),
    ];
    for chunk in reply.split_inclusive(' ') {
        events.push(json!({
            "type": "message_update",
            "assistantMessageEvent": {
                "type": "text_delta",
                "contentIndex": 0,
                "delta": chunk
            }
        }));
    }
    events.push(message_end("assistant", reply));
    events.push(json!({"type": "agent_settled"}));
    events
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;
