use crate::{AgentLaunchConfig, Backend, contract::CapabilitySupport::Available};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use farcaster_sessions::{LoadedHistory, SessionSummary, SessionTarget, SessionTransfer};

use super::backend::{BackendAdapter, for_backend};

/// Only a confirmed refusal permits replay against the original session.
/// A transport loss or failed rollback leaves the affected targets on hold.
#[derive(Debug)]
pub struct SessionChangeError {
    pub message: String,
    pub unconfirmed: Vec<SessionTarget>,
}

impl From<String> for SessionChangeError {
    fn from(message: String) -> Self {
        Self {
            message,
            unconfirmed: Vec::new(),
        }
    }
}

impl From<&str> for SessionChangeError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl std::fmt::Display for SessionChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SessionChangeError {}

pub(super) fn validate_session_locator(harness: Backend, path: &Path) -> Result<(), String> {
    for_backend(harness).validate_locator(path).map(|_| ())
}

pub(super) fn validate_native_id(
    harness: Backend,
    path: &Path,
    expected: &str,
) -> Result<String, String> {
    let adapter = for_backend(harness);
    let id = adapter.validate_locator(path)?;
    if id != expected && !adapter.is_legacy_locator(path, expected) {
        return Err(format!(
            "session locator does not match its {harness} identity"
        ));
    }
    Ok(id)
}

fn validate_session_target(target: &SessionTarget) -> Result<String, String> {
    validate_native_id(target.harness, &target.path, &target.id)
}

pub fn can_restore_session(target: &SessionTarget) -> bool {
    super::supports_session_resume(target.harness) && validate_session_target(target).is_ok()
}

fn session_capabilities(harness: Backend) -> crate::contract::SessionCapabilities {
    for_backend(harness).descriptor().capabilities.sessions
}

pub fn supports_session_move(harness: Backend) -> bool {
    session_capabilities(harness).move_project == Available
}

pub fn supports_session_delete(harness: Backend) -> bool {
    session_capabilities(harness).delete == Available
}

pub fn supports_session_rename(harness: Backend) -> bool {
    session_capabilities(harness).rename == Available
}

struct FamilyGroup<T> {
    harness: Backend,
    config: AgentLaunchConfig,
    members: Vec<T>,
}

fn checked_group<'a, T>(
    groups: &'a mut Vec<FamilyGroup<T>>,
    config: &AgentLaunchConfig,
    harness: Backend,
    path: &Path,
    id: &str,
    profile: Option<&str>,
    destination: Option<&Path>,
) -> Result<&'a mut FamilyGroup<T>, String> {
    let adapter = for_backend(harness);
    adapter.validate_family_id(id)?;
    let locator_profile = crate::profile_id_from_locator(path);
    if let (Some(saved), Some(locator)) = (profile, locator_profile.as_deref())
        && saved != locator
    {
        return Err(format!(
            "session locator does not match its {harness} profile"
        ));
    }
    let profile = profile.or(locator_profile.as_deref());
    let index = groups.iter().position(|group| {
        group.harness == harness && group.config.profile_id.as_deref() == profile
    });
    let group = match index {
        Some(index) => &mut groups[index],
        None => {
            let mut command = config.clone();
            command.profile_id = profile.map(str::to_owned);
            command.validate_profile_backend(harness)?;
            adapter.validate_family_profile(&command, destination)?;
            groups.push_mut(FamilyGroup {
                harness,
                config: command,
                members: Vec::new(),
            })
        }
    };
    Ok(group)
}

fn move_target(session: &SessionSummary) -> Result<String, String> {
    if !supports_session_move(session.harness) {
        return Err(format!(
            "Moving {} sessions between projects is not supported",
            session.harness
        ));
    }
    validate_native_id(session.harness, &session.path, &session.id)
}

pub fn validate_session_move(family: &[SessionSummary]) -> Result<(), String> {
    if family.is_empty() {
        return Err("session family is empty".into());
    }
    for session in family {
        move_target(session)?;
    }
    Ok(())
}

struct MovePlan<'a> {
    groups: Vec<FamilyGroup<SessionSummary>>,
    source_ids: HashMap<&'a Path, &'a str>,
}

