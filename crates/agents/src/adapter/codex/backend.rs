use super::super::{
    backend::{BackendAdapter, DeleteError, launch_history, program, worker_transport},
    queued_session::SteeringBoundary,
};
use crate::{
    AgentLaunchConfig, Backend, ConfigurationCatalog, DiscoveredHistory, DiscoveredSession,
    SessionLaunch, SessionTransport, WorkerSessionFactory, contract::AgentBackendDescriptor,
};
use farcaster_sessions::{SessionSummary, SessionTransfer};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(in crate::adapter) struct CodexAdapter;

impl BackendAdapter for CodexAdapter {
    fn restore_stored_tool_call(&self, call: &mut serde_json::Value) {
        super::tool::restore_file_call(call);
    }

    fn account_capabilities(&self) -> crate::accounts::AccountCapabilities {
        super::accounts::capabilities()
    }
    fn read_accounts(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<crate::accounts::AccountDiscovery, String> {
        super::accounts::read(config, project)
    }
    fn logout_account(
        &self,
        config: &AgentLaunchConfig,
        source: &crate::accounts::AccountSource,
        identity: &crate::accounts::AccountIdentity,
        project: &Path,
    ) -> Result<(), String> {
        super::accounts::logout(config, source, identity, project)
    }
    fn historical_worker_status(
        &self,
        path: &Path,
        profile: Option<&crate::HarnessProfile>,
    ) -> Option<crate::WorkerStatus> {
        let id = super::super::main_session::external_session_locator(Backend::Codex, path)?;
        let home = match profile {
            Some(profile) => profile.data_directory.clone()?,
            None => std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".codex"))
                })?,
        };
        let db = std::env::var_os("CODEX_SQLITE_HOME")
            .map(PathBuf::from)
            .unwrap_or(home);
        let db = rusqlite::Connection::open_with_flags(
            db.join("thread_history_1.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .ok()?;
        let status: String = db
            .query_row(
                "SELECT status FROM thread_turns WHERE thread_id=?1
                 ORDER BY rollout_ordinal DESC LIMIT 1",
                [id],
                |row| row.get(0),
            )
            .ok()?;
        match status.as_str() {
            "completed" => Some(crate::WorkerStatus::Idle),
            "failed" => Some(crate::WorkerStatus::Failed),
            "interrupted" => Some(crate::WorkerStatus::Stopped),
            _ => None,
        }
    }
    fn fork_source(&self, path: &Path, profile: Option<&crate::HarnessProfile>) -> Option<String> {
        let directory = match profile {
            Some(profile) => Some(profile.data_directory.as_deref()?),
            None => None,
        };
        super::fork_source::read(path, directory)
    }
    fn descriptor(&self) -> AgentBackendDescriptor {
        super::descriptor()
    }
    fn profile_data_environment_key(&self) -> Option<&'static str> {
        Some("CODEX_HOME")
    }
    fn launch_configuration(&self, config: &AgentLaunchConfig) -> AgentLaunchConfig {
        program(config, codex_program())
    }
    fn worker_factory(&self, config: AgentLaunchConfig) -> Arc<dyn WorkerSessionFactory> {
        Arc::new(super::CodexWorkerFactory::new(
            self.launch_configuration(&config),
        ))
    }
    fn configuration_catalog(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<ConfigurationCatalog, String> {
        let command = super::super::configuration_launch(config, Backend::Codex)?;
        super::load_configuration(&command, project).and_then(super::super::configuration_catalog)
    }
    fn invocation_commands(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<Vec<crate::extensions::SlashCommand>, String> {
        let command = super::super::configuration_launch(config, Backend::Codex)?;
        super::worker::with_catalog_connection(&command, project, |connection| {
            Ok(super::skills::Skills::try_load(connection, project)?
                .slash_commands()
                .collect())
        })
    }
    fn supports_inline_skills(&self) -> bool {
        true
    }
    fn steering_boundary(&self, _config: &crate::AgentLaunchConfig) -> SteeringBoundary {
        SteeringBoundary::Native
    }
    fn supports_auto_title_generation(&self) -> bool {
        true
    }
    fn title_model(
        &self,
        catalog: &ConfigurationCatalog,
        active_model: Option<&crate::extensions::Model>,
    ) -> Option<crate::extensions::Model> {
        super::super::auxiliary::select_title_model(
            catalog,
            active_model,
            "FARCASTER_CODEX_TITLE_MODEL",
            &["gpt-5.6-luna", "luna", "nano", "mini"],
            false,
        )
    }
    fn generate_title(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
        first_prompt: &str,
        selection: Option<&crate::extensions::Model>,
        effort: Option<String>,
    ) -> Result<String, String> {
        super::super::auxiliary::generate_worker_title(
            config,
            Backend::Codex,
            project,
            first_prompt,
            selection,
            effort,
        )
    }
    fn spawn(
        &self,
        config: &AgentLaunchConfig,
        launch: SessionLaunch,
    ) -> Result<Box<dyn SessionTransport>, String> {
        let history = launch_history(&launch, |path| {
            super::catalog::load_history_with_config(config, path, &launch.project, None)
        })?;
        let command = self.launch_configuration(config);
        let (worker, locator, metadata) = super::spawn_main(&command, &launch, history.as_ref())?;
        worker_transport(config, &launch, worker, locator, metadata, history)
    }
    fn rename_session(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
        _session: &Path,
        id: &str,
        name: &str,
    ) -> Result<(), String> {
        super::catalog::rename_session_with_config(config, project, id, name)
    }
    fn discover(&self, root: &Path, query: &str) -> Result<Vec<DiscoveredSession>, String> {
        super::discover(root, query)
    }
    fn discover_sessions_for_profile(
        &self,
        config: &AgentLaunchConfig,
        root: Option<&Path>,
        query: &str,
    ) -> Result<Vec<SessionSummary>, String> {
        let root = root.ok_or("session locator root is unavailable")?;
        super::catalog::discover_with_config(config, root, query).map(|sessions| {
            sessions
                .into_iter()
                .map(super::super::session_storage::import_session)
                .collect()
        })
    }
    fn external_history(&self, path: &Path, _project: &Path) -> Result<DiscoveredHistory, String> {
        super::load_history(path)
    }
    fn local_history_revision(
        &self,
        config: &AgentLaunchConfig,
        path: &Path,
        project: &Path,
    ) -> Option<serde_json::Value> {
        super::catalog::local_history_revision(config, path, project)
    }
    fn load_history_for_import(
        &self,
        config: &AgentLaunchConfig,
        path: &Path,
        project: &Path,
        preview: Option<&mut dyn FnMut(crate::HistoryPage)>,
    ) -> Result<(farcaster_sessions::LoadedHistory, Option<serde_json::Value>), String> {
        let (history, revision) =
            super::catalog::load_history_for_import(config, path, project, preview)?;
        Ok((loaded_history(history), revision))
    }
    fn load_history_for_profile(
        &self,
        config: &AgentLaunchConfig,
        path: &Path,
        project: &Path,
    ) -> Result<farcaster_sessions::LoadedHistory, String> {
        super::catalog::load_history_with_config(config, path, project, None).map(loaded_history)
    }
    fn load_history_with_preview(
        &self,
        config: &AgentLaunchConfig,
        path: &Path,
        project: &Path,
        preview: &mut dyn FnMut(crate::HistoryPage),
    ) -> Result<farcaster_sessions::LoadedHistory, String> {
        super::catalog::load_history_with_config(config, path, project, Some(preview))
            .map(loaded_history)
    }
    fn move_family(
        &self,
        family: &[SessionSummary],
        project: &Path,
    ) -> Result<SessionTransfer, String> {
        super::move_family(family, project)
    }
    fn move_family_with_config(
        &self,
        config: &AgentLaunchConfig,
        family: &[SessionSummary],
        project: &Path,
    ) -> Result<SessionTransfer, crate::SessionChangeError> {
        super::transfer::move_family_with_config(config, family, project).map_err(Into::into)
    }
    fn delete_session(&self, id: &str, _path: &Path) -> Result<(), String> {
        super::delete_session(id)
    }
    fn delete_session_with_config(
        &self,
        config: &AgentLaunchConfig,
        id: &str,
        _path: &Path,
    ) -> Result<(), DeleteError> {
        super::catalog::delete_session_with_config(config, id)
    }
}

fn loaded_history(history: DiscoveredHistory) -> farcaster_sessions::LoadedHistory {
    farcaster_sessions::LoadedHistory {
        messages: history.messages,
        model: history.model,
        thinking_level: history.thinking_level,
        pending_question: None,
        prompt_deliveries: history.prompt_deliveries,
    }
}

fn codex_program() -> PathBuf {
    std::env::var_os("FARCASTER_CODEX_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| "codex".into())
}
