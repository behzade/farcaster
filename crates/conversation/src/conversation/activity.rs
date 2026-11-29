use farcaster_agent_protocol::ToolCategory;

use crate::{ToolExecutionState, TranscriptItem, TranscriptKind};

pub fn activity_header<'a>(items: impl Iterator<Item = &'a TranscriptItem>) -> String {
    let mut live = None;
    let summary = activity_summary(items.inspect(|item| {
        if matches!(
            item.tool_execution_state(),
            Some(ToolExecutionState::Pending | ToolExecutionState::Running)
        ) {
            live = Some(*item);
        }
    }));
    let status = live.map(|item| {
        if item.kind == TranscriptKind::Thinking {
            return "Thinking…";
        }
        match item
            .tool_details
            .as_ref()
            .and_then(|details| details.metadata.category)
        {
            Some(ToolCategory::Read) => "Reading…",
            Some(ToolCategory::Search) => "Searching…",
            Some(ToolCategory::List) => "Listing…",
            Some(ToolCategory::Change) => "Editing…",
            Some(ToolCategory::Execute) => "Running…",
            Some(ToolCategory::Fetch) => "Fetching…",
            _ => "Working…",
        }
    });
    match (summary.is_empty(), status) {
        (true, Some(status)) => status.to_owned(),
        (true, None) => "Thinking".to_owned(),
        (false, Some(status)) => format!("{summary} · {status}"),
        (false, None) => summary,
    }
}

pub fn activity_summary<'a>(items: impl Iterator<Item = &'a TranscriptItem>) -> String {
    let mut counts = [0usize; 8];
    let mut calls = 0;
    let mut custom_title = None;
    for item in items.filter(|item| item.kind == TranscriptKind::Tool) {
        calls += 1;
        let category = item
            .tool_details
            .as_ref()
            .and_then(|details| details.metadata.category);
        let slot = match category {
            Some(ToolCategory::Read) => 0,
            Some(ToolCategory::Search) => 1,
            Some(ToolCategory::List) => 2,
            Some(ToolCategory::Change) => 3,
            Some(ToolCategory::Execute) => 4,
            Some(ToolCategory::Fetch) => 5,
            Some(ToolCategory::Delegate) => 6,
            Some(ToolCategory::Other) | None => {
                custom_title = Some(
                    item.tool_details
                        .as_ref()
                        .map_or_else(|| item.label.clone(), |details| details.summary()),
                );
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
