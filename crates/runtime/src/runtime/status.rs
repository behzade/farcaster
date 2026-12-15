use super::*;

pub(super) fn semantic_status(snapshot: &RuntimeSnapshot) -> RunStatus {
    if snapshot.history_preview && snapshot.selected_session.is_none() {
        return RunStatus::Draft;
    }
    let status = session_badge_status(&snapshot.conversation);
    if matches!(
        status,
        RunStatus::Working | RunStatus::Compacting | RunStatus::Retrying | RunStatus::Waiting
    ) {
        return status;
    }
    match snapshot.last_outcome {
        Some(SessionOutcome::Done) => RunStatus::Done,
        Some(SessionOutcome::Failed) => RunStatus::Failed,
        Some(SessionOutcome::Stopped) => RunStatus::Stopped,
        None if snapshot.history_preview => RunStatus::Done,
        None => status,
    }
}

// Only send the question or error summary to background rows. Dialog options,
// editor contents and tool output stay in the session.
pub(super) fn status_detail(
    status: RunStatus,
    dialogs: &[ExtensionUiRequest],
    snapshot: Option<&RuntimeSnapshot>,
) -> Option<Arc<str>> {
    use crate::conversation::TranscriptKind;
    let text = match status {
        RunStatus::NeedsInput => {
            let dialog = dialogs
                .iter()
                .find(|dialog| dialog.is_blocking())
                .or_else(|| {
                    snapshot?
                        .pending_question
                        .as_ref()
                        .filter(|q| q.is_blocking())
                })?;
            match dialog {
                ExtensionUiRequest::Questions(request) => &request.questions.first()?.prompt,
                ExtensionUiRequest::WorkerModel { profile, .. } => {
                    return Some(format!("Choose a model for {profile}").into());
                }
                ExtensionUiRequest::Confirm { title, message, .. } if title.trim().is_empty() => {
                    message
                }
                ExtensionUiRequest::Confirm { title, .. }
                | ExtensionUiRequest::Select { title, .. }
                | ExtensionUiRequest::Input { title, .. }
                | ExtensionUiRequest::Editor { title, .. } => title,
                _ => return None,
            }
        }
        RunStatus::Failed => {
            let item = snapshot?.conversation.items.iter_rev().find(|item| {
                !matches!(
                    item.kind,
                    TranscriptKind::Notice | TranscriptKind::Compaction(_)
                )
            })?;
            if item.kind != TranscriptKind::Error {
                return None;
            }
            return Some(failure_summary(&item.text).into());
        }
        _ => return None,
    };
    let text = text.trim();
    (!text.is_empty()).then(|| truncate_chars(text, 240).into())
}

pub(super) fn failure_details(error: &str) -> String {
    let cleaned = error
        .chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\r' | '\t'))
        .collect::<String>();
    truncate_chars(cleaned.trim(), MAX_FAILURE_DETAILS_CHARS)
}

pub(super) fn failure_summary(details: &str) -> String {
    let preferred = details.lines().rev().find_map(|line| {
        line.trim()
            .strip_prefix("Error:")
            .map(str::trim)
            .filter(|line| !line.is_empty())
    });
    let fallback = details.lines().rev().find_map(|line| {
        let line = line.trim();
        (!line.is_empty() && !line.starts_with("Warning:") && !line.starts_with("Hint:"))
            .then_some(line)
    });
    truncate_chars(
        preferred
            .or(fallback)
            .unwrap_or("The agent exited without an error message."),
        MAX_FAILURE_SUMMARY_CHARS,
    )
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    let mut characters = value.chars();
    let mut truncated = characters.by_ref().take(max_chars).collect::<String>();
    if characters.next().is_some() {
        truncated.push('…');
    }
    truncated
}

pub(super) fn run_status(conversation: &ConversationState) -> &'static str {
    if conversation.compacting {
        "Compacting"
    } else if conversation.retrying {
        "Retrying"
    } else if conversation.running {
        "Working"
    } else if conversation.waiting {
        "Waiting"
    } else if conversation.settled {
        "Ready"
    } else {
        "Idle"
    }
}

pub(super) fn notification_target(snapshot: &RuntimeSnapshot) -> Option<(PathBuf, PathBuf)> {
    snapshot
        .live_session
        .clone()
        .or_else(|| snapshot.selected_session.clone())
        .map(|path| (path, snapshot.project.clone()))
}

pub(super) fn session_badge_status(conversation: &ConversationState) -> RunStatus {
    if conversation.compacting {
        RunStatus::Compacting
    } else if conversation.retrying {
        RunStatus::Retrying
    } else if conversation.running {
        RunStatus::Working
    } else if conversation.waiting {
        RunStatus::Waiting
    } else if conversation.ended_in_error() {
        RunStatus::Failed
    } else {
        RunStatus::Done
    }
}
