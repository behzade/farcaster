use std::collections::HashMap;
#[cfg(test)]
use std::path::Path;

#[cfg(test)]
use crate::sessions::SessionCatalog;
use gpui::{Context, Window};

use super::{FarcasterApp, RailSessionIdentity};
use crate::{
    app::views::run_panel::{RECENT_WORKERS, worker_navigation_rows},
    sessions::SessionSummary,
};

#[cfg(test)]
fn selected_root<'a>(
    sessions: &'a SessionCatalog,
    confirmed: Option<&Path>,
    requested: Option<&Path>,
) -> Option<&'a SessionSummary> {
    sessions.root_for_path(requested.or(confirmed))
}

#[derive(Debug, PartialEq, Eq)]
enum SessionStep {
    Active(usize),
    Archived(usize),
}

fn session_step(
    active_count: usize,
    archived_count: usize,
    current: Option<usize>,
    direction: isize,
) -> Option<SessionStep> {
    let total = active_count + archived_count;
    let current = current?;
    let next = current.checked_add_signed(direction)?;
    if next < active_count {
        Some(SessionStep::Active(next))
    } else if next < total {
        Some(SessionStep::Archived(next - active_count))
    } else {
        None
    }
}

fn worker_step(count: usize, selected: Option<usize>, direction: isize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let current = selected.unwrap_or(if direction > 0 { count - 1 } else { 0 });
    Some((current as isize + direction).rem_euclid(count as isize) as usize)
}

fn visible_worker_indices(total: usize, selected: Option<usize>, expanded: bool) -> Vec<usize> {
    let recent_end = (RECENT_WORKERS + 1).min(total);
    if expanded {
        (0..total).collect()
    } else {
        (0..recent_end)
            .chain(selected.filter(|index| *index >= recent_end))
            .collect()
    }
}

pub(in crate::app) struct SendAdvance {
    navigation_intent: u64,
    order: HashMap<RailSessionIdentity, usize>,
}

impl FarcasterApp {
    // Capture the order before the send moves the selected chat into Working.
    pub(in crate::app) fn prepare_send_advance(&self, cx: &mut Context<Self>) -> SendAdvance {
        let mut order = HashMap::new();
        if let Some(selected) = self.selected_rail_identity() {
            order.extend(
                self.prepared_active_rows(cx)
                    .visible_items()
                    .skip_while(|item| !selected.matches(item))
                    .skip(1)
                    .enumerate()
                    .map(|(index, item)| (RailSessionIdentity::for_item(item), index)),
            );
            self.exclude_working_chats(&mut order);
        }
        SendAdvance {
            navigation_intent: self.lifecycle.navigation_intent,
            order,
        }
    }

    fn exclude_working_chats(&self, order: &mut HashMap<RailSessionIdentity, usize>) {
        // Pinned and grouped chats may be working without changing sections.
        for id in &self.activity.working_sessions {
            order.remove(id);
        }
    }

    pub(in crate::app) fn advance_after_send(
        &mut self,
        mut advance: SendAdvance,
        target: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.lifecycle.navigation_intent != advance.navigation_intent
            || self.composer.sessions.current_buffer() != target
            || !self.composer.focus.is_focused(window)
            || !self.composer.input.read(cx).value().is_empty()
            || self.has_composer_attachments()
        {
            return;
        }

        self.exclude_working_chats(&mut advance.order);
        let rows = self.prepared_active_rows(cx);
        let next = rows
            .visible_items()
            .filter_map(|item| {
                let rank = advance.order.get(&RailSessionIdentity::for_item(item))?;
                Some((*rank, item))
            })
            .min_by_key(|(rank, _)| *rank);
        if let Some((_, item)) = next {
            self.select_visible_session(item.clone(), window, cx);
        } else {
            self.new_session(self.project.path.clone(), window, cx);
        }
    }

    pub(in crate::app) fn switch_worker(
        &mut self,
        direction: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.native_workspace_covered_by_overlay()
            || self.keyboard_overlay_focus(window, cx).is_some()
        {
            return;
        }
        let selected = self.sidebar_catalog_row(&self.sessions.all);
        let rows = worker_navigation_rows(
            &self.sessions.all,
            &self.activity.agents,
            self.sidebar_worker_root(),
        );
        let Some(root) = rows.first() else { return };
        let expanded = self
            .views
            .run_panel
            .read(cx)
            .workers_expanded_for(&root.catalog_key());
        let selected_index = rows
            .iter()
            .position(|session| selected.is_some_and(|row| row.same_record(session)));
        let visible = visible_worker_indices(rows.len(), selected_index, expanded);
        let current = visible
            .iter()
            .position(|index| Some(*index) == selected_index);
        let Some(index) = worker_step(visible.len(), current, direction) else {
            return;
        };
        let session = rows[visible[index]];
        self.select_rail_session(session.catalog_key(), window, cx);
    }

    pub(in crate::app) fn selected_rail_root(&self) -> Option<&SessionSummary> {
        if self.sessions.selected_draft.is_some() {
            return None;
        }
        let catalog = &self.sessions.visible;
        catalog.root_for_row(self.sidebar_catalog_row(catalog)?)
    }

    pub(in crate::app) fn switch_transcript_session(
        &mut self,
        direction: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.native_workspace_covered_by_overlay()
            || self.keyboard_overlay_focus(window, cx).is_some()
        {
            return;
        }
        let Some(selected) = self.selected_rail_identity() else {
            return;
        };
        let mut active = self.visible_session_targets();
        let active_index = active.iter().position(|item| selected.matches(item));
        let archived = if self.sessions.status_filter.is_some()
            || active_index.is_some_and(|i| {
                i.checked_add_signed(direction)
                    .is_none_or(|next| next < active.len())
            }) {
            Default::default()
        } else {
            self.views
                .archived_session_rail
                .update(cx, |rail, _| rail.sorted_rows(self))
        };
        let current = active_index.or_else(|| {
            archived
                .iter()
                .position(|row| row.item.matches(&selected))
                .map(|i| active.len() + i)
        });
        let Some(step) = session_step(active.len(), archived.len(), current, direction) else {
            return;
        };
        let target = match step {
            SessionStep::Active(index) => active.swap_remove(index),
            SessionStep::Archived(index) => {
                let Some(target) = archived[index].item.resolve(self) else {
                    return;
                };
                target
            }
        };
        self.select_visible_session(target, window, cx);
        self.sessions.archived_expanded = matches!(step, SessionStep::Archived(_));
        self.notify_session_rail_shell(cx);
        cx.notify();
    }
}

#[cfg(test)]
#[path = "navigation_tests.rs"]
mod tests;
