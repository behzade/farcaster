use std::{
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use farcaster_projects::{AppliedTrust, StartupTrust, TrustChoice};
use farcaster_sessions::{LoadedHistory, SessionSummary, SessionTarget, SessionTransfer};

use super::{
    antigravity::AntigravityAdapter, claude::ClaudeAdapter, codex::CodexAdapter,
    cursor::CursorAdapter, main_session, opencode::OpenCodeAdapter, pi::PiAdapter,
    queued_session::SteeringBoundary,
};
use crate::{
    AgentLaunchConfig, Backend, ConfigurationCatalog, DiscoveredHistory, DiscoveredSession,
    SessionLaunch, SessionStart, SessionTransport, WorkerSessionFactory,
    contract::AgentBackendDescriptor,
};

/// Distinguish an explicit refusal (including startup failure) from losing
/// the reply after a destructive request may already have reached the backend.
#[derive(Debug)]
pub(super) enum RequestError {
    Refused(String),
    Unconfirmed(String),
}

// Startup and validation errors precede dispatch. Once a write begins, map
// transport errors to Unconfirmed until the server gives a definitive answer.
impl From<String> for RequestError {
    fn from(message: String) -> Self {
        Self::Refused(message)
    }
}

impl RequestError {
    pub(super) fn http(status: u16, message: String) -> Self {
        if (400..500).contains(&status) && status != 408 {
            Self::Refused(message)
        } else {
            Self::Unconfirmed(message)
        }
    }

    pub(super) fn into_message(self) -> String {
        match self {
            Self::Refused(message) | Self::Unconfirmed(message) => message,
        }
    }

    fn for_target(self, target: &SessionTarget) -> crate::SessionChangeError {
        match self {
            Self::Refused(message) => message.into(),
            Self::Unconfirmed(message) => crate::SessionChangeError {
                message,
                unconfirmed: vec![target.clone()],
            },
        }
    }
}

pub(super) static STANDARD_SERVICE_TIER: LazyLock<[String; 1]> =
    LazyLock::new(|| ["standard".to_owned()]);

#[cfg(test)]
#[path = "backend_tests.rs"]
mod tests;

pub(super) type DeleteProgress<'a> =
    dyn FnMut(&[SessionTarget], &[(PathBuf, String)]) -> Result<(), String> + 'a;

pub(super) trait BackendAdapter: Sync {
    fn cli_command_hint(&self, _name: &str) -> Option<&'static str> {
        None
    }
    fn account_capabilities(&self) -> crate::accounts::AccountCapabilities {
        crate::accounts::AccountCapabilities::default()
    }
    fn read_accounts(
        &self,
        _config: &AgentLaunchConfig,
        _project: &Path,
    ) -> Result<crate::accounts::AccountDiscovery, String> {
        Err("This adapter does not support account discovery".into())
    }
    fn logout_account(
        &self,
        _config: &AgentLaunchConfig,
        _source: &crate::accounts::AccountSource,
        _identity: &crate::accounts::AccountIdentity,
        _project: &Path,
    ) -> Result<(), String> {
        Err("This adapter does not support sign-out".into())
    }
    fn historical_worker_status(
        &self,
        _path: &Path,
        _profile: Option<&crate::HarnessProfile>,
    ) -> Option<crate::WorkerStatus> {
        None
    }
    fn fork_source(
        &self,
        _path: &Path,
        _profile: Option<&crate::HarnessProfile>,
    ) -> Option<String> {
        None
    }
    fn sign_in_required(&self, _config: &AgentLaunchConfig) -> bool {
        false
    }
    fn sign_in_methods(&self) -> &'static [(&'static str, &'static str)] {
        &[("default", "Sign in")]
    }
    fn terminal_sign_in(
        &self,
        _config: &AgentLaunchConfig,
        _project: &Path,
        _method: &str,
    ) -> Result<Option<std::process::Command>, String> {
        Ok(None)
    }
    fn supports_sign_in(&self) -> bool {
        false
    }
    fn sign_in(
        &self,
        _config: &AgentLaunchConfig,
        _project: &Path,
        _method: &str,
        _cancelled: &std::sync::atomic::AtomicBool,
        _on_url: &dyn Fn(String),
    ) -> Result<(), String> {
        Err(format!(
            "{} does not provide browser sign-in",
            self.descriptor().name
        ))
    }
    fn descriptor(&self) -> AgentBackendDescriptor;
    fn launch_configuration(&self, config: &AgentLaunchConfig) -> AgentLaunchConfig;
    fn worker_factory(&self, config: AgentLaunchConfig) -> Arc<dyn WorkerSessionFactory>;
    fn profile_data_environment_key(&self) -> Option<&'static str> {
        None
    }
    fn catalog_is_complete(&self, catalog: &ConfigurationCatalog) -> bool {
        !catalog.models.is_empty()
    }
    fn configuration_catalog(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<ConfigurationCatalog, String>;
    fn invocation_commands(
        &self,
        _config: &AgentLaunchConfig,
        _project: &Path,
    ) -> Result<Vec<crate::extensions::SlashCommand>, String> {
        Ok(Vec::new())
    }
    fn supports_inline_skills(&self) -> bool {
        false
    }
    fn spawn(
        &self,
        config: &AgentLaunchConfig,
        launch: SessionLaunch,
    ) -> Result<Box<dyn SessionTransport>, String>;
    fn steering_boundary(&self, _config: &crate::AgentLaunchConfig) -> SteeringBoundary;
    fn supports_auto_title_generation(&self) -> bool {
        false
    }
    fn title_model(
        &self,
        _catalog: &ConfigurationCatalog,
        _active_model: Option<&crate::extensions::Model>,
    ) -> Option<crate::extensions::Model> {
        None
    }
    fn generate_title(
        &self,
        _config: &AgentLaunchConfig,
        _project: &Path,
        _first_prompt: &str,
        _selection: Option<&crate::extensions::Model>,
        _effort: Option<String>,
    ) -> Result<String, String> {
        Err(format!(
            "{} does not expose ephemeral inference",
            self.descriptor().id
        ))
    }
    fn access_modes(
        &self,
        model: Option<&crate::extensions::Model>,
        _sandbox_adapter: Option<&str>,
    ) -> Vec<crate::HarnessAccessMode> {
        let configuration = self.descriptor().capabilities.configuration;
        let declared = model.and_then(|model| model.access_modes.as_deref());
        configuration
            .access_modes
            .iter()
            .copied()
            .filter(|mode| {
                declared.map_or(
                    !configuration.model_required_access_modes.contains(mode),
                    |modes| modes.contains(mode),
                )
            })
            .collect()
    }
    fn delegated_worker_access_mode(
        &self,
        mode: crate::HarnessAccessMode,
    ) -> crate::HarnessAccessMode {
        mode
    }
    fn worker_access_modes(
        &self,
        model: Option<&crate::extensions::Model>,
        sandbox_adapter: Option<&str>,
    ) -> Vec<crate::HarnessAccessMode> {
        self.access_modes(model, sandbox_adapter)
    }
    fn supports_sandbox_discovery(&self) -> bool {
        false
    }
    fn annotate_history_message(&self, _message: &mut serde_json::Value) {}
    fn restore_stored_tool_call(&self, _call: &mut serde_json::Value) {}
    fn trust_description(&self) -> Option<&'static str> {
        None
    }
    fn project_trust(&self, _project: &Path) -> Result<StartupTrust, String> {
        Ok(StartupTrust::Ready)
    }
    fn apply_project_trust(
        &self,
        _project: &Path,
        _choice: TrustChoice,
    ) -> Result<AppliedTrust, String> {
        Err(format!(
            "{} manages its own project trust",
            self.descriptor().id
        ))
    }
    fn saved_project_trust(&self, _project: &Path) -> Result<Option<(PathBuf, bool)>, String> {
        Ok(None)
    }
    fn project_trust_snapshot(&self, project: &Path) -> Result<Option<(PathBuf, bool)>, String> {
        self.saved_project_trust(project)
    }

    fn rename_session(
        &self,
        _config: &AgentLaunchConfig,
        _project: &Path,
        _session: &Path,
        _id: &str,
        _name: &str,
    ) -> Result<(), String> {
        Err(format!(
            "unsupported session harness: {}",
            self.descriptor().id
        ))
    }
    fn discover(&self, _root: &Path, _query: &str) -> Result<Vec<DiscoveredSession>, String> {
        Err(format!(
            "unsupported session harness: {}",
            self.descriptor().id
        ))
    }
    fn discover_sessions(
        &self,
        root: Option<&Path>,
        query: &str,
    ) -> Result<Vec<SessionSummary>, String> {
        let root = root.ok_or_else(|| "session locator root is unavailable".to_owned())?;
        self.discover(root, query).map(|sessions| {
            sessions
                .into_iter()
                .map(super::session_storage::import_session)
                .collect()
        })
    }
    fn discover_sessions_for_profile(
        &self,
        _config: &AgentLaunchConfig,
        root: Option<&Path>,
        query: &str,
    ) -> Result<Vec<SessionSummary>, String> {
        self.discover_sessions(root, query)
    }
    fn external_history(&self, _path: &Path, _project: &Path) -> Result<DiscoveredHistory, String> {
        Err(format!(
            "unsupported session harness: {}",
            self.descriptor().id
        ))
    }
    fn load_history(&self, path: &Path, project: &Path) -> Result<LoadedHistory, String> {
        let history = self.external_history(path, project)?;
        Ok(LoadedHistory {
            messages: history.messages,
            model: history.model,
            thinking_level: history.thinking_level,
            pending_question: None,
            prompt_deliveries: history.prompt_deliveries,
        })
    }
    fn supports_history_warming(&self) -> bool {
        false
    }
    fn local_history_revision(
        &self,
        _config: &AgentLaunchConfig,
        _path: &Path,
        _project: &Path,
    ) -> Option<serde_json::Value> {
        None
    }
    fn load_history_for_import(
        &self,
        config: &AgentLaunchConfig,
        path: &Path,
        project: &Path,
        preview: Option<&mut dyn FnMut(crate::HistoryPage)>,
    ) -> Result<(LoadedHistory, Option<serde_json::Value>), String> {
        let before = self.local_history_revision(config, path, project);
        let history = match preview {
            Some(preview) => self.load_history_with_preview(config, path, project, preview)?,
            None => self.load_history_for_profile(config, path, project)?,
        };
        let revision = before.filter(|stamp| {
            self.local_history_revision(config, path, project).as_ref() == Some(stamp)
        });
        Ok((history, revision))
    }
    fn load_history_for_profile(
        &self,
        _config: &AgentLaunchConfig,
        path: &Path,
        project: &Path,
    ) -> Result<LoadedHistory, String> {
        self.load_history(path, project)
    }
    fn load_history_with_preview(
        &self,
        config: &AgentLaunchConfig,
        path: &Path,
        project: &Path,
        _preview: &mut dyn FnMut(crate::HistoryPage),
    ) -> Result<LoadedHistory, String> {
        self.load_history_for_profile(config, path, project)
    }
    fn move_family_with_config(
        &self,
        _config: &AgentLaunchConfig,
        _family: &[SessionSummary],
        _project: &Path,
    ) -> Result<SessionTransfer, crate::SessionChangeError> {
        Err(format!("unsupported session move harness: {}", self.descriptor().id).into())
    }
    fn validate_family_id(&self, _id: &str) -> Result<(), String> {
        Ok(())
    }
    fn validate_family_profile(
        &self,
        _config: &AgentLaunchConfig,
        _destination: Option<&Path>,
    ) -> Result<(), String> {
        Ok(())
    }
    fn delete_family_with_config(
        &self,
        config: &AgentLaunchConfig,
        targets: &[SessionTarget],
        deleted: &mut DeleteProgress<'_>,
    ) -> Result<(), crate::SessionChangeError> {
        for target in targets.iter().rev() {
            self.delete_session_with_config(config, &target.id, &target.path)
                .map_err(|error| error.for_target(target))?;
            deleted(std::slice::from_ref(target), &[])?;
        }
        Ok(())
    }
    fn delete_session(&self, _id: &str, _path: &Path) -> Result<(), String> {
        Err(format!(
            "Session deletion is not supported for {}",
            self.descriptor().id
        ))
    }
    fn delete_session_with_config(
        &self,
        _config: &AgentLaunchConfig,
        id: &str,
        path: &Path,
    ) -> Result<(), RequestError> {
        self.delete_session(id, path)
            .map_err(RequestError::Unconfirmed)
    }
    fn inspect_session_store_migration(
        &self,
        _config: &AgentLaunchConfig,
    ) -> Result<Option<super::session_storage::SessionStoreMigrationPreview>, String> {
        Ok(None)
    }
    fn run_session_store_migration(
        &self,
        _config: &AgentLaunchConfig,
    ) -> Result<super::session_storage::SessionStoreMigrationReport, String> {
        Err(format!(
            "{} does not have a session store migration",
            self.descriptor().name
        ))
    }
    fn is_legacy_locator(&self, _path: &Path, _id: &str) -> bool {
        false
    }
    fn validate_locator(&self, path: &Path) -> Result<String, String> {
        let backend = self.descriptor().id;
        main_session::external_session_locator(backend, path)
            .ok_or_else(|| format!("session locator does not belong to {backend}"))
    }
    fn validate_launch_locator(&self, launch: &SessionLaunch) -> Result<(), String> {
        if let SessionStart::Resume(path) | SessionStart::Fork(path) = &launch.start {
            self.validate_locator(path)?;
        }
        Ok(())
    }
}

