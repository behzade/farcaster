//! A portable transcript for native clients. Omit backing stream chunks,
//! attachment bytes and structured provider payloads.
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    FileAttachment, ToolDetails, ToolExecutionState, ToolPresentation, ToolReview, ToolReviewState,
    TranscriptItem, TranscriptKind, activity::ActivityPart, markdown_structure::markdown_html,
};

pub const ATTACHED_IMAGE_LABEL: &str = "Attached image";

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    User,
    Assistant,
    Thinking,
    Tool,
    Error,
    Notice,
}

impl From<TranscriptKind> for RowKind {
    fn from(kind: TranscriptKind) -> Self {
        match kind {
            TranscriptKind::User => Self::User,
            TranscriptKind::Assistant
            | TranscriptKind::AgentResult
            | TranscriptKind::PeerMessage => Self::Assistant,
            TranscriptKind::Thinking => Self::Thinking,
            TranscriptKind::Tool => Self::Tool,
            TranscriptKind::Error => Self::Error,
            TranscriptKind::Notice | TranscriptKind::Compaction(_) | TranscriptKind::Custom => {
                Self::Notice
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub index: u64,
    pub kind: RowKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    pub streaming: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<ActivityPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ActivityTool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ActivityToolStatus {
    AwaitingApproval,
    Rejected,
    Running,
    Succeeded,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityTool {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<ActivityToolStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub additions: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deletions: Option<u64>,
}

impl ActivityTool {
    fn from_item(item: &TranscriptItem, text: &mut String) -> Option<Self> {
        if item.kind != TranscriptKind::Tool {
            return None;
        }
        let review = item.tool_review.as_ref();
        let status = match review.map(|review| review.state) {
            Some(ToolReviewState::Reviewing) => Some(ActivityToolStatus::AwaitingApproval),
            Some(ToolReviewState::Blocked) => Some(ActivityToolStatus::Rejected),
            _ => match item.tool_execution_state() {
                Some(ToolExecutionState::Running) => Some(ActivityToolStatus::Running),
                Some(ToolExecutionState::Succeeded) => Some(ActivityToolStatus::Succeeded),
                Some(ToolExecutionState::Failed) => Some(ActivityToolStatus::Failed),
                _ => None,
            },
        };
        let details = item.tool_details.as_deref();
        let command = details
            .and_then(|details| details.display_command())
            .map(|command| command.into_owned());
        let presentation = item.tool_presentation.as_ref();
        let counts = presentation.map(ToolPresentation::counts);
        let mut targets = Vec::new();
        for target in details
            .into_iter()
            .flat_map(|details| details.metadata.targets.iter().map(String::as_str))
            .chain(presentation.map(ToolPresentation::path))
            .filter(|target| !target.trim().is_empty())
        {
            if !targets.iter().any(|seen| seen == target) {
                targets.push(target.to_owned());
            }
        }
        if let Some(remaining) = details.and_then(|details| {
            details.remaining_arguments(text, |field, value| {
                (field == "command" && command.is_some())
                    || (matches!(field, "path" | "file_path" | "filePath" | "target")
                        && value
                            .as_str()
                            .is_some_and(|path| targets.iter().any(|target| target == path)))
            })
        }) {
            *text = remaining;
        }
        Some(Self {
            status,
            command,
            targets,
            review_detail: review.and_then(|review| review.detail.clone()),
            additions: counts.map(|(add, _)| add as u64),
            deletions: counts.map(|(_, del)| del as u64),
        })
    }
}

impl Row {
    pub fn from_item(index: usize, item: &TranscriptItem) -> Self {
        let kind = RowKind::from(item.kind);
        let mut text = item.complete_text();
        let tool = ActivityTool::from_item(item, &mut text);
        let output = if item.tool_output == text {
            String::new()
        } else {
            item.tool_output.clone()
        };
        let html = match kind {
            RowKind::Assistant | RowKind::User => markdown_html(&text).filter(|html| {
                html.strip_prefix("<p>")
                    .and_then(|s| s.strip_suffix("</p>"))
                    != Some(&text)
            }),
            _ => None,
        };
        Self {
            index: index as u64,
            kind,
            label: item.label.clone(),
            text,
            attachments: item
                .files
                .iter()
                .map(|file| file.name.clone())
                .chain(
                    (kind == RowKind::User && !item.images.is_empty())
                        .then(|| ATTACHED_IMAGE_LABEL.to_owned()),
                )
                .collect(),
            output,
            streaming: item.streaming,
            html,
            activity: ActivityPart::from_item(item),
            tool,
            submission_id: item.submission_id.clone(),
        }
    }

    pub fn oversized(index: usize, item: &TranscriptItem) -> Self {
        Self {
            index: index as u64,
            kind: item.kind.into(),
            label: item.label.chars().take(240).collect(),
            text: "Full output is available on the paired device.".into(),
            attachments: Vec::new(),
            output: String::new(),
            streaming: false,
            html: None,
            activity: None,
            tool: None,
            submission_id: item
                .submission_id
                .as_ref()
                .filter(|id| id.len() <= 128)
                .cloned(),
        }
    }
}

// The GPUI mobile renderer consumes conversation items. Feed it the same
// display data as Compose, with no second transport or backend payload.
impl From<Row> for TranscriptItem {
    fn from(row: Row) -> Self {
        let kind = match row.kind {
            RowKind::User => TranscriptKind::User,
            RowKind::Assistant => TranscriptKind::Assistant,
            RowKind::Thinking => TranscriptKind::Thinking,
            RowKind::Tool => TranscriptKind::Tool,
            RowKind::Error => TranscriptKind::Error,
            RowKind::Notice => TranscriptKind::Notice,
        };
        let mut item = Self {
            kind,
            label: row.label,
            text: row.text,
            images: Arc::default(),
            files: Arc::new(
                row.attachments
                    .into_iter()
                    .map(|name| FileAttachment {
                        name,
                        path: Default::default(),
                        metadata: None,
                    })
                    .collect(),
            ),
            stream_chunks: Arc::default(),
            git: None,
            streaming: row.streaming,
            is_error: false,
            tool_call_id: None,
            tool_output: row.output,
            tool_presentation: None,
            tool_details: None,
            tool_review: None,
            invocation: None,
            submission_id: row.submission_id,
        };
        if let Some(tool) = row.tool {
            tool.apply_to(&mut item, row.activity);
        }
        item
    }
}

impl ActivityTool {
    fn apply_to(self, item: &mut TranscriptItem, activity: Option<ActivityPart>) {
        item.is_error = self.status == Some(ActivityToolStatus::Failed);
        item.tool_review = match self.status {
            Some(ActivityToolStatus::AwaitingApproval) => Some(ToolReviewState::Reviewing),
            Some(ActivityToolStatus::Rejected) => Some(ToolReviewState::Blocked),
            _ => None,
        }
        .map(|state| ToolReview {
            state,
            detail: self.review_detail,
        });
        if let (Some(add), Some(del), Some(path)) =
            (self.additions, self.deletions, self.targets.first())
        {
            item.tool_presentation = Some(ToolPresentation::edit(
                path.clone(),
                (add as usize, del as usize),
            ));
        }
        let mut details = ToolDetails::from_call(&item.label, None, None);
        if let Some(activity) = activity {
            details.metadata.category = activity.category;
            details.metadata.title = activity.custom_title;
        }
        details.metadata.targets = self.targets;
        if let Some(command) = self.command {
            details.arguments = serde_json::json!({"command": command});
        }
        details.state = match self.status {
            Some(ActivityToolStatus::Running) => ToolExecutionState::Running,
            Some(ActivityToolStatus::Succeeded) => ToolExecutionState::Succeeded,
            Some(ActivityToolStatus::Failed) => ToolExecutionState::Failed,
            _ => ToolExecutionState::Pending,
        };
        item.tool_details = Some(Arc::new(details));
    }
}

#[cfg(test)]
#[path = "display_tests.rs"]
mod tests;
