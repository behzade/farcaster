use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use gpui::{Context, Window};

use super::FarcasterApp;
use crate::sessions::DraftSession;
#[cfg(test)]
pub(crate) use crate::sessions::SessionFolder;
pub(crate) use crate::sessions::{FolderDestination, SessionFolders};
use crate::sessions::{SessionSummary, session_family_for_path};

#[derive(Clone, Copy)]
pub(in crate::app) struct FolderEdit {
    pub(in crate::app) id: Option<u64>,
    pub(in crate::app) session: Option<i64>,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(in crate::app) struct FolderDeletion {
    pub(in crate::app) roots: Vec<PathBuf>,
    pub(in crate::app) family_paths: HashSet<PathBuf>,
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
    sessions: &[SessionSummary],
    drafts: &[DraftSession],
    folders: &SessionFolders,
    pending: &HashMap<String, u64>,
    order: &crate::sessions::SessionOrder,
    folder: u64,
) -> FolderDeletion {
    let mut deletion = FolderDeletion::default();
    for session in sessions.iter().filter(|session| !session.archived) {
        if folders.folder_for(session.app_session_id) != Some(folder) {
            continue;
        }
        let Some(family) = session_family_for_path(sessions, &session.path) else {
            continue;
        };
        let Some(root) = family.first() else {
            continue;
        };
        // A pin keeps its old folder for unpinning, but no longer appears in it.
        if order.is_pinned(root.app_session_id) {
            continue;
        }
        if !deletion.roots.contains(&root.path) {
            deletion.roots.push(root.path.clone());
        }
        deletion
            .family_paths
            .extend(family.into_iter().map(|session| session.path.clone()));
    }
    deletion.drafts = drafts
        .iter()
        .filter(|draft| {
            !order.is_pinned(draft.app_session_id)
                && draft_folder(draft, folders, pending) == Some(folder)
        })
        .map(|draft| draft.id.clone())
        .collect();
    deletion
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
        session: i64,
        path: std::path::PathBuf,
        destination: FolderDestination,
        archived: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if destination == FolderDestination::Archived {
            self.request_session_archive(path, true, window, cx);
            return;
        }
        let folder = match destination {
            FolderDestination::Folder(id) => Some(id),
            _ => None,
        };
        let previous = self.sessions.folders.folder_for(session);
        if !self.assign_session_folder(session, folder, cx) {
            return;
        }
        if archived {
            match futures::executor::block_on(self.sessions.writer.flush()) {
                Ok(()) => self.request_session_archive(path, false, window, cx),
                Err(error) => {
                    let mut next = self.sessions.folders.clone();
                    next.assign(session, previous);
                    self.save_session_folders(next, cx);
                    self.sessions.error = Some(error);
                    self.notify_session_rail(cx);
                    return;
                }
            }
        }
        self.set_session_pinned(session, false, cx);
    }

    pub(in crate::app) fn assign_session_folder(
        &mut self,
        session: i64,
        folder: Option<u64>,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.sessions.folders.folder_for(session) == folder {
            return true;
        }
        let mut session = session;
        if let Some(index) = self
            .sessions
            .drafts
            .iter()
            .position(|draft| draft.app_session_id <= 0 && draft.app_session_id == session)
        {
            let id = self.sessions.drafts[index].id.clone();
            if !self.save_draft_before_handoff(&id) {
                self.notify_session_rail(cx);
                return false;
            }
            session = self.sessions.drafts[index].app_session_id;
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

#[cfg(test)]
#[path = "session_folders_tests.rs"]
mod tests;