pub(super) fn for_backend(backend: Backend) -> &'static dyn BackendAdapter {
    static PI: PiAdapter = PiAdapter;
    static CODEX: CodexAdapter = CodexAdapter;
    static CURSOR: CursorAdapter = CursorAdapter;
    static OPENCODE: OpenCodeAdapter = OpenCodeAdapter;
    static CLAUDE: ClaudeAdapter = ClaudeAdapter;
    static ANTIGRAVITY: AntigravityAdapter = AntigravityAdapter;
    match backend {
        Backend::Pi => &PI,
        Backend::Codex => &CODEX,
        Backend::Cursor => &CURSOR,
        Backend::OpenCode => &OPENCODE,
        Backend::Claude => &CLAUDE,
        Backend::Antigravity => &ANTIGRAVITY,
    }
}

pub(super) fn program(config: &AgentLaunchConfig, path: PathBuf) -> AgentLaunchConfig {
    let mut config = config.clone();
    config.program = path;
    config
}

pub(super) fn worker_transport(
    config: &AgentLaunchConfig,
    launch: &SessionLaunch,
    worker: Box<dyn crate::WorkerSession>,
    locator: String,
    metadata: main_session::MainSessionMetadata,
    history: Option<DiscoveredHistory>,
) -> Result<Box<dyn SessionTransport>, String> {
    let locator_root = config.locator_root();
    let root = locator_root
        .as_deref()
        .ok_or_else(|| "agent session locator root is not configured".to_owned())?;
    main_session::WorkerSessionTransport::new(
        root,
        launch.harness,
        locator,
        worker,
        metadata,
        history,
    )
    .map(|transport| Box::new(transport) as _)
}

pub(super) fn launch_history(
    launch: &SessionLaunch,
    load: impl FnOnce(&Path) -> Result<DiscoveredHistory, String>,
) -> Result<Option<DiscoveredHistory>, String> {
    match &launch.start {
        SessionStart::New(_) => Ok(None),
        SessionStart::Resume(path) | SessionStart::Fork(path) => load(path).map(Some),
    }
}
