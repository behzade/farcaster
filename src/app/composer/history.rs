use super::{ComposerSessions, FarcasterApp};
use crate::app::infrastructure::performance::{OperationKind, OperationTiming};
use crate::conversation::{ConversationState, TranscriptCursor, TranscriptItem, TranscriptKind};

#[derive(Default)]
pub(in crate::app) struct PromptHistory {
    buffer: String,
    cursor: TranscriptCursor,
    // Exclusive end of the last successful user prompt, or zero for no prompts.
    prompt_end: usize,
}

impl PromptHistory {
    fn sync(&mut self, sessions: &mut ComposerSessions, conversation: &ConversationState) {
        if self.buffer != sessions.current_buffer() {
            *self = Self {
                buffer: sessions.current_buffer().to_owned(),
                ..Self::default()
            };
        }
        let items = &conversation.items;
        let Some(start) = items.read_changes(&mut self.cursor) else {
            return;
        };
        // An edit after the last prompt only matters if it adds a prompt.
        // Earlier edits can replace or remove one, even when the last text is unchanged.
        let mut timing = OperationTiming::new(OperationKind::ComposerHistory, 0);
        if start > 0
            && start >= self.prompt_end
            && !items
                .iter_from(start)
                .inspect(|_| timing.increment_work())
                .any(|item| is_prompt(item))
        {
            return;
        }
        let mut prompts = items
            .iter_rev()
            .enumerate()
            .inspect(|_| timing.increment_work())
            .filter(|(_, item)| is_prompt(item))
            .peekable();
        self.prompt_end = prompts.peek().map_or(0, |(offset, _)| items.len() - offset);
        sessions.sync_history(&self.buffer, prompts.map(|(_, item)| item.text.as_str()));
    }
}

fn is_prompt(item: &TranscriptItem) -> bool {
    item.kind == TranscriptKind::User && !item.is_error
}

impl FarcasterApp {
    pub(in crate::app) fn sync_composer_history(&mut self) {
        let target = self.composer.sessions.current_target();
        if self.lifecycle.pending_session_switch.is_some()
            || crate::sessions::composer_buffer_parts(self.composer.sessions.current_buffer())
                .is_some_and(|(harness, _)| self.snapshot.harness != Some(harness))
            || crate::sessions::session_path(target)
                .is_some_and(|path| self.snapshot.selected_session.as_deref() != Some(path))
            || (self.sessions.selected_draft.is_some()
                && self.snapshot.selected_session.as_deref() != self.sidebar_session_path())
        {
            return;
        }
        self.composer
            .history
            .sync(&mut self.composer.sessions, &self.snapshot.conversation);
    }
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
