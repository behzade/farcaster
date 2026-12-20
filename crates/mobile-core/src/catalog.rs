use std::cmp::Reverse;

use farcaster_pairing::sessions::{
    CATALOG_PAGE_SIZE, RemoteSession, SidebarCounts, submission_key,
};
use farcaster_sessions::sidebar::{Placement, Sections, folder_groups, project_groups};

#[derive(Clone, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct DrawerSession {
    pub updated_ms: Option<u64>,
    pub project_uid: Option<String>,
    pub project: String,
    pub draft: bool,
    pub position: Option<u32>,
    pub pin: Option<u32>,
    pub working: Option<u32>,
    pub archived: bool,
    pub awaiting_session: bool,
    pub folder: Option<String>,
    pub folder_position: Option<u32>,
    pub project_position: Option<u32>,
}

impl From<&RemoteSession> for DrawerSession {
    fn from(session: &RemoteSession) -> Self {
        let sidebar = session.sidebar.as_ref();
        let folder = sidebar.and_then(|item| item.folder.as_ref());
        let awaiting_session = session.awaiting_session();
        Self {
            updated_ms: session.updated_ms,
            project_uid: session.project_uid.map(|project| submission_key(project.0)),
            project: session.project.clone(),
            draft: session.draft && !awaiting_session,
            position: sidebar.map(|item| item.position),
            pin: sidebar.and_then(|item| item.pin),
            working: match sidebar {
                Some(item) => item.working,
                None => session
                    .status
                    .map_or(session.running, |status| status.is_working())
                    .then_some(u32::MAX),
            },
            archived: session.archived(),
            awaiting_session,
            folder: folder.map(|folder| folder.name.clone()),
            folder_position: folder.map(|folder| folder.position),
            project_position: sidebar.and_then(|item| item.project_position),
        }
    }
}

impl DrawerSession {
    fn placement(&self) -> Placement {
        Placement {
            archived: self.archived,
            pin: self.pin.map(|pin| pin as usize),
            working: self.working.map(|position| position as usize),
            filed: self.folder_position.is_some(),
        }
    }
}

#[derive(Clone, Copy, Default, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct DrawerCounts {
    pub pinned: u32,
    pub active: u32,
    pub working: u32,
    pub archived: u32,
}

impl From<SidebarCounts> for DrawerCounts {
    fn from(counts: SidebarCounts) -> Self {
        Self {
            pinned: counts.pinned,
            active: counts.active,
            working: counts.working,
            archived: counts.archived,
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct DrawerCatalog {
    pub sessions: Vec<DrawerSession>,
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum DrawerEntry {
    Project { machine: u32, index: u32 },
    Folder { machine: u32, index: u32 },
    Session { machine: u32, index: u32 },
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct DrawerSections {
    pub pinned: Vec<DrawerEntry>,
    pub active: Vec<DrawerEntry>,
    pub working: Vec<DrawerEntry>,
    pub archived: Vec<DrawerEntry>,
}

#[derive(Clone, Copy)]
struct Item<'a> {
    machine: u32,
    index: u32,
    chat: &'a DrawerSession,
}

impl Item<'_> {
    fn entry(self) -> DrawerEntry {
        DrawerEntry::Session {
            machine: self.machine,
            index: self.index,
        }
    }
}

// Saved positions are only comparable within the same machine. Merge sorted
// queues by the age of their next chat, keeping each desktop's relative order.
fn merge_active(items: Vec<Item<'_>>, machines: usize) -> Vec<Item<'_>> {
    let mut merged = Vec::with_capacity(items.len());
    let mut queues = vec![Vec::new(); machines];
    for item in items {
        queues[item.machine as usize].push(item);
    }
    // Keep the next chat at the end so we can remove it in constant time.
    for queue in &mut queues {
        queue.sort_by_key(|item| {
            (
                item.chat.draft,
                Reverse(item.chat.position),
                item.chat.updated_ms,
                Reverse(item.index),
            )
        });
    }
    while let Some(next) = queues
        .iter()
        .filter_map(|queue| queue.last())
        .max_by_key(|item| {
            (
                item.chat.draft,
                item.chat.updated_ms,
                Reverse((item.index, item.machine)),
            )
        })
        .copied()
    {
        queues[next.machine as usize].pop();
        merged.push(next);
    }
    merged
}

#[cfg_attr(feature = "bindings", uniffi::export)]
pub fn drawer_order(catalogs: Vec<DrawerCatalog>, grouped: bool) -> DrawerSections {
    let items = catalogs.iter().enumerate().flat_map(|(machine, catalog)| {
        catalog
            .sessions
            .iter()
            .enumerate()
            .map(move |(index, chat)| Item {
                machine: machine as u32,
                index: index as u32,
                chat,
            })
    });
    let mut sections = Sections::split(items, grouped, |item| item.chat.placement());
    sections.archived.sort_by_key(|item| {
        (
            Reverse(item.chat.updated_ms),
            item.chat.position,
            item.machine,
        )
    });
    let items = merge_active(sections.active, catalogs.len());
    let mut active = Vec::with_capacity(items.len());
    if grouped {
        let projects = project_groups(
            items,
            |item| {
                let uid = item.chat.project_uid.as_deref();
                (
                    uid,
                    uid.is_none()
                        .then_some((item.machine, item.chat.project.as_str())),
                )
            },
            |_, item| item.chat.project_position.map(|position| position as usize),
        );
        for (_, group) in projects {
            let Item { machine, index, .. } = group[0];
            active.push(DrawerEntry::Project { machine, index });
            active.extend(group.into_iter().map(Item::entry));
        }
    } else {
        let (unfiled, folders) = folder_groups(items, |item| {
            item.chat
                .folder_position
                .map(|position| (item.machine, position))
        });
        active.extend(unfiled.into_iter().map(Item::entry));
        for group in folders.into_values() {
            let Item { machine, index, .. } = group[0];
            active.push(DrawerEntry::Folder { machine, index });
            active.extend(group.into_iter().map(Item::entry));
        }
    }
    DrawerSections {
        pinned: sections.pinned.into_iter().map(Item::entry).collect(),
        active,
        working: sections.working.into_iter().map(Item::entry).collect(),
        archived: sections.archived.into_iter().map(Item::entry).collect(),
    }
}

/// A sidebar page covers the same range in each section. Older desktops
/// return one flat page, which advances by the number of rows received.
pub fn next_catalog_offset(
    offset: u32,
    rows: usize,
    more: bool,
    counts: Option<SidebarCounts>,
) -> Option<u32> {
    let step = if counts.is_some() {
        CATALOG_PAGE_SIZE
    } else {
        rows
    };
    (more && step > 0).then(|| offset.saturating_add(step as u32))
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
