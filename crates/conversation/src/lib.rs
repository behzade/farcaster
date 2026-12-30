mod adapter;
pub use adapter::GitActions;
#[path = "conversation/activity.rs"]
pub mod activity;
#[path = "conversation/display.rs"]
pub mod display;
#[path = "conversation/invocations.rs"]
pub mod invocations;
pub mod markdown_chunks;
pub mod markdown_structure;
pub mod transcript_loading;

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use farcaster_agent_protocol as agents;
use farcaster_agent_protocol::extensions as protocol;
use farcaster_utility as utility;
use serde_json::Value;

use crate::{
    agents::{CommonTool, PeerMessage},
    protocol::PromptImage,
    utility::persistent_vec::PersistentVec,
};

#[cfg(test)]
#[path = "conversation/compaction_tests.rs"]
mod compaction_tests;
#[cfg(test)]
#[path = "conversation/notices_tests.rs"]
mod notices_tests;

#[path = "conversation/attachments.rs"]
mod attachments;
#[path = "conversation/delivery.rs"]
mod delivery;
pub use delivery::{PendingReceipt, PendingReceiptRef};
pub use farcaster_agent_protocol::CacheUsage;
pub use farcaster_utility::persistent_vec::EditCursor as TranscriptCursor;
#[cfg(test)]
#[path = "conversation/delivery_tests.rs"]
mod delivery_tests;
#[path = "conversation/history.rs"]
mod history;
#[path = "conversation/images.rs"]
mod images;
pub use images::EncodedImage;
#[path = "conversation/stream.rs"]
mod stream;
#[path = "conversation/viewport.rs"]
mod viewport;
pub use viewport::viewport_item_matches;
#[path = "conversation/tool_details.rs"]
mod tool_details;
#[path = "conversation/tools.rs"]
mod tools;
pub use tool_details::{ToolDetails, ToolExecutionState};

#[cfg(any(test, feature = "test-support"))]
use attachments::pasted_file_summary;
pub use attachments::{FileAttachment, FileMetadata, split_prompt_files};
#[cfg(any(test, feature = "test-support"))]
use history::user_message_text;
pub use history::{annotate_prompt_presentations, matches_unlinked_prompt, searchable_text};
use history::{decode_prompt_images, message_text, peer_transcript_item, project_message_items};
use tools::{apply_tool_result, tool_arguments, tool_name, tool_presentation};
pub use tools::{display_tool_name, split_command_block};

const MAX_DIAGNOSTICS: usize = 32;
const STREAM_CHUNK_BYTES: usize = 2 * 1024;
const STREAM_TAIL_MAX_BYTES: usize = STREAM_CHUNK_BYTES;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
#[derive(minicbor::Encode, minicbor::Decode)]
pub enum RunStatus {
    #[n(0)]
    Draft,
    #[n(1)]
    Done,
    #[n(2)]
    Working,
    #[n(3)]
    Compacting,
    #[n(4)]
    Retrying,
    #[n(5)]
    NeedsInput,
    #[n(6)]
    Waiting,
    #[n(7)]
    Stopped,
    #[n(8)]
    Failed,
    #[default]
    #[serde(other)]
    #[n(9)]
    Invalid,
}

