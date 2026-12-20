use std::collections::HashSet;

use super::{FarcasterApp, archive::RailSessionIdentity};
use crate::sessions::{AppSessionId, SessionOrder, session_path, sidebar::Placement};
use gpui::Context;

impl FarcasterApp {
    pub(in crate::app) fn apply_session_order(
        &mut self,
        order: SessionOrder,
        cx: &mut Context<Self>,
    ) -> bool {
        if order == self.sessions.order {
            self.notify_session_rail_shell(cx);
            return true;
        }
        let saved = match self.sessions.writer.save_session_order(order.clone()) {
            Ok(()) => {
                self.sessions.order = order;
                true
            }
            Err(error) => {
                self.sessions.error = Some(error);
                false
            }
        };
        self.invalidate_active_rail_rows(cx);
        saved
    }

    pub(in crate::app) fn set_session_pinned(
        &mut self,
        id: i64,
        pinned: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut order = self.sessions.order.clone();
        !order.set_pinned(id, pinned) || self.apply_session_order(order, cx)
    }

    pub(in crate::app) fn move_session_relative(
        &mut self,
        source: i64,
        target: i64,
        after: bool,
        grouped: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut order = self.sessions.order.clone();
        if !grouped
            && !order.is_pinned(target)
            && !self.assign_session_folder(source, self.sessions.folders.folder_for(target), cx)
        {
            return false;
        }
        order.move_relative(source, target, after, self.session_order_ids());
        self.apply_session_order(order, cx)
    }

    fn session_order_ids(&self) -> impl Iterator<Item = i64> + '_ {
        self.sessions
            .all
            .roots()
            .map(|row| row.app_session_id)
            .chain(
                self.sessions
                    .drafts
                    .iter()
                    .map(|draft| draft.app_session_id),
            )
    }

    pub(in crate::app) fn can_move_to_working(&self, key: &RailSessionIdentity) -> bool {
        let grouped = self.settings.group_sessions_by_project;
        match key {
            RailSessionIdentity::App(id) => self
                .sidebar_placement(id.get())
                .can_move_to_working(grouped),
            _ => !grouped,
        }
    }

    pub(in crate::app) fn sidebar_placement(&self, id: i64) -> Placement {
        Placement {
            pin: self.sessions.order.pin_position(id),
            filed: self.sessions.folders.folder_for(id).is_some(),
            working: AppSessionId::new(id).and_then(|id| {
                self.activity
                    .working_sessions
                    .iter()
                    .position(|key| *key == RailSessionIdentity::App(id))
            }),
            archived: false,
        }
    }

    // Use the full catalog. Changing the search, project or collapsed sections
    // must never count as a run finishing.
    fn working_sessions(&self) -> HashSet<RailSessionIdentity> {
        let catalog = &self.sessions.all;
        let waiting = self.waiting_roots();
        let mut current = HashSet::new();
        let mut check = |row: &crate::sessions::SessionSummary| {
            if !row.archived
                && catalog.is_root_row(row)
                && self
                    .rail_row_status(
                        row,
                        !waiting.is_empty() && waiting.contains(&row.catalog_key()),
                    )
                    .is_working()
            {
                current.insert(RailSessionIdentity::for_session(row));
            }
        };
        for row in catalog
            .running()
            .chain(waiting.iter().filter_map(|key| catalog.by_key(key)))
        {
            check(row);
        }
        if let Some(row) = self
            .snapshot
            .live_session
            .as_deref()
            .and_then(|path| self.snapshot.catalog_row_at(catalog, path))
        {
            check(row);
        }
        // App IDs and unique paths have direct lookups. A native status can
        // predate allocation of an app ID and has no reversible status key.
        for (target, status) in &self.activity.run_statuses {
            if !status.is_working() {
                continue;
            }
            if target.starts_with("session-native:") {
                catalog.roots().for_each(check);
                break;
            }
            if let Some(row) = AppSessionId::from_key(target)
                .and_then(|id| catalog.by_app_id(id.get()))
                .or_else(|| {
                    session_path(target)
                        .filter(|path| !catalog.has_shared_path(path))
                        .and_then(|path| catalog.by_path(path))
                })
            {
                check(row);
            }
        }
        for draft in &self.sessions.drafts {
            let key = RailSessionIdentity::for_draft(draft);
            // The draft takes precedence until its catalog row replaces it.
            if !draft.archived && self.draft_rail_status(draft).is_working() {
                current.insert(key);
            } else {
                current.remove(&key);
            }
        }
        current
    }

    // Rebuild only when a chat changes section or rank. Grouping by project is
    // local to each device. It must not suppress a completion on a flat client.
    pub(in crate::app) fn sync_working_sessions(&mut self) -> bool {
        let current = self.working_sessions();
        let previous = &self.activity.working_sessions;
        if previous.len() == current.len() && previous.iter().all(|id| current.contains(id)) {
            return false;
        }
        let mut next = current
            .iter()
            .filter(|id| !previous.contains(id))
            .cloned()
            .collect::<Vec<_>>();
        next.sort_by_key(|key| {
            std::cmp::Reverse(match key {
                RailSessionIdentity::App(id) => id.get(),
                _ => 0,
            })
        });
        let mut moved = next.iter().any(|key| self.can_move_to_working(key));
        let mut returning = Vec::new();
        for key in previous {
            if current.contains(key) {
                next.push(key.clone());
                continue;
            }
            let RailSessionIdentity::App(id) = key else {
                moved |= self.can_move_to_working(key);
                continue;
            };
            if self.sidebar_placement(id.get()).can_move_to_working(false) {
                moved = true;
                if self.active_chat(id.get()) {
                    returning.push(id.get());
                }
            }
        }
        self.activity.working_sessions = next;
        if !returning.is_empty() {
            let newest = self.session_order_ids().max().unwrap_or_default();
            for id in returning.into_iter().rev() {
                self.sessions.order.return_to_top(id, newest);
            }
            if let Err(error) = self
                .sessions
                .writer
                .save_session_order(self.sessions.order.clone())
            {
                self.sessions.error = Some(error);
            }
        }
        moved
    }

    fn active_chat(&self, id: i64) -> bool {
        self.sessions
            .all
            .by_app_id(id)
            .is_some_and(|row| !row.archived && self.sessions.all.is_root_row(row))
            || self
                .sessions
                .drafts
                .iter()
                .any(|draft| draft.app_session_id == id && draft.submitted && !draft.archived)
    }
}
