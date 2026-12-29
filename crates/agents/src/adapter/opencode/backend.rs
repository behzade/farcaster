use super::super::{
    backend::{BackendAdapter, RequestError, launch_history, program, worker_transport},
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

pub(in crate::adapter) struct OpenCodeAdapter;

impl BackendAdapter for OpenCodeAdapter {
    fn account_capabilities(&self) -> crate::accounts::AccountCapabilities {
        crate::accounts::AccountCapabilities {
            discover: true,
            ..Default::default()
        }
    }
    fn read_accounts(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<crate::accounts::AccountDiscovery, String> {
        super::accounts::read(config, project)
    }
    fn historical_worker_status(
        &self,
        path: &Path,
        profile: Option<&crate::HarnessProfile>,
    ) -> Option<crate::WorkerStatus> {
        if profile.is_some() {
            return None;
        }
        let id = super::super::main_session::external_session_locator(Backend::OpenCode, path)?;
        let database = std::env::var_os("OPENCODE_DB")
            .map(PathBuf::from)
            .or_else(|| {
                let root = std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("HOME")
                            .map(|home| PathBuf::from(home).join(".local/share"))
                    })?;
                Some(root.join("opencode/opencode.db"))
            })?;
        let db = rusqlite::Connection::open_with_flags(
            database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .ok()?;
        let outcome: String = db
            .query_row(
                "SELECT idle_outcome FROM session_v2
                 WHERE id=?1 AND time_idle >= COALESCE(time_busy,0)",
                [id],
                |row| row.get(0),
            )
            .ok()?;
        match outcome.as_str() {
            "succeeded" => Some(crate::WorkerStatus::Idle),
            "failed" => Some(crate::WorkerStatus::Failed),
            "interrupted" => Some(crate::WorkerStatus::Stopped),
            _ => None,
        }
    }
    fn descriptor(&self) -> AgentBackendDescriptor {
        super::descriptor()
    }
    fn launch_configuration(&self, config: &AgentLaunchConfig) -> AgentLaunchConfig {
        program(config, super::program())
    }
    fn worker_factory(&self, config: AgentLaunchConfig) -> Arc<dyn WorkerSessionFactory> {
        let mut command = self.launch_configuration(&config);
        command.access_mode = crate::HarnessAccessMode::Sandboxed;
        Arc::new(super::OpenCodeWorkerFactory::new(command))
    }
    fn configuration_catalog(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<ConfigurationCatalog, String> {
        let command = super::super::configuration_launch(config, Backend::OpenCode)?;
        super::load_configuration(&command, project)
    }
    fn steering_boundary(&self, _config: &crate::AgentLaunchConfig) -> SteeringBoundary {
        SteeringBoundary::Held
    }
    fn spawn(
        &self,
        config: &AgentLaunchConfig,
        launch: SessionLaunch,
    ) -> Result<Box<dyn SessionTransport>, String> {
        let history = launch_history(&launch, super::load_history)?;
        let command = self.launch_configuration(config);
        let (worker, locator, metadata) = super::spawn_main(&command, &launch)?;
        worker_transport(config, &launch, worker, locator, metadata, history)
    }
    fn rename_session(
        &self,
        config: &AgentLaunchConfig,
        _project: &Path,
        _session: &Path,
        id: &str,
        name: &str,
    ) -> Result<(), String> {
        super::catalog::with_profile_server(config, |server| {
            server.client().rename_session(id, name)
        })
    }
    fn discover(&self, root: &Path, query: &str) -> Result<Vec<DiscoveredSession>, String> {
        super::discover(root, query)
    }
    fn external_history(&self, path: &Path, _project: &Path) -> Result<DiscoveredHistory, String> {
        super::load_history(path)
    }
    fn move_family_with_config(
        &self,
        config: &AgentLaunchConfig,
        family: &[SessionSummary],
        project: &Path,
    ) -> Result<SessionTransfer, crate::SessionChangeError> {
        super::move_family(config, family, project)
    }
    fn delete_session_with_config(
        &self,
        config: &AgentLaunchConfig,
        id: &str,
        _path: &Path,
    ) -> Result<(), RequestError> {
        super::catalog::change_with_profile_server(config, |server| {
            server.client().delete_session_checked(id)
        })
    }
    fn delete_session(&self, id: &str, _path: &Path) -> Result<(), String> {
        super::delete_session(id)
    }
}
