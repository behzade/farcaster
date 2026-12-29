use gpui::{Context, Window};

use super::{FarcasterApp, SessionTitleEdit};
use crate::{
    runtime::{RenameRequest, RuntimeCommand},
    sessions::{SessionKey, SessionSummary},
};

#[derive(Default)]
pub(in crate::app) struct PendingTitles {
    sequence: u64,
    edits: std::collections::HashMap<SessionKey, Vec<(u64, String)>>,
}

impl PendingTitles {
    pub(in crate::app) fn finish(
        &mut self,
        key: &SessionKey,
        sequence: u64,
        success: bool,
    ) -> bool {
        let Some(edits) = self.edits.get_mut(key) else {
            return false;
        };
        let Some(index) = edits.iter().position(|(id, _)| *id == sequence) else {
            return false;
        };
        let latest = index + 1 == edits.len();
        if success {
            edits.drain(..=index);
        } else {
            edits.remove(index);
        }
        if edits.is_empty() {
            self.edits.remove(key);
        }
        latest || success
    }
}

impl super::SessionState {
    // Keep optimistic text out of both catalogs. A refresh can then replace the
    // underlying title without acknowledging an edit or losing the rollback.
    pub(in crate::app) fn rail_session(&self, session: &SessionSummary) -> SessionSummary {
        let mut row = session.clone();
        if let Some((_, title)) = self
            .pending_titles
            .edits
            .get(&session.catalog_key())
            .and_then(|edits| edits.last())
        {
            row.title.clone_from(title);
        }
        row
    }
}

impl FarcasterApp {
    pub(in crate::app) fn begin_session_title_edit(
        &mut self,
        key: SessionKey,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sessions.editing_folder = None;
        self.sessions.editing_title = Some(SessionTitleEdit {
            key,
            original: title.clone(),
        });
        self.sessions.title_input.update(cx, |input, cx| {
            input.set_placeholder("Session name", window, cx);
            input.set_value(title.clone(), window, cx);
            input.set_selected_range(0..title.len(), cx);
        });
        self.sessions.pending_title_focus = true;
        self.notify_session_rail(cx);
        cx.notify();
    }

    pub(in crate::app) fn commit_session_title_edit(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sessions.editing_folder.is_some() {
            self.commit_folder_edit(cx);
            return;
        }
        let Some(edit) = self.sessions.editing_title.take() else {
            return;
        };
        let title = self.sessions.title_input.read(cx).value().trim().to_owned();
        if title.is_empty() || title == edit.original {
            self.notify_session_rail(cx);
            cx.notify();
            return;
        }
        let Some(session) = self
            .sessions
            .all
            .by_key(&edit.key)
            .filter(|row| row.catalog_key() == edit.key)
        else {
            self.sessions.error = Some("The session is no longer available".into());
            self.notify_session_rail(cx);
            cx.notify();
            return;
        };
        self.sessions.pending_titles.sequence += 1;
        let sequence = self.sessions.pending_titles.sequence;
        let request = RenameRequest {
            session: Box::new(session.clone()),
            sequence,
            name: title.clone(),
        };
        match self.runtime.send(RuntimeCommand::RenameSession(request)) {
            Ok(()) => {
                self.sessions
                    .pending_titles
                    .edits
                    .entry(edit.key)
                    .or_default()
                    .push((sequence, title));
            }
            Err(error) => self.sessions.error = Some(error),
        }
        self.notify_session_rail(cx);
        cx.notify();
    }

    pub(in crate::app) fn cancel_session_title_edit(&mut self, cx: &mut Context<Self>) {
        if self.sessions.editing_folder.take().is_some()
            || self.sessions.editing_title.take().is_some()
        {
            self.notify_session_rail(cx);
            cx.notify();
        }
    }
}

#[cfg(test)]
#[path = "titles_tests.rs"]
mod tests;
