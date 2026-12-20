use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use gpui::Context;

use super::{
    ActiveSessionItem, FarcasterApp, GroupTarget, RailSessionIdentity, rows::RowLayout,
    session_row_identity,
};
use crate::{
    app::session_folders::draft_folder,
    runtime::RunStatus,
    sessions::{DraftSession, SessionKey},
};

pub(in crate::app) struct SessionStatusFilter {
    status: RunStatus,
    selected: Option<RailSessionIdentity>,
    archived_expanded: bool,
    scroll: gpui::ListOffset,
}

#[derive(Default)]
pub(super) struct StatusCounts(Vec<(RunStatus, usize)>);

impl StatusCounts {
    fn add(&mut self, status: RunStatus) {
        if let Some((_, count)) = self.0.iter_mut().find(|(s, _)| *s == status) {
            *count += 1;
        } else {
            self.0.push((status, 1));
        }
    }

    pub(super) fn count(&self, status: RunStatus) -> usize {
        self.0
            .iter()
            .find(|(s, _)| *s == status)
            .map_or(0, |(_, count)| *count)
    }

    pub(super) fn priority(&self) -> Option<(RunStatus, usize)> {
        [RunStatus::NeedsInput, RunStatus::Failed]
            .into_iter()
            .find_map(|status| {
                let count = self.count(status);
                (count != 0).then_some((status, count))
            })
    }
}

#[derive(Default)]
pub(in crate::app::views) struct RailActivity {
    pub(super) waiting: HashSet<SessionKey>,
    pub(super) counts: StatusCounts,
    pub(super) groups: HashMap<GroupTarget, StatusCounts>,
}

impl FarcasterApp {
    pub(in crate::app::views) fn filtered_status(&self) -> Option<RunStatus> {
        self.sessions
            .status_filter
            .as_ref()
            .map(|filter| filter.status)
    }

    pub(super) fn item_status(
        &self,
        item: &ActiveSessionItem,
        waiting: &HashSet<SessionKey>,
    ) -> RunStatus {
        match item {
            ActiveSessionItem::Draft(draft) => self.draft_rail_status(draft),
            ActiveSessionItem::Session(item) => {
                self.rail_row_status(&item.session, waiting.contains(&item.session.catalog_key()))
            }
        }
    }

    pub(super) fn row_layout(&self, item: &ActiveSessionItem, status: RunStatus) -> RowLayout {
        let filtered = self.sessions.status_filter.is_some();
        let recent = !filtered
            && status == RunStatus::Done
            && self
                .row_info(item, &self.activity.recent_completions)
                .is_some();
        let detail = if filtered && matches!(status, RunStatus::NeedsInput | RunStatus::Failed) {
            self.row_info(item, &self.activity.status_details).cloned()
        } else {
            None
        };
        let placement = self.item_placement(item);
        let pinned = placement.pin.is_some();
        let grouped = self.settings.group_sessions_by_project;
        RowLayout {
            pinned,
            working: placement.working_position(grouped).is_some(),
            grouped: !filtered && grouped && !pinned,
            filtered,
            recent,
            detail,
        }
    }

