use super::super::{
    acp,
    backend::{BackendAdapter, RequestError, program, worker_transport},
    queued_session::SteeringBoundary,
};
use crate::{
    AgentLaunchConfig, ConfigurationCatalog, DiscoveredHistory, DiscoveredSession, SessionLaunch,
    SessionTransport, WorkerSessionFactory, contract::AgentBackendDescriptor,
};
use farcaster_sessions::{SessionSummary, SessionTransfer};
use std::{path::Path, sync::Arc};

pub(in crate::adapter) struct AntigravityAdapter;

impl BackendAdapter for AntigravityAdapter {
    fn cli_command_hint(&self, name: &str) -> Option<&'static str> {
        matches!(name, "usage" | "quota")
            .then_some("To view your quota, open the Antigravity CLI (agy) and enter /usage.")
    }
    fn terminal_sign_in(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
        method: &str,
    ) -> Result<Option<std::process::Command>, String> {
        if method != "terminal-login" {
            return Ok(None);
        }
        let mut command = self.launch_configuration(config).command(project)?;
        if !super::integrated_cli(&command) {
            return Err("Terminal sign-in requires the agy CLI".into());
        }
        command.args(["acp", "--login"]);
        Ok(Some(command))
    }
    fn supports_sign_in(&self) -> bool {
        true
    }
    fn sign_in_methods(&self) -> &'static [(&'static str, &'static str)] {
        super::auth::METHODS
    }
    fn sign_in(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
        method: &str,
        cancelled: &std::sync::atomic::AtomicBool,
        _: &dyn Fn(String),
    ) -> Result<(), String> {
        let command = self.launch_configuration(config).command(project)?;
        super::auth::request(command, Some(method), cancelled)
    }
    fn account_capabilities(&self) -> crate::accounts::AccountCapabilities {
        crate::accounts::AccountCapabilities {
            discover: true,
            identity: true,
            limits: true,
            login: true,
            logout: true,
            ..Default::default()
        }
    }
    fn read_accounts(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<crate::accounts::AccountDiscovery, String> {
        super::auth::read_accounts(config, &self.launch_configuration(config), project)
    }
    fn logout_account(
        &self,
        config: &AgentLaunchConfig,
        source: &crate::accounts::AccountSource,
        _: &crate::accounts::AccountIdentity,
        project: &Path,
    ) -> Result<(), String> {
        use crate::accounts::*;
        let command = self.launch_configuration(config).command(project)?;
        if super::account_source(config, &command, project).as_ref() != Some(source)
            || !super::auth::capabilities(&command).logout
        {
            return Err(
                "Antigravity credential source changed. Refresh accounts before signing out."
                    .into(),
            );
        }
        super::auth::request(command, None, &false.into())?;
        super::clear_cached_identity(source);
        publish_account_observation(
            AccountObservation {
                source: source.clone(),
                identity: None,
                auth: AccountAuthState::SignedOut,
                limits: Vec::new(),
                complete_limits: true,
                limits_failed: false,
                observed_at: account_now(),
                capabilities: self.account_capabilities(),
            },
            None,
        );
        Ok(())
    }
    fn descriptor(&self) -> AgentBackendDescriptor {
        super::descriptor()
    }
    fn launch_configuration(&self, config: &AgentLaunchConfig) -> AgentLaunchConfig {
        program(config, super::PROFILE.program())
    }
    fn worker_factory(&self, config: AgentLaunchConfig) -> Arc<dyn WorkerSessionFactory> {
        Arc::new(acp::AcpWorkerFactory::new(
            self.launch_configuration(&config),
            super::PROFILE.clone(),
        ))
    }
    fn configuration_catalog(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<ConfigurationCatalog, String> {
        let command = self.launch_configuration(config);
        let (mut metadata, _) = super::load_configuration_cleaned(&command, project)?;
        if let Some(identity) = metadata.account.take() {
            super::observe_account(config, &command.command(project)?, project, identity);
        }
        super::super::configuration_catalog(metadata)
    }
    fn steering_boundary(&self, config: &AgentLaunchConfig) -> SteeringBoundary {
        let path = config
            .selected_profile()
            .ok()
            .flatten()
            .map(|profile| profile.executable)
            .unwrap_or_else(|| super::PROFILE.program());
        if super::integrated_cli(&std::process::Command::new(path)) {
            SteeringBoundary::Native
        } else {
            SteeringBoundary::Unsupported
        }
    }
    fn spawn(
        &self,
        config: &AgentLaunchConfig,
        launch: SessionLaunch,
    ) -> Result<Box<dyn SessionTransport>, String> {
        let command = self.launch_configuration(config);
        let fork_history = match &launch.start {
            crate::SessionStart::Fork(path) => {
                Some(super::load_history(&command, path, &launch.project)?)
            }
            _ => None,
        };
        let (worker, locator, metadata, history) =
            acp::spawn_main(&command, &super::PROFILE, &launch)?;
        worker_transport(
            config,
            &launch,
            worker,
            locator,
            metadata,
            history.or(fork_history),
        )
    }
    fn discover(&self, root: &Path, query: &str) -> Result<Vec<DiscoveredSession>, String> {
        self.list(&Default::default(), root, query)
    }
    fn discover_sessions_for_profile(
        &self,
        config: &AgentLaunchConfig,
        root: Option<&Path>,
        query: &str,
    ) -> Result<Vec<farcaster_sessions::SessionSummary>, String> {
        Ok(self
            .list(
                config,
                root.ok_or("Session locator root is unavailable")?,
                query,
            )?
            .into_iter()
            .map(super::super::session_storage::import_session)
            .collect())
    }
    fn external_history(&self, path: &Path, project: &Path) -> Result<DiscoveredHistory, String> {
        super::load_history(
            &self.launch_configuration(&AgentLaunchConfig::default()),
            path,
            project,
        )
    }
    fn load_history_for_profile(
        &self,
        config: &AgentLaunchConfig,
        path: &Path,
        project: &Path,
    ) -> Result<farcaster_sessions::LoadedHistory, String> {
        let history = super::load_history(&self.launch_configuration(config), path, project)?;
        Ok(farcaster_sessions::LoadedHistory {
            messages: history.messages,
            model: history.model,
            thinking_level: history.thinking_level,
            pending_question: None,
            prompt_deliveries: history.prompt_deliveries,
        })
    }
    fn validate_family_id(&self, id: &str) -> Result<(), String> {
        super::transfer::validate_session_id(id)
    }
    fn validate_family_profile(
        &self,
        config: &AgentLaunchConfig,
        destination: Option<&Path>,
    ) -> Result<(), String> {
        let cwd = match destination {
            Some(project) => project.to_owned(),
            None => std::env::current_dir().map_err(|error| error.to_string())?,
        };
        let command = self.launch_configuration(config).command(&cwd)?;
        if !super::integrated_cli(&command) {
            return Err("Moving or deleting Antigravity sessions requires the agy CLI".into());
        }
        Ok(())
    }
    fn move_family_with_config(
        &self,
        config: &AgentLaunchConfig,
        family: &[SessionSummary],
        project: &Path,
    ) -> Result<SessionTransfer, crate::SessionChangeError> {
        super::transfer::move_family(&self.launch_configuration(config), family, project)
    }
    fn delete_session_with_config(
        &self,
        config: &AgentLaunchConfig,
        id: &str,
        _path: &Path,
    ) -> Result<(), RequestError> {
        super::transfer::delete_session(&self.launch_configuration(config), id)
    }
    fn inspect_session_store_migration(
        &self,
        config: &AgentLaunchConfig,
    ) -> Result<Option<super::super::session_storage::SessionStoreMigrationPreview>, String> {
        let project = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let command = self.launch_configuration(config).command(&project)?;
        super::migration::inspect(&command)
    }
    fn run_session_store_migration(
        &self,
        config: &AgentLaunchConfig,
    ) -> Result<super::super::session_storage::SessionStoreMigrationReport, String> {
        let project = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        let command = self.launch_configuration(config).command(&project)?;
        let report = super::migration::copy_sessions(&command)?;
        if report.copied_sessions > 0 {
            acp::catalog::invalidate_processes(crate::Backend::Antigravity);
        }
        Ok(report)
    }
}

impl AntigravityAdapter {
    fn list(
        &self,
        config: &AgentLaunchConfig,
        root: &Path,
        query: &str,
    ) -> Result<Vec<DiscoveredSession>, String> {
        let query = query.to_ascii_lowercase();
        Ok(acp::catalog::list_sessions_with_config(
            &super::PROFILE,
            &self.launch_configuration(config),
        )?
        .iter()
        .filter_map(|s| acp::catalog::listed_session(&super::PROFILE, root, &query, s))
        .collect())
    }
}