fn plan_move<'a>(
    config: &AgentLaunchConfig,
    family: &'a [SessionSummary],
    destination: &Path,
) -> Result<MovePlan<'a>, String> {
    if family.is_empty() {
        return Err("session family is empty".into());
    }
    let mut groups = Vec::new();
    let mut source_ids = HashMap::new();
    let mut ids = HashSet::new();
    let mut resolved = HashMap::new();
    for session in family {
        let id = move_target(session)?;
        // SessionTransfer keys span every backend and profile in a family.
        if source_ids
            .insert(session.path.as_path(), session.id.as_str())
            .is_some()
            || !ids.insert(&session.id)
        {
            return Err("The session family has ambiguous move targets".into());
        }
        let group = checked_group(
            &mut groups,
            config,
            session.harness,
            &session.path,
            &id,
            session.profile_id.as_deref(),
            Some(destination),
        )?;
        let mut member = session.clone();
        if member.id != id {
            resolved.insert(member.id, id.clone());
            member.id = id;
        }
        group.members.push(member);
    }
    if !resolved.is_empty() {
        let mut native_ids = HashSet::new();
        for member in groups.iter_mut().flat_map(|group| &mut group.members) {
            if !native_ids.insert(&member.id) {
                return Err(format!("duplicate session id in move: {}", member.id));
            }
            if let Some(parent) = member.parent_session.as_mut()
                && let Some(native) = resolved.get(parent)
            {
                parent.clone_from(native);
            }
        }
    }
    Ok(MovePlan { groups, source_ids })
}

pub fn validate_session_move_with_config(
    config: &AgentLaunchConfig,
    family: &[SessionSummary],
    destination: &Path,
) -> Result<(), String> {
    plan_move(config, family, destination).map(|_| ())
}

pub fn move_session_family(
    family: &[SessionSummary],
    target_project: &Path,
) -> Result<SessionTransfer, String> {
    move_session_family_with_config(&AgentLaunchConfig::default(), family, target_project)
}

pub fn move_session_family_with_config(
    config: &AgentLaunchConfig,
    family: &[SessionSummary],
    target_project: &Path,
) -> Result<SessionTransfer, String> {
    let mut transfer = SessionTransfer::default();
    move_session_family_with_progress(config, family, target_project, |_, group| {
        transfer.append(group);
        Ok(())
    })
    .map_err(|error| error.message)?;
    Ok(transfer)
}

/// Report each completed backend/profile group before attempting the next one.
pub fn move_session_family_with_progress(
    config: &AgentLaunchConfig,
    family: &[SessionSummary],
    target_project: &Path,
    mut completed: impl FnMut(&[SessionSummary], SessionTransfer) -> Result<(), String>,
) -> Result<(), SessionChangeError> {
    let plan = plan_move(config, family, target_project)?;
    for group in plan.groups {
        // A retry must not fork or rewrite a group already at the destination.
        let mut moved = if SessionSummary::common_project(&group.members).is_some_and(|source| {
            source == target_project
                || farcaster_sessions::normalize_session_path(source)
                    == farcaster_sessions::normalize_session_path(target_project)
        }) {
            SessionTransfer::unchanged(&group.members)?
        } else {
            for_backend(group.harness).move_family_with_config(
                &group.config,
                &group.members,
                target_project,
            )?
        };
        // A path-only record changes identity even if the backend keeps its native ID.
        for member in &group.members {
            let original = plan.source_ids[member.path.as_path()];
            if original != member.id {
                let id = moved.ids.get(&member.id).unwrap_or(&member.id).clone();
                moved.ids.insert(original.to_owned(), id);
            }
        }
        completed(&group.members, moved)?;
    }
    Ok(())
}

struct DeleteMember<'a> {
    harness: Backend,
    path: &'a Path,
    id: &'a str,
    profile: Option<&'a str>,
}

fn delete_members(family: &[SessionSummary]) -> impl Iterator<Item = DeleteMember<'_>> {
    family.iter().map(|row| DeleteMember {
        harness: row.harness,
        path: &row.path,
        id: &row.id,
        profile: row.profile_id.as_deref(),
    })
}

