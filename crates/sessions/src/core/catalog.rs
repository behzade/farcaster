use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use super::super::{NativeSessionIdentity, SessionSummary};

pub fn document_is_live(
    session: &SessionSummary,
    interacted: bool,
    transport_attached: bool,
) -> bool {
    transport_attached || session.is_running || (interacted && !session.archived)
}

pub fn filter_session_tree(sessions: Vec<SessionSummary>, query: &str) -> Vec<SessionSummary> {
    if query.is_empty() {
        return sessions;
    }
    super::SessionCatalog::from(sessions).into_filtered_families(query)
}

pub fn root_sessions(sessions: &[SessionSummary]) -> Vec<&SessionSummary> {
    let index = SessionRootIndex::new(sessions);
    sessions
        .iter()
        .filter(|session| index.parent(session).is_none())
        .collect()
}

pub struct SessionRootIndex<'a> {
    by_id: HashMap<NativeSessionIdentity, &'a SessionSummary>,
    pub(super) duplicate_native_ids: HashSet<NativeSessionIdentity>,
    by_path: HashMap<&'a Path, &'a SessionSummary>,
    by_app_id: HashMap<i64, &'a SessionSummary>,
}

impl<'a> SessionRootIndex<'a> {
    pub fn new(sessions: &'a [SessionSummary]) -> Self {
        let mut index = Self {
            by_id: HashMap::with_capacity(sessions.len()),
            duplicate_native_ids: HashSet::new(),
            by_path: HashMap::with_capacity(sessions.len()),
            by_app_id: HashMap::new(),
        };
        for row in sessions {
            if index.by_id.insert(row.native_identity(), row).is_some() {
                index.duplicate_native_ids.insert(row.native_identity());
            }
            index.by_path.insert(&row.path, row);
            if row.app_session_id > 0 {
                index.by_app_id.insert(row.app_session_id, row);
            }
        }
        index
    }

    pub fn parent(&self, session: &SessionSummary) -> Option<&'a SessionSummary> {
        if let Some(id) = session.parent_app_session_id {
            return self.by_app_id.get(&id).copied();
        }
        let parent = session.parent_session.as_deref()?;
        let mut identity = session.native_identity();
        identity.harness = session.parent_harness.unwrap_or(session.harness);
        identity.id = parent.to_owned();
        self.by_id.get(&identity).copied()
    }

    pub fn ancestors(&self, session: &SessionSummary) -> Vec<&'a SessionSummary> {
        let mut seen = HashSet::from([session.catalog_key()]);
        let mut ancestors = Vec::new();
        let mut current = self.parent(session);
        while let Some(parent) = current {
            if !seen.insert(parent.catalog_key()) {
                break;
            }
            ancestors.push(parent);
            current = self.parent(parent);
        }
        ancestors
    }

    pub fn root_for_path(&self, selected: Option<&Path>) -> Option<&'a SessionSummary> {
        let mut current = *self.by_path.get(selected?)?;
        for _ in 0..self.by_path.len() {
            let Some(parent) = self.parent(current) else {
                break;
            };
            current = parent;
        }
        Some(current)
    }
}

pub fn root_session_for_path<'a>(
    sessions: &'a [SessionSummary],
    selected: Option<&Path>,
) -> Option<&'a SessionSummary> {
    SessionRootIndex::new(sessions).root_for_path(selected)
}

pub fn is_subagent_path(sessions: &[SessionSummary], path: &Path) -> bool {
    sessions.iter().any(|session| {
        session.path == path
            && (session.parent_session.is_some() || session.parent_app_session_id.is_some())
    })
}

#[cfg(test)]
pub fn descendant_sessions<'a>(
    sessions: &'a [SessionSummary],
    root_id: &str,
) -> Vec<(&'a SessionSummary, usize)> {
    sessions
        .iter()
        .find(|session| session.id == root_id)
        .map_or_else(Vec::new, |root| {
            descendant_sessions_for_root(sessions, root)
        })
}

pub fn descendant_sessions_for_root<'a>(
    sessions: &'a [SessionSummary],
    root: &SessionSummary,
) -> Vec<(&'a SessionSummary, usize)> {
    let index = SessionRootIndex::new(sessions);
    let mut by_parent = HashMap::<_, Vec<_>>::new();
    for row in sessions {
        if let Some(parent) = index.parent(row) {
            by_parent.entry(parent.catalog_key()).or_default().push(row);
        }
    }
    let mut stack = by_parent
        .get(&root.catalog_key())
        .into_iter()
        .flatten()
        .rev()
        .map(|session| (*session, 1_usize))
        .collect::<Vec<_>>();
    let mut descendants = Vec::new();
    let mut seen = HashSet::from([root.catalog_key()]);
    while let Some((session, depth)) = stack.pop() {
        if !seen.insert(session.catalog_key()) {
            continue;
        }
        descendants.push((session, depth));
        if let Some(children) = by_parent.get(&session.catalog_key()) {
            stack.extend(
                children
                    .iter()
                    .rev()
                    .map(|child| (*child, depth.saturating_add(1))),
            );
        }
    }
    descendants
}

pub fn session_family_for_path<'a>(
    sessions: &'a [SessionSummary],
    path: &Path,
) -> Option<Vec<&'a SessionSummary>> {
    if sessions.iter().filter(|row| row.path == path).count() != 1 {
        return None;
    }
    let root = root_session_for_path(sessions, Some(path))?;
    let mut family = vec![root];
    family.extend(
        descendant_sessions_for_root(sessions, root)
            .into_iter()
            .map(|(session, _)| session),
    );
    Some(family)
}

pub fn archived_root_family_for_path<'a>(
    sessions: &'a [SessionSummary],
    path: &Path,
) -> Option<Vec<&'a SessionSummary>> {
    let requested = sessions.iter().find(|session| session.path == path)?;
    if !requested.archived || SessionRootIndex::new(sessions).parent(requested).is_some() {
        return None;
    }
    session_family_for_path(sessions, path)
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
