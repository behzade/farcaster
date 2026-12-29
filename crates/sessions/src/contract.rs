use farcaster_contracts::Backend;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use serde_json::Value;

use super::activity::AgentActivity;

pub const RUNNING_ACTIVITY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UsageSummary {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total: u64,
    pub cost_micros: u64,
}

impl UsageSummary {
    pub fn add(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cache_read = self.cache_read.saturating_add(other.cache_read);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
        self.total = self.total.saturating_add(other.total);
        self.cost_micros = self.cost_micros.saturating_add(other.cost_micros);
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct SessionTarget {
    pub harness: Backend,
    pub id: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionImport {
    pub id: String,
    pub harness: Backend,
    pub path: PathBuf,
    pub project: PathBuf,
    pub title: String,
    pub first_user_message: String,
    pub timestamp: String,
    pub parent_session: Option<String>,
    pub forked_from: Option<String>,
    pub modified: SystemTime,
    pub message_count: usize,
    pub usage: UsageSummary,
    pub archived: bool,
    pub is_running: bool,
    pub search: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionSummary {
    pub has_local_transcript: bool,
    pub id: String,
    pub draft_id: Option<String>,
    pub worker_profile: Option<String>,
    pub app_session_id: i64,
    pub profile_id: Option<String>,
    pub harness: Backend,
    pub path: PathBuf,
    pub project: PathBuf,
    pub title: String,
    pub first_user_message: String,
    pub timestamp: String,
    pub created_at: Option<SystemTime>,
    pub parent_session: Option<String>,
    pub forked_from: Option<String>,
    pub parent_harness: Option<Backend>,
    pub parent_app_session_id: Option<i64>,
    pub modified: SystemTime,
    pub message_count: usize,
    pub usage: UsageSummary,
    pub archived: bool,
    pub is_running: bool,
    pub model: Option<(String, String)>,
    pub thinking_level: Option<String>,
    pub search: Arc<str>,
}

impl SessionSummary {
    pub fn import(value: SessionImport) -> Self {
        let is_running = value.is_running
            && SystemTime::now()
                .duration_since(value.modified)
                .unwrap_or_default()
                <= RUNNING_ACTIVITY_TIMEOUT;
        let parent_harness = value.parent_session.as_ref().map(|_| value.harness);
        Self {
            id: value.id,
            app_session_id: 0,
            draft_id: None,
            has_local_transcript: false,
            worker_profile: None,
            profile_id: crate::profile_id_from_locator(&value.path),
            harness: value.harness,
            path: value.path,
            project: value.project,
            title: value.title,
            first_user_message: value.first_user_message,
            created_at: super::activity::parse_iso_timestamp(&value.timestamp),
            timestamp: value.timestamp,
            parent_session: value.parent_session,
            forked_from: value.forked_from,
            parent_harness,
            parent_app_session_id: None,
            modified: value.modified,
            message_count: value.message_count,
            usage: value.usage,
            archived: value.archived,
            is_running,
            model: None,
            thinking_level: None,
            search: value.search.to_lowercase().into(),
        }
    }

    /// A partial move can leave members of a family in different projects.
    pub fn common_project(family: &[Self]) -> Option<&Path> {
        let project = family.first()?.project.as_path();
        family
            .iter()
            .all(|row| row.project == project)
            .then_some(project)
    }

    pub fn same_record(&self, other: &Self) -> bool {
        if self.app_session_id > 0 && other.app_session_id > 0 {
            return self.app_session_id == other.app_session_id;
        }
        self.path == other.path
            && self.harness == other.harness
            && self.profile_id == other.profile_id
            && self.project == other.project
    }

    /// A stable app ID can point to a different backend record after a move.
    pub fn same_native_target(&self, other: &Self) -> bool {
        self.harness == other.harness
            && self.profile_id == other.profile_id
            && self.id == other.id
            && self.path == other.path
            && self.project == other.project
    }

    pub fn target(&self) -> SessionTarget {
        SessionTarget {
            harness: self.harness,
            id: self.id.clone(),
            path: self.path.clone(),
        }
    }

    pub fn key(&self) -> crate::SessionKey {
        self.key_with_locator(|| crate::normalize_session_path(&self.path))
    }

    pub fn catalog_key(&self) -> crate::SessionKey {
        self.key_with_locator(|| self.path.clone())
    }

    fn key_with_locator(&self, locator: impl FnOnce() -> PathBuf) -> crate::SessionKey {
        crate::AppSessionId::new(self.app_session_id).map_or_else(
            || crate::SessionKey::Locator {
                harness: self.harness,
                profile_id: self.profile_id.clone(),
                path: locator(),
            },
            crate::SessionKey::App,
        )
    }

    pub fn native_identity(&self) -> crate::NativeSessionIdentity {
        crate::NativeSessionIdentity {
            project: self.project.clone(),
            harness: self.harness,
            profile_id: self.profile_id.clone(),
            id: self.id.clone(),
        }
    }

    pub fn with_app_session_id(mut self, app_session_id: i64) -> Self {
        self.app_session_id = app_session_id;
        self
    }

    pub fn search_text(&self) -> &str {
        &self.search
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(clippy::too_many_arguments)]
    pub fn from_cached(
        id: String,
        path: PathBuf,
        project: PathBuf,
        title: String,
        first_user_message: String,
        timestamp: String,
        parent_session: Option<String>,
        modified: SystemTime,
        message_count: usize,
        usage: UsageSummary,
        archived: bool,
        is_running: bool,
        search: String,
    ) -> Self {
        Self::from_cached_for_harness(
            id,
            Backend::Pi,
            path,
            project,
            title,
            first_user_message,
            timestamp,
            parent_session,
            modified,
            message_count,
            usage,
            archived,
            is_running,
            search,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn from_cached_for_harness(
        id: String,
        harness: Backend,
        path: PathBuf,
        project: PathBuf,
        title: String,
        first_user_message: String,
        timestamp: String,
        parent_session: Option<String>,
        modified: SystemTime,
        message_count: usize,
        usage: UsageSummary,
        archived: bool,
        is_running: bool,
        search: String,
    ) -> Self {
        let is_running = is_running
            && SystemTime::now()
                .duration_since(modified)
                .unwrap_or_default()
                <= RUNNING_ACTIVITY_TIMEOUT;
        let parent_harness = parent_session.as_ref().map(|_| harness);
        Self {
            id,
            app_session_id: 0,
            draft_id: None,
            has_local_transcript: false,
            worker_profile: None,
            profile_id: crate::profile_id_from_locator(&path),
            harness,
            path,
            project,
            title,
            first_user_message,
            created_at: super::activity::parse_iso_timestamp(&timestamp),
            timestamp,
            parent_session,
            forked_from: None,
            parent_harness,
            parent_app_session_id: None,
            modified,
            message_count,
            usage,
            archived,
            is_running,
            model: None,
            thinking_level: None,
            search: search.into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct SessionDiscovery {
    pub sessions: Vec<SessionSummary>,
    pub activities: HashMap<String, AgentActivity>,
    #[allow(
        dead_code,
        reason = "Adapters report scan completeness alongside discovered sessions."
    )]
    pub exhaustive: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferMember {
    pub path: PathBuf,
    pub id: String,
    pub parent_id: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionTransfer {
    pub root: PathBuf,
    pub paths: HashMap<PathBuf, PathBuf>,
    pub ids: HashMap<String, String>,
}

impl SessionTransfer {
    /// Backend groups arrive in family order, with the root group first.
    pub fn append(&mut self, group: Self) {
        if self.paths.is_empty() {
            *self = group;
        } else {
            self.paths.extend(group.paths);
            self.ids.extend(group.ids);
        }
    }

    pub fn unchanged(family: &[SessionSummary]) -> Result<Self, String> {
        let root = family.first().ok_or("session family is empty")?;
        Ok(Self {
            root: root.path.clone(),
            paths: family
                .iter()
                .map(|row| (row.path.clone(), row.path.clone()))
                .collect(),
            ids: HashMap::new(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RestoredQuestion {
    pub id: String,
    pub title: String,
    pub options: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct LoadedHistory {
    pub messages: Arc<Vec<Value>>,
    pub model: Option<(String, String)>,
    pub thinking_level: Option<String>,
    pub pending_question: Option<RestoredQuestion>,
    pub prompt_deliveries: Option<PromptDeliveryReconciliation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PromptDeliveryReconciliation {
    pub delivered: Vec<String>,
    pub pending: Vec<String>,
    pub absence_is_not_delivered: bool,
}

#[cfg(test)]
#[path = "contract_tests.rs"]
mod tests;
