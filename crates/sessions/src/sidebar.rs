use std::{
    cmp::Reverse,
    collections::{BTreeMap, HashSet},
};

use crate::{DraftSession, SessionOrder, SessionSummary};

pub type ActiveKey = (bool, Reverse<i128>, Reverse<i64>);

impl SessionOrder {
    pub fn active_key(&self, id: i64, unsent_draft: bool) -> ActiveKey {
        (!unsent_draft, Reverse(self.position(id)), Reverse(id))
    }
}

pub fn session_archive_order(row: &SessionSummary) -> (u64, i64) {
    let recency = row
        .modified
        .duration_since(std::time::UNIX_EPOCH)
        .map(|age| age.as_millis().try_into().unwrap_or(u64::MAX))
        .unwrap_or_default();
    (recency, row.app_session_id)
}

pub fn draft_archive_order(draft: &DraftSession) -> (u64, i64) {
    (draft.created_ms, draft.app_session_id)
}

pub enum Row<'a> {
    Draft(DraftSession),
    Session(&'a SessionSummary),
}

impl Row<'_> {
    pub fn id(&self) -> i64 {
        match self {
            Self::Draft(draft) => draft.app_session_id,
            Self::Session(row) => row.app_session_id,
        }
    }

    pub fn archived(&self) -> bool {
        match self {
            Self::Draft(draft) => draft.archived,
            Self::Session(row) => row.archived,
        }
    }
}

pub struct Catalog<'a> {
    pub active: Vec<Row<'a>>,
    pub archived: Vec<Row<'a>>,
    pub archived_count: usize,
}

/// Drafts own their row until promotion. Unassigned drafts can share a
/// placeholder ID, so only deduplicate positive IDs. The desktop can count
/// archived rows without materializing its collapsed panel.
pub fn catalog<'a>(
    roots: impl Iterator<Item = &'a SessionSummary>,
    drafts: impl Iterator<Item = DraftSession>,
    order: &SessionOrder,
    include_archived: bool,
) -> Catalog<'a> {
    let mut active = Vec::new();
    let mut archived = Vec::new();
    let mut archived_count = 0;
    let mut seen = HashSet::new();
    for row in drafts.map(Row::Draft).chain(roots.map(Row::Session)) {
        if row.id() > 0 && !seen.insert(row.id()) {
            continue;
        }
        if row.archived() {
            archived_count += 1;
            if include_archived {
                archived.push(row);
            }
        } else {
            active.push(row);
        }
    }
    active.sort_by_key(|row| {
        order.active_key(
            row.id(),
            matches!(row, Row::Draft(draft) if !draft.submitted),
        )
    });
    archived.sort_by_key(|row| {
        Reverse(match row {
            Row::Draft(draft) => draft_archive_order(draft),
            Row::Session(session) => session_archive_order(session),
        })
    });
    Catalog {
        active,
        archived,
        archived_count,
    }
}

/// A session keeps its pin, folder and Active rank while it is in another section.
#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub struct Placement {
    pub pin: Option<usize>,
    pub working: Option<usize>,
    pub filed: bool,
    pub archived: bool,
}

impl Placement {
    pub fn can_move_to_working(self, grouped: bool) -> bool {
        !self.archived && self.pin.is_none() && !self.filed && !grouped
    }

    pub fn working_position(self, grouped: bool) -> Option<usize> {
        self.working.filter(|_| self.can_move_to_working(grouped))
    }
}

pub struct Sections<T> {
    pub pinned: Vec<T>,
    pub active: Vec<T>,
    pub working: Vec<T>,
    pub archived: Vec<T>,
}

impl<T> Sections<T> {
    /// Keep incoming Active and Archived order. Each host supplies its own
    /// saved order, even when a phone is showing more than one host.
    pub fn split(
        items: impl IntoIterator<Item = T>,
        grouped: bool,
        placement: impl Fn(&T) -> Placement,
    ) -> Self {
        let mut pinned = Vec::new();
        let mut working = Vec::new();
        let mut active = Vec::new();
        let mut archived = Vec::new();
        for item in items {
            let place = placement(&item);
            if place.archived {
                archived.push(item);
            } else if let Some(position) = place.pin {
                pinned.push((position, item));
            } else if let Some(position) = place.working_position(grouped) {
                working.push((position, item));
            } else {
                active.push(item);
            }
        }
        let ordered = |mut rows: Vec<(usize, T)>| {
            rows.sort_by_key(|(position, _)| *position);
            rows.into_iter().map(|(_, item)| item).collect()
        };
        Self {
            pinned: ordered(pinned),
            active,
            working: ordered(working),
            archived,
        }
    }
}

pub fn folder_groups<K: Ord, T>(
    items: Vec<T>,
    folder: impl Fn(&T) -> Option<K>,
) -> (Vec<T>, BTreeMap<K, Vec<T>>) {
    let mut unfiled = Vec::new();
    let mut groups = BTreeMap::<K, Vec<T>>::new();
    for item in items {
        if let Some(key) = folder(&item) {
            groups.entry(key).or_default().push(item);
        } else {
            unfiled.push(item);
        }
    }
    (unfiled, groups)
}

/// Group a sorted list without losing the order of the sessions inside
/// each project. Hosts can supply a saved position for each project.
pub fn project_groups<K: Ord, T>(
    items: Vec<T>,
    project: impl Fn(&T) -> K,
    position: impl Fn(&K, &T) -> Option<usize>,
) -> Vec<(K, Vec<T>)> {
    let mut groups = BTreeMap::<K, Vec<T>>::new();
    for item in items {
        groups.entry(project(&item)).or_default().push(item);
    }
    let mut groups = groups.into_iter().collect::<Vec<_>>();
    groups.sort_by_key(|(key, group)| position(key, &group[0]).unwrap_or(usize::MAX));
    groups
}

#[cfg(test)]
#[path = "sidebar_tests.rs"]
mod tests;
