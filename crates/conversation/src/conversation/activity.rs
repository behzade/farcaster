pub use farcaster_agent_protocol::ToolCategory;

use crate::{ToolExecutionState, TranscriptItem, TranscriptKind};

/// The fields needed to summarize a tool or thinking row, independent of its payload.
#[derive(Clone, Debug, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub struct ActivityPart {
    /// Thinking has no category. Uncategorized tools use `Other`.
    #[n(0)]
    pub category: Option<ToolCategory>,
    #[n(1)]
    pub custom_title: Option<String>,
    #[n(2)]
    pub live: bool,
}

impl ActivityPart {
    pub fn from_item(item: &TranscriptItem) -> Option<Self> {
        let category = match item.kind {
            TranscriptKind::Thinking => None,
            TranscriptKind::Tool => Some(
                item.tool_details
                    .as_ref()
                    .and_then(|details| details.metadata.category)
                    .unwrap_or(ToolCategory::Other),
            ),
            _ => return None,
        };
        let custom_title = (category == Some(ToolCategory::Other)).then(|| {
            item.tool_details
                .as_ref()
                .map_or_else(|| item.label.clone(), |details| details.summary())
        });
        Some(Self {
            category,
            custom_title,
            live: matches!(
                item.tool_execution_state(),
                Some(ToolExecutionState::Pending | ToolExecutionState::Running)
            ),
        })
    }
}

pub fn activity_header<'a>(items: impl Iterator<Item = &'a TranscriptItem>) -> String {
    activity_header_for_parts(items.filter_map(ActivityPart::from_item))
}

pub fn activity_header_for_parts(parts: impl Iterator<Item = ActivityPart>) -> String {
    let mut live = None;
    let summary = summarize(parts.inspect(|part| {
        if part.live {
            live = Some(part.category);
        }
    }));
    let status = live.map(|category| match category {
        None => "Thinking…",
        Some(ToolCategory::Read) => "Reading…",
        Some(ToolCategory::Search) => "Searching…",
        Some(ToolCategory::List) => "Listing…",
        Some(ToolCategory::Change) => "Editing…",
        Some(ToolCategory::Execute) => "Running…",
        Some(ToolCategory::Fetch) => "Fetching…",
        _ => "Working…",
    });
    match (summary.is_empty(), status) {
        (true, Some(status)) => status.to_owned(),
        (true, None) => "Thinking".to_owned(),
        (false, Some(status)) => format!("{summary} · {status}"),
        (false, None) => summary,
    }
}

pub fn activity_summary<'a>(items: impl Iterator<Item = &'a TranscriptItem>) -> String {
    summarize(items.filter_map(ActivityPart::from_item))
}

fn summarize(parts: impl Iterator<Item = ActivityPart>) -> String {
    let mut counts = [0usize; 8];
    let mut calls = 0;
    let mut custom_title = None;
    for (category, title) in
        parts.filter_map(|part| part.category.map(|category| (category, part.custom_title)))
    {
        calls += 1;
        let slot = match category {
            ToolCategory::Read => 0,
            ToolCategory::Search => 1,
            ToolCategory::List => 2,
            ToolCategory::Change => 3,
            ToolCategory::Execute => 4,
            ToolCategory::Fetch => 5,
            ToolCategory::Delegate => 6,
            ToolCategory::Other => {
                custom_title = title;
                7
            }
        };
        counts[slot] += 1;
    }
    if calls == 1
        && let Some(title) = custom_title
    {
        return title;
    }
    let mut categories = counts
        .into_iter()
        .zip([
            ("read", "reads"),
            ("search", "searches"),
            ("listing", "listings"),
            ("edit", "edits"),
            ("command", "commands"),
            ("fetch", "fetches"),
            ("agent task", "agent tasks"),
            ("other action", "other actions"),
        ])
        .filter(|(count, _)| *count > 0)
        .collect::<Vec<_>>();
    if categories.len() > 3 {
        let remaining = categories.drain(2..).map(|(count, _)| count).sum();
        categories.push((remaining, ("other action", "other actions")));
    }
    categories
        .into_iter()
        .map(|(count, (singular, plural))| {
            format!("{count} {}", if count == 1 { singular } else { plural })
        })
        .collect::<Vec<_>>()
        .join(" · ")
}