fn delete_groups<'a>(
    config: &AgentLaunchConfig,
    members: impl Iterator<Item = DeleteMember<'a>>,
) -> Result<Vec<FamilyGroup<SessionTarget>>, String> {
    let mut groups = Vec::new();
    let mut seen = HashSet::new();
    for DeleteMember {
        harness,
        path,
        id,
        profile,
    } in members
    {
        if !supports_session_delete(harness) {
            return Err(format!("Session deletion is not supported for {harness}"));
        }
        if !seen.insert((harness, path)) {
            return Err(format!("duplicate session in deletion: {}", path.display()));
        }
        let id = validate_native_id(harness, path, id)?;
        checked_group(&mut groups, config, harness, path, &id, profile, None)?
            .members
            .push(SessionTarget {
                harness,
                path: path.to_owned(),
                id,
            });
    }
    if groups.is_empty() {
        return Err("session family is empty".into());
    }
    Ok(groups)
}

pub fn validate_session_delete_with_config(
    config: &AgentLaunchConfig,
    family: &[SessionSummary],
) -> Result<(), String> {
    delete_groups(config, delete_members(family)).map(|_| ())
}

pub fn delete_session_family(targets: &[SessionTarget]) -> Result<Vec<(PathBuf, String)>, String> {
    delete_session_family_with_config(&AgentLaunchConfig::default(), targets)
}

pub fn delete_session_family_with_config(
    config: &AgentLaunchConfig,
    targets: &[SessionTarget],
) -> Result<Vec<(PathBuf, String)>, String> {
    let members = targets.iter().map(|target| DeleteMember {
        harness: target.harness,
        path: &target.path,
        id: &target.id,
        profile: None,
    });
    let mut leftovers = Vec::new();
    delete_family(config, members, |_, remaining| {
        leftovers.extend_from_slice(remaining);
        Ok(())
    })
    .map_err(|error| error.message)?;
    Ok(leftovers)
}

/// Report each committed deletion batch, including any files left for cleanup.
pub fn delete_session_family_with_progress(
    config: &AgentLaunchConfig,
    family: &[SessionSummary],
    completed: impl FnMut(&[SessionTarget], &[(PathBuf, String)]) -> Result<(), String>,
) -> Result<(), SessionChangeError> {
    delete_family(config, delete_members(family), completed)
}

fn delete_family<'a>(
    config: &AgentLaunchConfig,
    members: impl Iterator<Item = DeleteMember<'a>>,
    mut completed: impl FnMut(&[SessionTarget], &[(PathBuf, String)]) -> Result<(), String>,
) -> Result<(), SessionChangeError> {
    let groups = delete_groups(config, members)?;
    for group in groups.into_iter().rev() {
        for_backend(group.harness).delete_family_with_config(
            &group.config,
            &group.members,
            &mut completed,
        )?;
    }
    Ok(())
}

pub fn load_session_history(
    harness: Backend,
    path: &Path,
    project: &Path,
) -> Result<LoadedHistory, String> {
    validate_session_locator(harness, path)?;
    for_backend(harness).load_history(path, project)
}

pub fn local_history_revision(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    path: &Path,
    project: &Path,
) -> Option<serde_json::Value> {
    profile_history_adapter(config, harness, path)
        .ok()?
        .local_history_revision(config, path, project)
}

pub fn load_session_history_for_import(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    path: &Path,
    project: &Path,
    preview: Option<&mut dyn FnMut(crate::HistoryPage)>,
) -> Result<(LoadedHistory, Option<serde_json::Value>), String> {
    profile_history_adapter(config, harness, path)?
        .load_history_for_import(config, path, project, preview)
}

pub fn load_session_history_for_profile(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    path: &Path,
    project: &Path,
) -> Result<LoadedHistory, String> {
    profile_history_adapter(config, harness, path)?.load_history_for_profile(config, path, project)
}

pub fn load_session_history_with_preview(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    path: &Path,
    project: &Path,
    preview: &mut dyn FnMut(Vec<serde_json::Value>),
) -> Result<LoadedHistory, String> {
    load_session_history_with_page(config, harness, path, project, &mut |page| {
        preview(page.content)
    })
}

pub fn load_session_history_with_page(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    path: &Path,
    project: &Path,
    preview: &mut dyn FnMut(crate::HistoryPage),
) -> Result<LoadedHistory, String> {
    profile_history_adapter(config, harness, path)?
        .load_history_with_preview(config, path, project, preview)
}

fn profile_history_adapter(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    path: &Path,
) -> Result<&'static dyn BackendAdapter, String> {
    config.validate_profile_backend(harness)?;
    validate_session_locator(harness, path)?;
    Ok(for_backend(harness))
}

