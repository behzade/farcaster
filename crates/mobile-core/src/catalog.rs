use std::{cmp::Reverse, collections::HashMap};

use farcaster_pairing::sessions::{RemoteSession, submission_key};

#[derive(Clone, serde::Deserialize, serde::Serialize)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct DrawerSession {
    pub updated_ms: Option<u64>,
    pub project_uid: Option<String>,
    pub project: String,
}

impl From<&RemoteSession> for DrawerSession {
    fn from(session: &RemoteSession) -> Self {
        Self {
            updated_ms: session.updated_ms,
            project_uid: session.project_uid.map(|project| submission_key(project.0)),
            project: session.project.clone(),
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct DrawerCatalog {
    pub sessions: Vec<DrawerSession>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum DrawerEntry {
    Project { machine: u32, index: u32 },
    Session { machine: u32, index: u32 },
}

#[cfg_attr(feature = "bindings", uniffi::export)]
pub fn drawer_order(catalogs: Vec<DrawerCatalog>, grouped: bool) -> Vec<DrawerEntry> {
    let mut newest = catalogs
        .iter()
        .enumerate()
        .flat_map(|(machine, catalog)| {
            catalog
                .sessions
                .iter()
                .enumerate()
                .map(move |(index, session)| {
                    (Reverse(session.updated_ms), index as u32, machine as u32)
                })
        })
        .collect::<Vec<_>>();
    newest.sort_unstable();
    if !grouped {
        return newest
            .into_iter()
            .map(|(_, index, machine)| DrawerEntry::Session { machine, index })
            .collect();
    }
    let mut buckets = HashMap::new();
    let mut projects: Vec<Vec<(u32, u32)>> = Vec::new();
    for (_, index, machine) in newest {
        let session = &catalogs[machine as usize].sessions[index as usize];
        let key = (
            session.project_uid.as_deref(),
            session
                .project_uid
                .is_none()
                .then_some((machine, session.project.as_str())),
        );
        let bucket = *buckets.entry(key).or_insert_with(|| {
            projects.push(Vec::new());
            projects.len() - 1
        });
        projects[bucket].push((machine, index));
    }
    let mut entries = Vec::new();
    for project in projects {
        let (machine, index) = project[0];
        entries.push(DrawerEntry::Project { machine, index });
        entries.extend(
            project
                .into_iter()
                .map(|(machine, index)| DrawerEntry::Session { machine, index }),
        );
    }
    entries
}
