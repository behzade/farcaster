use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use gpui::{Context, Window};

use super::FarcasterApp;
use crate::sessions::DraftSession;
#[cfg(test)]
pub(crate) use crate::sessions::SessionFolder;
pub(crate) use crate::sessions::{FolderDestination, SessionFolders};
use crate::sessions::{SessionCatalog, SessionKey, SessionSummary};

#[derive(Clone, Copy)]
pub(in crate::app) struct FolderEdit {
    pub(in crate::app) id: Option<u64>,
    pub(in crate::app) session: Option<i64>,
}

#[derive(Default)]
pub(in crate::app) struct DeleteSelection {
    pub(in crate::app) families: Vec<Arc<[SessionSummary]>>,
    pub(in crate::app) family_keys: HashSet<SessionKey>,
    pub(in crate::app) drafts: Vec<String>,
}

pub(in crate::app) fn draft_folder(
    draft: &DraftSession,
    folders: &SessionFolders,
    pending: &HashMap<String, u64>,
) -> Option<u64> {
    match pending.get(&draft.id) {
        Some(id) => folders
            .folders
            .iter()
            .any(|folder| folder.id == *id)
            .then_some(*id),
        None => folders.folder_for(draft.app_session_id),
    }
}

pub(in crate::app) fn folder_deletion(
    sessions: &SessionCatalog,
    drafts: &[DraftSession],
    folders: &SessionFolders,
    pending: &HashMap<String, u64>,
    order: &crate::sessions::SessionOrder,
    folder: u64,
) -> Option<DeleteSelection> {
    let mut deletion = DeleteSelection::default();
    for session in sessions.iter().filter(|session| !session.archived) {
        if folders.folder_for(session.app_session_id) != Some(folder) {
            continue;
        }
        let root = sessions.root_for_row(session)?;
        // A pin keeps its old folder for unpinning, but no longer appears in it.
        if order.is_pinned(root.app_session_id)
            || deletion.family_keys.contains(&root.catalog_key())
        {
            continue;
        }
        let family = sessions.checked_family(&root.catalog_key())?;
        deletion
            .family_keys
            .extend(family.iter().map(SessionSummary::catalog_key));
        deletion.families.push(family);
    }
    deletion.drafts = drafts
        .iter()
        .filter(|draft| {
            !order.is_pinned(draft.app_session_id)
                && draft_folder(draft, folders, pending) == Some(folder)
        })
        .map(|draft| draft.id.clone())
        .collect();
    Some(deletion)
}

impl FarcasterApp {
    pub(in crate::app) fn remember_rail_projects(
        &mut self,
        projects: impl IntoIterator<Item = PathBuf>,
    ) {
        let known = &self.sessions.folders.project_order;
        let new = projects
            .into_iter()
            .filter(|project| !known.contains(project))
            .collect::<Vec<_>>();
        if new.is_empty() {
            return;
        }
        let mut next = self.sessions.folders.clone();
        next.remember_projects(new);
        match self.sessions.writer.save_folders(next.clone()) {
            Ok(()) => self.sessions.folders = next,
            Err(error) => self.sessions.error = Some(error),
        }
    }

    pub(in crate::app) fn move_session_to_folder(
        &mut self,
        key: SessionKey,
        destination: FolderDestination,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let SessionKey::App(id) = key else {
            // Unbound rows can only move between Active and Archived.
            if !matches!(destination, FolderDestination::Folder(_)) {
                self.request_rail_archive(
                    key,
                    destination == FolderDestination::Archived,
                    window,
                    cx,
                );
            }
            return;
        };
        let Some(row) = self.sessions.row_for_key(&key) else {
            return;
        };
        let archived_path = row.archived.then(|| row.path.clone());
        let session = id.get();
        if destination == FolderDestination::Archived {
            self.request_rail_archive(key, true, window, cx);
            return;
        }
        let folder = match destination {
            FolderDestination::Folder(id) => Some(id),
            _ => None,
        };
        let prior = self.sessions.folder_moves.remove(&session);
        let previous =
            prior.map_or_else(|| self.sessions.folders.folder_for(session), |m| m.previous);
        if !self.assign_session_folder(session, folder, cx) {
            return;
        }
        let Some(path) = archived_path else {
            self.set_session_pinned(session, false, cx);
            return;
        };
        let pinned = self.sessions.order.is_pinned(session);
        let flush = self.sessions.writer.flush();
        let task = cx.spawn_in(window, async move |weak, cx| {
            let result = flush.await;
            let _ = weak.update_in(cx, |app, window, cx| {
                let Some(pending) = app.sessions.folder_moves.remove(&session) else {
                    return;
                };
                if app.sessions.folders.folder_for(session) != folder {
                    return;
                }
                if let Err(error) = result {
                    let mut next = app.sessions.folders.clone();
                    next.assign(session, pending.previous);
                    app.save_session_folders(next, cx);
                    app.sessions.error = Some(error);
                    app.notify_session_rail(cx);
                    return;
                }
                if let Some(path) = pending.restore_path
                    && app
                        .sessions
                        .row_for_key(&key)
                        .is_some_and(|row| row.archived && row.path == path)
                    && app.sessions.order.is_pinned(session) == pinned
                {
                    app.request_rail_archive(key, false, window, cx);
                    app.set_session_pinned(session, false, cx);
                }
            });
        });
        self.sessions.folder_moves.insert(
            session,
            FolderMove {
                previous,
                restore_path: Some(path),
                _task: task,
            },
        );
    }

