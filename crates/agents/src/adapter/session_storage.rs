use crate::Backend;
use std::path::{Path, PathBuf};

use farcaster_sessions::{LoadedHistory, SessionSummary, SessionTarget, SessionTransfer};

use super::{
    backend::{BackendAdapter, for_backend},
    pi,
};

pub(super) fn validate_session_locator(harness: Backend, path: &Path) -> Result<(), String> {
    validated_locator(harness, path).map(|_| ())
}

fn validated_locator(harness: Backend, path: &Path) -> Result<Option<String>, String> {
    for_backend(harness).validate_locator(path)
}

pub fn validate_session_target(target: &SessionTarget) -> Result<(), String> {
    if validated_locator(target.harness, &target.path)?.is_some_and(|id| id != target.id) {
        return Err(format!(
            "session locator does not match its {} identity",
            target.harness
        ));
    }
    Ok(())
}

pub fn supports_session_move(harness: Backend) -> bool {
    super::known_backend_descriptors()
        .into_iter()
        .any(|backend| {
            backend.id == harness
                && backend.capabilities.sessions.move_project
                    == crate::contract::CapabilitySupport::Available
        })
}

pub fn validate_session_move(family: &[SessionSummary]) -> Result<(), String> {
    let root = family.first().ok_or("session family is empty")?;
    let profile_id = crate::profile_id_from_locator(&root.path);
    if !supports_session_move(root.harness) {
        return Err(format!(
            "Moving {} sessions between projects is not supported",
            root.harness
        ));
    }
    for session in family {
        validate_session_target(&session.target())?;
        if session.harness != root.harness {
            return Err("Moving a session family across harnesses is not supported".into());
        }
        if crate::profile_id_from_locator(&session.path) != profile_id {
            return Err("Moving a session family across harness profiles is not supported".into());
        }
    }
    Ok(())
}

pub fn move_session_family(
    family: &[SessionSummary],
    target_project: &Path,
) -> Result<SessionTransfer, String> {
    move_session_family_with_config(&crate::AgentLaunchConfig::default(), family, target_project)
}

pub fn move_session_family_with_config(
    config: &crate::AgentLaunchConfig,
    family: &[SessionSummary],
    target_project: &Path,
) -> Result<SessionTransfer, String> {
    validate_session_move(family)?;
    let root = &family[0];
    let mut command = config.clone();
    command.profile_id = crate::profile_id_from_locator(&root.path);
    command.validate_profile_backend(root.harness)?;
    for_backend(root.harness).move_family_with_config(&command, family, target_project)
}

pub fn delete_session_family(targets: &[SessionTarget]) -> Result<Vec<(PathBuf, String)>, String> {
    delete_session_family_with_config(&crate::AgentLaunchConfig::default(), targets)
}

pub fn delete_session_family_with_config(
    config: &crate::AgentLaunchConfig,
    targets: &[SessionTarget],
) -> Result<Vec<(PathBuf, String)>, String> {
    if targets.is_empty() {
        return Err("session family is empty".into());
    }
    let mut command = config.clone();
    command.profile_id = crate::profile_id_from_locator(&targets[0].path);
    for target in targets {
        if crate::profile_id_from_locator(&target.path) != command.profile_id {
            return Err(
                "Deleting a session family across harness profiles is not supported".into(),
            );
        }
        command.validate_profile_backend(target.harness)?;
        validate_session_target(target)?;
        if for_backend(target.harness)
            .descriptor()
            .capabilities
            .sessions
            .delete
            != crate::contract::CapabilitySupport::Available
        {
            return Err(format!(
                "Session deletion is not supported for {}",
                target.harness
            ));
        }
    }
    let mut pi_paths = Vec::new();
    for target in targets.iter().rev() {
        if let Some(path) = for_backend(target.harness).delete_session_with_config(
            &command,
            &target.id,
            &target.path,
        )? {
            pi_paths.push(path);
        }
    }
    if pi_paths.is_empty() {
        Ok(Vec::new())
    } else {
        pi::deletion::delete_family(&pi_paths)
    }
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
