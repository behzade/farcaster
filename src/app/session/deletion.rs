use gpui::{Context, FocusHandle, Window};

use super::FarcasterApp;
use crate::{
    app::session_folders::{DeleteSelection, folder_deletion},
    runtime::RuntimeCommand,
    sessions::{SessionKey, draft_target},
};

const SESSION_MESSAGE: &str =
    "This permanently deletes the session and all of its subagent sessions. This cannot be undone.";
const FOLDER_MESSAGE: &str = "This permanently deletes every chat in the folder and all of their subagent sessions. This cannot be undone.";

pub(in crate::app) struct PendingDelete {
    pub(in crate::app) focus: FocusHandle,
    selection: DeleteSelection,
    folder: Option<u64>,
    return_focus: Option<FocusHandle>,
}

impl PendingDelete {
    pub(in crate::app) fn is_draft(&self) -> bool {
        self.folder.is_none() && !self.selection.drafts.is_empty()
    }

    pub(in crate::app) fn title(&self) -> &'static str {
        if self.folder.is_some() {
            "Delete folder and its chats?"
        } else if self.is_draft() {
            "Discard draft?"
        } else {
            "Delete session permanently?"
        }
    }

    pub(in crate::app) fn message(&self) -> &'static str {
        if self.folder.is_some() {
            FOLDER_MESSAGE
        } else if self.is_draft() {
            "You’ll lose the unsent message and any attachments."
        } else {
            SESSION_MESSAGE
        }
    }
}

impl FarcasterApp {
    pub(in crate::app) fn discard_draft(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project.pending_trust_command.is_some() {
            return;
        }
        let target = draft_target(id);
        let composer = &self.composer;
        let has_text = if composer.sessions.current_buffer() == target {
            !composer.input.read(cx).value().is_empty()
        } else {
            !composer.sessions.text_for(&target).is_empty()
        };
        let has_attachments = !composer.sessions.attachments_for(&target).is_empty()
            || composer
                .files
                .get(&target)
                .is_some_and(|files| !files.is_empty());
        if has_text || has_attachments {
            self.open_delete_confirmation(
                DeleteSelection {
                    drafts: vec![id.to_owned()],
                    ..Default::default()
                },
                None,
                window,
                cx,
            );
        } else {
            self.discard_confirmed_draft(id, window, cx);
        }
    }

    pub(in crate::app) fn request_session_delete(
        &mut self,
        key: &SessionKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(family) = self
            .sessions
            .all
            .checked_family(key)
            .filter(|family| family[0].archived)
        else {
            self.sessions.error =
                Some("The archived session is no longer available to delete".to_owned());
            self.notify_session_rail(cx);
            return;
        };
        self.open_delete_confirmation(
            DeleteSelection {
                families: vec![family],
                ..Default::default()
            },
            None,
            window,
            cx,
        );
    }

    pub(in crate::app) fn request_folder_delete(
        &mut self,
        folder: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.sessions.deleting_folders.contains_key(&folder) {
            return;
        }
        match self.folder_delete_selection(folder) {
            Ok(selection) => self.open_delete_confirmation(selection, Some(folder), window, cx),
            Err(error) => {
                self.sessions.error = Some(error.into());
                self.notify_session_rail(cx);
            }
        }
    }

    fn folder_delete_selection(&self, folder: u64) -> Result<DeleteSelection, &'static str> {
        let selection = folder_deletion(
            &self.sessions.all,
            &self.sessions.drafts,
            &self.sessions.folders,
            &self.sessions.pending_folder_drafts,
            &self.sessions.order,
            folder,
        )
        .ok_or("The folder contains an ambiguous session family")?;
        if selection.drafts.iter().any(|id| {
            self.sessions
                .drafts
                .iter()
                .any(|draft| draft.id == *id && draft.submitted)
                || crate::app::composer::submissions::has_pending_submission(
                    &self.composer.pending_submissions,
                    &draft_target(id),
                )
        }) {
            return Err("Wait for pending chat submissions before deleting this folder");
        }
        Ok(selection)
    }

    fn open_delete_confirmation(
        &mut self,
        selection: DeleteSelection,
        folder: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cover_native_workspace_surface(cx);
        let pending = PendingDelete {
            focus: cx.focus_handle(),
            selection,
            folder,
            return_focus: window.focused(cx),
        };
        self.focus_overlay(&pending.focus, window, cx);
        self.sessions.pending_delete = Some(pending);
        cx.notify();
    }

    pub(in crate::app) fn stop_and_delete_pending_session(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project.pending_trust_command.is_some()
            && self
                .sessions
                .pending_delete
                .as_ref()
                .is_some_and(|pending| !pending.selection.drafts.is_empty())
        {
            return;
        }
        let Some(pending) = self.close_delete_confirmation(window, cx) else {
            return;
        };
        let selection = pending.selection;
        let folder_changed = pending.folder.is_some_and(|folder| {
            !self.folder_delete_selection(folder).is_ok_and(|current| {
                current.family_keys == selection.family_keys && current.drafts == selection.drafts
            })
        });
        if folder_changed
            || selection
                .families
                .iter()
                .any(|family| self.sessions.all.recheck_family(family).is_none())
        {
            self.sessions.error = Some("The sessions changed. Review them before deleting.".into());
            self.notify_session_rail(cx);
            return;
        }
        if let Some(row) = selection
            .families
            .iter()
            .flat_map(|family| family.iter())
            .find(|row| !crate::agents::supports_session_delete(row.harness))
        {
            self.sessions.error = Some(format!(
                "Session deletion is not supported for {}",
                row.harness
            ));
            self.notify_session_rail(cx);
            return;
        }
        for draft in &selection.drafts {
            self.discard_confirmed_draft(draft, window, cx);
        }
        if let Some(folder) = pending.folder {
            if selection.families.is_empty() {
                let mut next = self.sessions.folders.clone();
                next.remove(folder);
                self.save_session_folders(next, cx);
            } else {
                self.sessions
                    .deleting_folders
                    .insert(folder, selection.family_keys);
            }
        }
        self.notify_session_rail(cx);
        for family in selection.families {
            let command = if pending.folder.is_some() {
                RuntimeCommand::DeleteSessionFamily { family }
            } else {
                RuntimeCommand::StopAndDeleteSessionFamily { family }
            };
            self.send(command, cx);
        }
    }

    pub(in crate::app) fn close_delete_confirmation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PendingDelete> {
        let pending = self.sessions.pending_delete.take()?;
        self.restore_overlay_focus(pending.return_focus.clone(), &pending.focus, window, cx);
        self.restore_active_native_workspace_surface(window, cx);
        cx.notify();
        Some(pending)
    }
}