    pub(in crate::app) fn assign_session_folder(
        &mut self,
        session: i64,
        folder: Option<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        self.sessions.folder_moves.remove(&session);
        if session <= 0 {
            let Some(draft) = self
                .sessions
                .drafts
                .iter()
                .find(|row| row.app_session_id == session)
            else {
                return folder.is_none();
            };
            let id = draft.id.clone();
            let Some(folder) = folder else {
                self.sessions.draft_folders.remove(&id);
                return true;
            };
            if !self.save_session_draft(&id) {
                self.notify_session_rail(cx);
                return false;
            }
            self.sessions.draft_folders.insert(id, folder);
            return true;
        }
        if self.sessions.folders.folder_for(session) == folder {
            return true;
        }
        let mut next = self.sessions.folders.clone();
        next.assign(session, folder);
        self.save_session_folders(next, cx)
    }

    pub(in crate::app) fn save_session_folders(
        &mut self,
        next: SessionFolders,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.sessions.writer.save_folders(next.clone()) {
            Ok(()) => {
                // A new folder can reuse a deleted id before a pending save finishes.
                for pending in self.sessions.folder_moves.values_mut() {
                    pending.previous = pending.previous.filter(|id| next.contains_folder(*id));
                }
                self.sessions
                    .draft_folders
                    .retain(|_, id| next.contains_folder(*id));
                self.sessions.folders = next;
                self.notify_session_rail(cx);
                true
            }
            Err(error) => {
                self.sessions.error = Some(error);
                self.notify_session_rail(cx);
                false
            }
        }
    }

    pub(in crate::app) fn begin_folder_edit(
        &mut self,
        id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = id
            .and_then(|id| self.sessions.folders.folders.iter().find(|f| f.id == id))
            .map(|f| f.name.clone())
            .unwrap_or_default();
        self.sessions.editing_title = None;
        self.sessions.editing_folder = Some(FolderEdit { id, session: None });
        self.sessions.title_input.update(cx, |input, cx| {
            input.set_placeholder("Folder name", window, cx);
            input.set_value(name.clone(), window, cx);
            input.set_selected_range(0..name.len(), cx);
        });
        self.sessions.pending_title_focus = true;
        self.notify_session_rail(cx);
        cx.notify();
    }

    pub(in crate::app) fn commit_folder_edit(&mut self, cx: &mut Context<Self>) {
        let Some(FolderEdit { id, session }) = self.sessions.editing_folder.take() else {
            return;
        };
        let name = self.sessions.title_input.read(cx).value().trim().to_owned();
        if !name.is_empty() {
            let mut next = self.sessions.folders.clone();
            if let Some(id) = id {
                if let Some(folder) = next.folders.iter_mut().find(|f| f.id == id) {
                    folder.name = name;
                }
            } else {
                next.create(name, session);
            }
            if self.save_session_folders(next, cx)
                && let Some(session) = session
            {
                self.set_session_pinned(session, false, cx);
            }
        }
        self.notify_session_rail(cx);
        cx.notify();
    }
}

pub(in crate::app) struct FolderMove {
    previous: Option<u64>,
    pub(in crate::app) restore_path: Option<PathBuf>,
    _task: gpui::Task<()>,
}

#[cfg(test)]
#[path = "session_folders_tests.rs"]
mod tests;
