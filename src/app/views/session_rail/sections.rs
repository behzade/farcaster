use crate::sessions::sidebar::{Placement, Sections};

use super::{ActiveSessionItem, FarcasterApp, folders::FolderRow};

pub(super) struct SessionSections {
    pub(super) rows: Vec<FolderRow>,
    pub(super) active_start: usize,
    pub(super) working: Vec<ActiveSessionItem>,
}

impl FarcasterApp {
    pub(super) fn working_expanded(&self) -> bool {
        !self.sessions.order.working_collapsed
    }

    pub(super) fn item_placement(&self, item: &ActiveSessionItem) -> Placement {
        let id = item.app_session_id();
        let mut place = self.sidebar_placement(id);
        if id <= 0 {
            place.working = self
                .activity
                .working_sessions
                .iter()
                .position(|key| key.matches(item));
        }
        if matches!(item, ActiveSessionItem::Draft(draft) if self.sessions.pending_folder_drafts.contains_key(&draft.id))
        {
            place.filed = true;
        }
        if self.sessions.status_filter.is_some() {
            place.working = None;
        }
        place
    }

    pub(super) fn session_sections(&self, items: Vec<ActiveSessionItem>) -> SessionSections {
        let filter = self
            .filtered_status()
            .map(|status| (status, self.waiting_roots()));
        let visible = items.into_iter().filter(|item| {
            filter
                .as_ref()
                .is_none_or(|(status, waiting)| self.item_status(item, waiting) == *status)
        });
        let sections = Sections::split(visible, self.settings.group_sessions_by_project, |item| {
            self.item_placement(item)
        });
        let mut rows = Vec::new();
        if filter.is_none() && !sections.pinned.is_empty() {
            rows.push(FolderRow::Pinned(sections.pinned.len()));
        }
        rows.extend(sections.pinned.into_iter().map(FolderRow::session));
        let active_start = rows.len();
        rows.extend(self.session_folder_rows(sections.active));
        SessionSections {
            rows,
            working: sections.working,
            active_start,
        }
    }
}

#[cfg(test)]
#[path = "sections_tests.rs"]
mod tests;