impl RunStatus {
    pub fn is_working(self) -> bool {
        matches!(
            self,
            Self::Working | Self::Compacting | Self::Retrying | Self::Waiting
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Invalid => "",
            Self::Draft => "Draft",
            Self::Done => "Done",
            Self::Working => "Working",
            Self::Compacting => "Compacting",
            Self::Retrying => "Retrying",
            Self::NeedsInput => "Needs input",
            Self::Waiting => "Waiting",
            Self::Stopped => "Stopped",
            Self::Failed => "Failed",
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub enum TranscriptKind {
    User,
    Assistant,
    Thinking,
    Tool,
    Error,
    Notice,
    Compaction(CompactionState),
    Custom,
    AgentResult,
    PeerMessage,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompactionState {
    Completed,
    Unconfirmed,
    Aborted,
    Failed,
    Interrupted,
}

impl CompactionState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Completed => "Context compacted",
            Self::Unconfirmed => "Compaction ended without a confirmed checkpoint",
            Self::Aborted => "Compaction cancelled",
            Self::Failed => "Compaction failed",
            Self::Interrupted => "Compaction interrupted",
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub struct ToolPresentation {
    path: String,
    additions: usize,
    deletions: usize,
    first_changed_line: Option<u64>,
}

impl ToolPresentation {
    fn edit(path: String, (additions, deletions): (usize, usize)) -> Self {
        Self {
            path,
            additions,
            deletions,
            first_changed_line: None,
        }
    }

    fn write(path: String, content: &str) -> Self {
        Self {
            path,
            additions: content.lines().count(),
            deletions: 0,
            first_changed_line: None,
        }
    }

    fn apply_edit_result(&mut self, diff: &str, first_changed_line: Option<u64>) {
        (self.additions, self.deletions) = change_counts(diff);
        self.first_changed_line = first_changed_line;
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub const fn counts(&self) -> (usize, usize) {
        (self.additions, self.deletions)
    }

    pub const fn first_changed_line(&self) -> Option<u64> {
        self.first_changed_line
    }
}

fn change_counts(diff: &str) -> (usize, usize) {
    diff.lines().fold((0, 0), |(additions, deletions), line| {
        match line.as_bytes().first() {
            Some(b'+') => (additions + 1, deletions),
            Some(b'-') => (additions, deletions + 1),
            _ => (additions, deletions),
        }
    })
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolReviewState {
    Reviewing,
    Approved,
    Blocked,
}

impl ToolReviewState {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Reviewing => "in progress",
            Self::Approved => "approved",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub struct ToolReview {
    pub state: ToolReviewState,
    pub detail: Option<String>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub struct TranscriptItem {
    pub kind: TranscriptKind,
    pub label: String,
    pub text: String,
    #[serde(skip)]
    pub images: Arc<Vec<Arc<EncodedImage>>>,
    pub files: Arc<Vec<FileAttachment>>,
    pub stream_chunks: Arc<Vec<Arc<str>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<Arc<GitActions>>,
    pub streaming: bool,
    pub is_error: bool,
    pub tool_call_id: Option<String>,
    pub tool_output: String,
    pub tool_presentation: Option<ToolPresentation>,
    pub tool_details: Option<Arc<ToolDetails>>,
    pub tool_review: Option<ToolReview>,
    pub invocation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission_id: Option<String>,
}

impl TranscriptItem {
    pub fn has_attachments(&self) -> bool {
        !self.images.is_empty() || !self.files.is_empty()
    }

    pub fn complete_text(&self) -> String {
        if self.stream_chunks.is_empty() {
            return self.text.clone();
        }
        let mut text = String::with_capacity(
            self.stream_chunks
                .iter()
                .map(|chunk| chunk.len())
                .sum::<usize>()
                + self.text.len(),
        );
        for chunk in self.stream_chunks.iter() {
            text.push_str(chunk);
        }
        text.push_str(&self.text);
        text
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QueueState {
    pub saved: Vec<SavedPrompt>,
    pub steering: Vec<String>,
    pub follow_up: Vec<String>,
    pub steering_ids: Vec<String>,
    pub follow_up_ids: Vec<String>,
    /// Backend request ID to local submission ID for the current queue.
    pub client_submission_ids: HashMap<String, String>,
    pub cancellable_ids: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedPrompt {
    pub id: i64,
    pub target: String,
    pub text: String,
    pub image_count: usize,
    pub sendable: bool,
}

impl QueueState {
    pub fn can_cancel(&self, id: &str) -> bool {
        !id.is_empty() && self.cancellable_ids.iter().any(|candidate| candidate == id)
    }

    fn acknowledge(&mut self, message: &str) {
        for (queue, ids) in [
            (&mut self.steering, &mut self.steering_ids),
            (&mut self.follow_up, &mut self.follow_up_ids),
        ] {
            if let Some(index) = queue.iter().position(|queued| queued == message) {
                queue.remove(index);
                if index < ids.len() {
                    let id = ids.remove(index);
                    self.client_submission_ids.remove(&id);
                    self.cancellable_ids.retain(|candidate| candidate != &id);
                }
                return;
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConversationState {
    backend: Option<agents::Backend>,
    pub items: PersistentVec<Arc<TranscriptItem>>,
    pub queue: QueueState,
    pub running: bool,
    pub waiting: bool,
    run_started_at: Option<usize>,
    pub completed_runs: Arc<Vec<std::ops::Range<usize>>>,
    pub settled: bool,
    pub compacting: bool,
    pub retrying: bool,
    pub average_cache_hit_rate: Option<f64>,
    pub diagnostics: Vec<String>,
    cache_read_tokens: u64,
    prompt_tokens: u64,
    live_message: Option<LiveMessage>,
    content: BTreeMap<usize, PartialContent>,
    dirty_content: std::collections::BTreeSet<usize>,
    projected_content: std::collections::BTreeSet<usize>,
    tools: HashMap<String, usize>,
    optimistic_user: Option<Arc<TranscriptItem>>,
    submitted_users: HashMap<String, delivery::SubmittedUser>,
    next_submission_order: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LiveMessage {
    start: usize,
    len: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct PartialContent {
    kind: PartialKind,
    label: String,
    value: String,
    chunks: Arc<Vec<Arc<str>>>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum PartialKind {
    #[default]
    Text,
    Thinking,
    ToolCall,
}

impl ConversationState {
    pub fn set_backend(&mut self, backend: Option<agents::Backend>) {
        self.backend = backend;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn push_local_user(
        &mut self,
        message: String,
        image_count: usize,
        invocation: bool,
    ) -> Arc<TranscriptItem> {
        self.push_local_user_with_images(
            user_message_text(&message, image_count),
            Arc::default(),
            invocation.then(String::new),
        )
    }

    #[cfg(test)]
    pub fn push_local_invocation(
        &mut self,
        message: String,
        image_count: usize,
        resolution: String,
    ) -> Arc<TranscriptItem> {
        self.push_local_user_with_images(
            user_message_text(&message, image_count),
            Arc::default(),
            Some(resolution),
        )
    }

    pub fn push_local_user_with_prompt_images(
        &mut self,
        message: String,
        images: &[PromptImage],
        invocation: bool,
    ) -> Arc<TranscriptItem> {
        self.push_local_user_with_images(
            message,
            decode_prompt_images(images),
            invocation.then(String::new),
        )
    }

    pub fn push_local_invocation_with_prompt_images(
        &mut self,
        message: String,
        images: &[PromptImage],
        resolution: String,
    ) -> Arc<TranscriptItem> {
        self.push_local_user_with_images(message, decode_prompt_images(images), Some(resolution))
    }

    pub fn push_local_user_with_images(
        &mut self,
        message: String,
        images: Arc<Vec<Arc<EncodedImage>>>,
        invocation: Option<String>,
    ) -> Arc<TranscriptItem> {
        let (message, files) = split_prompt_files(&message);
        let item = Arc::new(TranscriptItem {
            kind: TranscriptKind::User,
            label: String::new(),
            text: message.to_owned(),
            images,
            files: Arc::new(files),
            stream_chunks: Arc::default(),
            git: None,
            streaming: false,
            is_error: false,
            tool_call_id: None,
            tool_output: String::new(),
            tool_presentation: None,
            tool_details: None,
            tool_review: None,
            invocation,
            submission_id: None,
        });
        self.append_local_user(item.clone());
        item
    }

    pub fn append_local_user(&mut self, item: Arc<TranscriptItem>) {
        self.items.push(item.clone());
        self.optimistic_user = Some(item);
    }

    pub fn rollback_local_user(&mut self, optimistic: &Arc<TranscriptItem>) -> bool {
        let Some(index) = self.items.rposition(|item| Arc::ptr_eq(item, optimistic)) else {
            return false;
        };
        self.remove_transcript_item(index);
        if self
            .optimistic_user
            .as_ref()
            .is_some_and(|item| Arc::ptr_eq(item, optimistic))
        {
            self.optimistic_user = None;
        }
        true
    }

    fn remove_transcript_item(&mut self, index: usize) {
        self.items.remove(index);
        let shift = |offset: usize| offset - usize::from(offset > index);
        if let Some(live) = &mut self.live_message {
            if index < live.start {
                live.start -= 1;
            } else if index < live.start + live.len {
                live.len -= 1;
            }
        }
        self.tools.retain(|_, offset| {
            if *offset == index {
                return false;
            }
            *offset = shift(*offset);
            true
        });
        self.run_started_at = self.run_started_at.map(shift);
        for range in Arc::make_mut(&mut self.completed_runs) {
            range.start = shift(range.start);
            range.end = shift(range.end);
        }
    }

    pub fn has_active_turn(&self) -> bool {
        self.running || self.waiting
    }

    pub fn begin_run(&mut self) {
        if !self.has_active_turn() || self.run_started_at.is_none() {
            self.run_started_at = Some(self.items.len());
        }
        self.running = true;
    }

    pub fn active_run_start(&self) -> Option<usize> {
        self.running.then(|| {
            self.run_started_at
                .unwrap_or_else(|| {
                    self.items
                        .rposition(|item| item.kind == TranscriptKind::User)
                        .unwrap_or(0)
                })
                .min(self.items.len())
        })
    }

    pub fn awaiting_first_activity(&self) -> bool {
        self.active_run_start().is_some_and(|start| {
            self.items.iter_from(start).all(|item| match item.kind {
                TranscriptKind::User | TranscriptKind::PeerMessage => true,
                TranscriptKind::Assistant => {
                    !item.has_attachments()
                        && item.text.trim_start().is_empty()
                        && item
                            .stream_chunks
                            .iter()
                            .all(|chunk| chunk.trim_start().is_empty())
                }
                _ => false,
            })
        })
    }

    pub fn ended_in_error(&self) -> bool {
        self.items
            .iter_rev()
            .find(|item| {
                !matches!(
                    item.kind,
                    TranscriptKind::Notice | TranscriptKind::Compaction(_)
                )
            })
            .is_some_and(|item| item.kind == TranscriptKind::Error)
    }

    pub fn push_transport_error(&mut self, message: String) {
        self.running = false;
        self.waiting = false;
        self.items.push(Arc::new(TranscriptItem {
            kind: TranscriptKind::Error,
            label: "Connection error".into(),
            text: message,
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
        }));
    }

    pub fn push_extension_notice(&mut self, message: String) -> usize {
        let index = self.items.len().saturating_sub(1);
        if let Some(last) = self.items.last()
            && last.kind == TranscriptKind::Notice
            && last.label == "Extension"
            && self.run_started_at != Some(self.items.len())
        {
            let mut item = last.clone();
            let text = &mut Arc::make_mut(&mut item).text;
            text.push('\n');
            text.push_str(&message);
            self.items.set(index, item);
            return index;
        }
        let index = self.items.len();
        self.items.push(Arc::new(TranscriptItem {
            kind: TranscriptKind::Notice,
            label: "Extension".into(),
            text: message,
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
        }));
        index
    }

    pub fn push_extension_error(&mut self, message: String) {
        self.items.push(Arc::new(TranscriptItem {
            kind: TranscriptKind::Error,
            label: "Extension error".into(),
            text: message,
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
        }));
    }

    pub fn push_local_error(&mut self, label: &str, message: String) {
        self.push_local_error_with_details(label, message, String::new());
    }

    pub fn push_local_error_with_details(&mut self, label: &str, message: String, details: String) {
        self.items.push(Arc::new(TranscriptItem {
            kind: TranscriptKind::Error,
            label: label.into(),
            text: message,
            images: Arc::default(),
            files: Arc::default(),
            stream_chunks: Arc::default(),
            git: None,
            streaming: false,
            is_error: true,
            tool_call_id: None,
            tool_output: details,
            tool_presentation: None,
            tool_details: None,
            tool_review: None,
            invocation: None,
            submission_id: None,
        }));
    }
}

fn text_field(value: &Value, field: &str) -> String {
    value
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}
fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}
#[cfg(test)]
#[path = "conversation/conversation_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "conversation/receipt_fallback_tests.rs"]
mod receipt_fallback_tests;

#[cfg(test)]
#[path = "conversation/output_images_tests.rs"]
mod output_images_tests;
