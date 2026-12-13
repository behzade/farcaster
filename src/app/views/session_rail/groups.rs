use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    path::Path,
};

use crate::{
    app::ui::primitives::ReorderPosition,
    sessions::{DraftSession, SessionSummary},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::app) enum SessionRailKind {
    Project,
    Archived,
}

#[derive(Clone, Debug)]
pub(super) struct SessionRailItem {
    pub(super) session: SessionSummary,
    pub(super) kind: SessionRailKind,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub(super) enum ActiveSessionItem {
    Draft(DraftSession),
    Session(SessionRailItem),
}

impl ActiveSessionItem {
    pub(super) fn app_session_id(&self) -> i64 {
        match self {
            Self::Draft(draft) => draft.app_session_id,
            Self::Session(item) => item.session.app_session_id,
        }
    }

    pub(super) fn project(&self) -> &Path {
        match self {
            Self::Draft(draft) => draft.project.as_path(),
            Self::Session(item) => item.session.project.as_path(),
        }
    }
}

pub(super) fn session_archive_order(row: &SessionSummary) -> (u64, i64) {
    let recency = row
        .modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|age| age.as_millis().try_into().unwrap_or(u64::MAX))
        .unwrap_or_default();
    (recency, row.app_session_id)
}

pub(super) fn draft_archive_order(draft: &DraftSession) -> (u64, i64) {
    (draft.created_ms, draft.app_session_id)
}

#[derive(Clone, Debug, Default)]
pub(super) struct SessionRailLists {
    pub(super) active: Vec<ActiveSessionItem>,
    pub(super) archived: Vec<ActiveSessionItem>,
    pub(super) archived_count: usize,
}

#[cfg(test)]
pub(super) fn session_rail_lists(
    sessions: &[SessionSummary],
    drafts: &[DraftSession],
    project_filter: Option<&Path>,
    manual_order: &[i64],
) -> SessionRailLists {
    session_rail_lists_for_roots(
        crate::sessions::root_sessions(sessions),
        drafts,
        project_filter,
        manual_order,
    )
}

#[cfg(test)]
pub(super) fn session_rail_lists_for_roots<'a>(
    roots: impl IntoIterator<Item = &'a SessionSummary>,
    drafts: &[DraftSession],
    project_filter: Option<&Path>,
    manual_order: &[i64],
) -> SessionRailLists {
    build_session_rail_lists(
        roots,
        drafts,
        |p| project_filter.is_none_or(|f| f == p),
        manual_order,
        true,
        |_| {},
    )
}

pub(super) fn active_session_rail_lists_for_roots<'a, 'd>(
    roots: impl IntoIterator<Item = &'a SessionSummary>,
    drafts: impl IntoIterator<Item = &'d DraftSession>,
    project_filter: impl Fn(&Path) -> bool,
    manual_order: &[i64],
    present_draft: impl Fn(&mut DraftSession),
) -> SessionRailLists {
    build_session_rail_lists(
        roots,
        drafts,
        project_filter,
        manual_order,
        false,
        present_draft,
    )
}

pub(super) fn archived_session_rows_for_roots<'a, 'd>(
    roots: impl IntoIterator<Item = &'a SessionSummary>,
    drafts: impl IntoIterator<Item = &'d DraftSession>,
    project_filter: impl Fn(&Path) -> bool,
) -> Vec<ActiveSessionItem> {
    build_session_rail_lists(
        roots.into_iter().filter(|row| row.archived),
        drafts.into_iter().filter(|draft| draft.archived),
        project_filter,
        &[],
        true,
        |_| {},
    )
    .archived
}