pub fn warm_session_history_for_profile(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    path: &Path,
    project: &Path,
) -> Result<bool, String> {
    let adapter = profile_history_adapter(config, harness, path)?;
    if !adapter.supports_history_warming() {
        return Ok(false);
    }
    adapter.load_history_for_profile(config, path, project)?;
    Ok(true)
}

pub fn discover_sessions_for(
    harness: Backend,
    locator_root: Option<&Path>,
    query: &str,
) -> Result<Vec<SessionSummary>, String> {
    for_backend(harness).discover_sessions(locator_root, query)
}

pub fn discover_sessions_for_profile(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    query: &str,
) -> Result<Vec<SessionSummary>, String> {
    config.validate_profile_backend(harness)?;
    let root = config.locator_root();
    for_backend(harness).discover_sessions_for_profile(config, root.as_deref(), query)
}

pub fn historical_worker_status(
    harness: Backend,
    path: &Path,
    profile: Option<&crate::HarnessProfile>,
) -> Option<crate::WorkerStatus> {
    for_backend(harness).historical_worker_status(path, profile)
}

pub fn session_fork_source(
    harness: Backend,
    path: &Path,
    profile: Option<&crate::HarnessProfile>,
) -> Option<String> {
    for_backend(harness).fork_source(path, profile)
}

pub(super) fn import_session(session: crate::DiscoveredSession) -> SessionSummary {
    let mut summary = SessionSummary::import(farcaster_sessions::SessionImport {
        id: session.id,
        harness: session.harness,
        path: session.path,
        project: session.project,
        title: session.title,
        first_user_message: session.first_user_message,
        timestamp: session.timestamp,
        parent_session: session.parent_session,
        forked_from: session.forked_from,
        modified: session.modified,
        message_count: session.message_count,
        usage: farcaster_sessions::UsageSummary {
            input: session.usage.input,
            output: session.usage.output,
            cache_read: session.usage.cache_read,
            cache_write: session.usage.cache_write,
            total: session.usage.total,
            cost_micros: session.usage.cost_micros,
        },
        archived: session.archived,
        is_running: session.is_running,
        search: session.search,
    });
    summary.model = session.model;
    summary.thinking_level = session.thinking_level;
    summary
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionStoreMigrationPreview {
    pub backend: Backend,
    pub migration_id: &'static str,
    pub source_dir: PathBuf,
    pub target_dir: PathBuf,
    pub source_sessions: usize,
    pub target_sessions_before: usize,
    pub copyable_sessions: usize,
    pub already_present_sessions: usize,
}

impl SessionStoreMigrationPreview {
    pub fn target_sessions_after(&self) -> usize {
        self.target_sessions_before + self.copyable_sessions
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionStoreMigrationReport {
    pub backend: Backend,
    pub migration_id: &'static str,
    pub source_dir: PathBuf,
    pub target_dir: PathBuf,
    pub source_sessions: usize,
    pub target_sessions_before: usize,
    pub target_sessions_after: usize,
    pub copied_sessions: usize,
    pub skipped_existing_sessions: usize,
    pub failed_sessions: Vec<(String, String)>,
}

pub fn pending_session_store_migrations(
    config: &crate::AgentLaunchConfig,
) -> Vec<SessionStoreMigrationPreview> {
    super::known_backend_descriptors()
        .into_iter()
        .filter_map(|descriptor| {
            match for_backend(descriptor.id).inspect_session_store_migration(config) {
                Ok(preview) => preview,
                Err(error) => {
                    zlog::warn!(
                        "Failed to inspect session store migration for {}: {error}",
                        descriptor.id
                    );
                    None
                }
            }
        })
        .collect()
}

pub fn inspect_session_store_migration(
    config: &crate::AgentLaunchConfig,
    backend: Backend,
) -> Result<Option<SessionStoreMigrationPreview>, String> {
    for_backend(backend).inspect_session_store_migration(config)
}

pub fn run_session_store_migration(
    config: &crate::AgentLaunchConfig,
    backend: Backend,
) -> Result<SessionStoreMigrationReport, String> {
    for_backend(backend).run_session_store_migration(config)
}

#[cfg(test)]
#[path = "session_storage_tests.rs"]
mod tests;
