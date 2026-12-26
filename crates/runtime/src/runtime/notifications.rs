use super::*;
use crate::conversation::TranscriptKind;

impl RuntimeOwner {
    pub(super) fn apply_interaction(&mut self, request: ExtensionUiRequest) -> SnapshotChange {
        let desktop_alert = request.gpui_system_notification().is_some();
        match request {
            ExtensionUiRequest::Notify {
                message,
                tone: crate::protocol::NotifyTone::Info,
                ..
            } if !desktop_alert => {
                let changed_from =
                    conversation_mut(self.active_snapshot_mut()).push_extension_notice(message);
                self.transcript_changed_from = Some(
                    self.transcript_changed_from
                        .map_or(changed_from, |previous| previous.min(changed_from)),
                );
                SnapshotChange::Immediate
            }
            request => {
                let _ = self.event_tx.send(RuntimeEvent::ExtensionUi {
                    generation: self.process_generation,
                    request,
                    system_notification_target: self.attention_target(),
                });
                SnapshotChange::None
            }
        }
    }

    pub(super) fn notify_turn_result(&self) {
        let snapshot = self.active_snapshot();
        if snapshot.last_outcome == Some(SessionOutcome::Stopped) {
            return;
        }
        let failed = snapshot.last_outcome == Some(SessionOutcome::Failed)
            || snapshot.conversation.ended_in_error();
        let (kind, title) = if failed {
            (NotificationKind::Failed, "Turn failed")
        } else {
            (NotificationKind::Completed, "Turn completed")
        };
        let body = completion_text(&snapshot.conversation)
            .or_else(|| snapshot.session.as_ref()?.session_name.clone())
            .unwrap_or_else(|| snapshot.project.display().to_string());
        self.notify_attention(kind, title, body);
    }

    pub(super) fn notify_attention(&self, kind: NotificationKind, title: &str, body: String) {
        let _ = self.event_tx.send(RuntimeEvent::SystemNotification {
            kind,
            title: format!("Farcaster: {title}"),
            body,
            target: self.attention_target(),
        });
    }

    pub(super) fn attention_target(&self) -> Option<(PathBuf, PathBuf)> {
        self.active_session
            .clone()
            .map(|path| (path, self.active_snapshot().project.clone()))
            .or_else(|| notification_target(self.active_snapshot()))
    }
}

fn completion_text(conversation: &ConversationState) -> Option<String> {
    conversation
        .items
        .iter_rev()
        .take_while(|item| item.kind != TranscriptKind::User)
        .filter(|item| matches!(item.kind, TranscriptKind::Assistant | TranscriptKind::Error))
        .find_map(|item| {
            let text = item.complete_text();
            (!text.trim().is_empty()).then(|| text.trim().to_owned())
        })
}

// A dialog can open before the first session snapshot, or outlive a change of
// path. Its owner and request id stay the same until the answer arrives.
pub(super) fn input_id(actor: &str, dialog: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    (actor, dialog).hash(&mut hasher);
    hasher.finish()
}

pub(super) fn interaction_notification(
    actor: &str,
    request: &ExtensionUiRequest,
    target: Option<(PathBuf, PathBuf)>,
) -> Option<RuntimeEvent> {
    let input = |kind, body| (kind, "Farcaster: Input needed", body);
    let desktop = |id: &str| NotificationKind::Input(input_id(actor, id));
    let question = |id: &str| NotificationKind::Question(input_id(actor, id));
    let (kind, title, body) = match request {
        ExtensionUiRequest::Questions(request) => (
            question(&request.id),
            if request.blocking {
                "Farcaster: Input needed"
            } else {
                "Farcaster: Question"
            },
            request
                .questions
                .first()
                .map(|question| {
                    if question.secret {
                        "Open the session to answer privately.".to_owned()
                    } else {
                        question.prompt.clone()
                    }
                })
                .unwrap_or_default(),
        ),
        ExtensionUiRequest::WorkerModel { id, profile, .. } => input(
            desktop(id),
            format!("{profile} needs a model to start a worker"),
        ),
        ExtensionUiRequest::Select {
            id, title, options, ..
        } => input(question(id), request_text(title, &options.join("\n"))),
        ExtensionUiRequest::Confirm {
            id, title, message, ..
        } => input(question(id), request_text(title, message)),
        ExtensionUiRequest::Input { id, title, .. }
        | ExtensionUiRequest::Editor { id, title, .. } => input(desktop(id), title.clone()),
        ExtensionUiRequest::Notify { .. } => {
            let (title, body) = request.gpui_system_notification()?;
            (NotificationKind::General, title, body.to_owned())
        }
        _ => return None,
    };
    Some(RuntimeEvent::SystemNotification {
        kind,
        title: title.into(),
        body,
        target,
    })
}

fn request_text(title: &str, detail: &str) -> String {
    if detail.trim().is_empty() || detail.trim() == title.trim() {
        title.to_owned()
    } else {
        format!("{title}\n{detail}")
    }
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