fn build_session_rail_lists<'a, 'd>(
    roots: impl IntoIterator<Item = &'a SessionSummary>,
    drafts: impl IntoIterator<Item = &'d DraftSession>,
    project_filter: impl Fn(&Path) -> bool,
    manual_order: &[i64],
    include_archived: bool,
    present_draft: impl Fn(&mut DraftSession),
) -> SessionRailLists {
    #[cfg(test)]
    tests::record_list_build();
    let mut active = Vec::new();
    let mut archived = Vec::new();
    let mut archived_count = 0;
    let mut shadowed = HashSet::new();
    for draft in drafts
        .into_iter()
        .filter(|draft| project_filter(&draft.project))
    {
        if draft.archived {
            archived_count += 1;
            if draft.app_session_id > 0 {
                shadowed.insert(draft.app_session_id);
            }
            if include_archived {
                archived.push(ActiveSessionItem::Draft(draft.clone()));
            }
        } else {
            let mut row = draft.clone();
            present_draft(&mut row);
            active.push(ActiveSessionItem::Draft(row));
        }
    }

    for session in roots
        .into_iter()
        .filter(|session| project_filter(&session.project))
    {
        let (items, kind) = if session.archived {
            if shadowed.contains(&session.app_session_id) {
                continue;
            }
            archived_count += 1;
            if !include_archived {
                continue;
            }
            (&mut archived, SessionRailKind::Archived)
        } else {
            (&mut active, SessionRailKind::Project)
        };
        items.push(ActiveSessionItem::Session(SessionRailItem {
            session: session.clone(),
            kind,
        }));
    }

    active.sort_by(|left, right| {
        right
            .app_session_id()
            .cmp(&left.app_session_id())
            .then_with(|| active_kind_rank(left).cmp(&active_kind_rank(right)))
    });
    active.dedup_by(|left, right| {
        let id = left.app_session_id();
        id > 0 && id == right.app_session_id()
    });
    apply_manual_order(&mut active, manual_order, ActiveSessionItem::app_session_id);
    active.sort_by_key(|item| !matches!(item, ActiveSessionItem::Draft(draft) if !draft.submitted));
    archived.sort_by_key(|item| {
        Reverse(match item {
            ActiveSessionItem::Draft(draft) => draft_archive_order(draft),
            ActiveSessionItem::Session(item) => session_archive_order(&item.session),
        })
    });

    SessionRailLists {
        active,
        archived,
        archived_count,
    }
}

fn apply_manual_order<T>(items: &mut [T], order: &[i64], app_session_id: impl Fn(&T) -> i64) {
    if order.is_empty() || items.len() < 2 {
        return;
    }
    let rank = order
        .iter()
        .enumerate()
        .map(|(index, id)| (*id, index))
        .collect::<HashMap<_, _>>();
    items.sort_by(|left, right| {
        match (
            rank.get(&app_session_id(left)),
            rank.get(&app_session_id(right)),
        ) {
            (Some(left), Some(right)) => left.cmp(right),
            (None, Some(_)) => std::cmp::Ordering::Less,
            (Some(_), None) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    });
}

pub(super) fn merge_visible_session_order(all: &[i64], visible: &[i64]) -> Vec<i64> {
    let visible_ids = visible
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    let mut reordered = visible.iter().copied();
    all.iter()
        .map(|id| {
            if visible_ids.contains(id) {
                reordered.next().unwrap_or(*id)
            } else {
                *id
            }
        })
        .collect()
}

pub(super) fn reordered_session_ids(
    visible: &[i64],
    source: i64,
    target: i64,
    position: ReorderPosition,
) -> Option<Vec<i64>> {
    if source == target {
        return None;
    }
    let mut order = visible.to_vec();
    let source_index = order.iter().position(|id| *id == source)?;
    order.remove(source_index);
    let target_index = order.iter().position(|id| *id == target)?;
    let insertion = target_index + usize::from(position == ReorderPosition::After);
    order.insert(insertion, source);
    (order != visible).then_some(order)
}

const fn active_kind_rank(item: &ActiveSessionItem) -> u8 {
    match item {
        ActiveSessionItem::Draft(_) => 0,
        ActiveSessionItem::Session(_) => 1,
    }
}

#[cfg(test)]
#[path = "groups_scale_tests.rs"]
mod scale_tests;
#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;