    fn row_info<'a, T>(
        &self,
        item: &ActiveSessionItem,
        info: &'a HashMap<String, T>,
    ) -> Option<&'a T> {
        if info.is_empty() {
            return None;
        }
        let row = match item {
            ActiveSessionItem::Session(item) => &item.session,
            ActiveSessionItem::Draft(draft) => {
                if let Some(value) = info.get(&crate::sessions::draft_target(&draft.id)) {
                    return Some(value);
                }
                if let Some(row) = self.sessions.all.by_app_id(draft.app_session_id) {
                    row
                } else {
                    let path = self.sessions.submitted_drafts.get(&draft.id)?.as_ref()?;
                    return (!self.sessions.all.has_shared_path(path))
                        .then(|| info.get(&crate::sessions::session_target(path)))
                        .flatten();
                }
            }
        };
        crate::app::session::status::row_value(&self.sessions.all, info, row)
    }

    fn group_for(
        &self,
        project: &Path,
        id: i64,
        draft: Option<&DraftSession>,
    ) -> Option<GroupTarget> {
        if self.sessions.order.is_pinned(id) {
            return None;
        }
        if self.settings.group_sessions_by_project {
            return Some(GroupTarget::Project(
                self.project.default_for(project).to_owned(),
            ));
        }
        let folders = &self.sessions.folders;
        match draft {
            Some(draft) => draft_folder(draft, folders, &self.sessions.pending_folder_drafts),
            None => folders.folder_for(id),
        }
        .map(GroupTarget::Folder)
    }

    pub(in crate::app::views) fn rail_activity(&self) -> RailActivity {
        if self.sessions.status_filter.is_some() {
            return RailActivity::default();
        }
        let mut activity = RailActivity {
            waiting: self.waiting_roots(),
            ..Default::default()
        };
        // Count before collapse, with the same project scope and draft precedence as the list.
        let mut add = |status, project: &Path, id, draft| {
            activity.counts.add(status);
            if matches!(status, RunStatus::NeedsInput | RunStatus::Failed)
                && let Some(group) = self.group_for(project, id, draft)
            {
                activity.groups.entry(group).or_default().add(status);
            }
        };
        let mut seen = HashSet::new();
        let mut include =
            |project: &Path, id| self.rail_project_matches(project) && (id <= 0 || seen.insert(id));
        for draft in self.filtered_drafts().filter(|draft| !draft.archived) {
            if include(&draft.project, draft.app_session_id) {
                add(
                    self.draft_rail_status(draft),
                    &draft.project,
                    draft.app_session_id,
                    Some(draft),
                );
            }
        }
        for row in self.sessions.visible.roots() {
            if !row.archived && include(&row.project, row.app_session_id) {
                let waiting =
                    !activity.waiting.is_empty() && activity.waiting.contains(&row.catalog_key());
                add(
                    self.rail_row_status(row, waiting),
                    &row.project,
                    row.app_session_id,
                    None,
                );
            }
        }
        activity
    }

    pub(super) fn begin_status_filter(&mut self, status: RunStatus, cx: &mut Context<Self>) {
        let scroll = self.views.session_rail.update(cx, |rail, cx| {
            cx.notify();
            rail.begin_filter()
        });
        self.sessions.status_filter = Some(SessionStatusFilter {
            status,
            selected: self.selected_rail_identity(),
            archived_expanded: self.sessions.archived_expanded,
            scroll,
        });
    }

    pub(in crate::app) fn end_status_filter(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(filter) = self.sessions.status_filter.take() else {
            return false;
        };
        self.sessions.archived_expanded = filter.archived_expanded;
        let unchanged = filter.selected == self.selected_rail_identity();
        self.views.session_rail.update(cx, |rail, cx| {
            rail.end_filter(unchanged.then_some(filter.scroll));
            cx.notify();
        });
        if !unchanged {
            self.reveal_selected_rail_item(cx);
        }
        true
    }

    pub(in crate::app) fn reveal_selected_rail_item(&mut self, cx: &mut Context<Self>) {
        let (key, group) = if let Some(draft) =
            self.sessions.selected_draft.as_ref().and_then(|id| {
                self.sessions
                    .drafts
                    .iter()
                    .find(|d| d.id == *id && !d.archived)
            }) {
            (
                crate::sessions::draft_target(&draft.id),
                self.group_for(&draft.project, draft.app_session_id, Some(draft)),
            )
        } else if let Some(row) = self.selected_rail_root().filter(|row| !row.archived) {
            (
                session_row_identity(row),
                self.group_for(&row.project, row.app_session_id, None),
            )
        } else {
            return;
        };
        match group {
            Some(GroupTarget::Project(path)) => {
                if self.sessions.collapsed_projects.remove(&path) {
                    self.invalidate_active_rail_rows(cx);
                }
            }
            Some(GroupTarget::Folder(id)) => {
                let mut folders = self.sessions.folders.clone();
                if folders.set_collapsed(id, false) {
                    self.save_session_folders(folders, cx);
                }
            }
            None => {
                if !self.working_expanded()
                    && let Some(selected) = self.selected_rail_identity()
                    && self.activity.working_sessions.contains(&selected)
                    && self.can_move_to_working(&selected)
                {
                    let mut order = self.sessions.order.clone();
                    order.working_collapsed = false;
                    self.apply_session_order(order, cx);
                }
            }
        }
        self.reveal_active_session_row(key, cx);
    }
}
