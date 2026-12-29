use super::super::{
    backend::BackendAdapter,
    history_cache::{FileStamp, HistoryCache},
    queued_session::SteeringBoundary,
};
use crate::{
    AgentLaunchConfig, ConfigurationCatalog, SessionLaunch, SessionTransport, WorkerSessionFactory,
    contract::AgentBackendDescriptor,
};
use farcaster_projects::{AppliedTrust, StartupTrust, TrustChoice};
use farcaster_sessions::{LoadedHistory, SessionSummary, SessionTransfer, TransferMember};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(in crate::adapter) struct PiAdapter;

static HISTORY: HistoryCache<PathBuf, FileStamp, LoadedHistory> = HistoryCache::new();

impl BackendAdapter for PiAdapter {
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
    fn descriptor(&self) -> AgentBackendDescriptor {
        super::descriptor()
    }
    fn launch_configuration(&self, config: &AgentLaunchConfig) -> AgentLaunchConfig {
        super::launch_configuration(config)
    }
    fn worker_factory(&self, config: AgentLaunchConfig) -> Arc<dyn WorkerSessionFactory> {
        Arc::new(super::PiWorkerFactory::new(config))
    }
    fn configuration_catalog(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<ConfigurationCatalog, String> {
        load_configuration(config, project)
    }
    fn invocation_commands(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
    ) -> Result<Vec<crate::extensions::SlashCommand>, String> {
        super::PiRpcProcess::spawn_catalog(config, project).map(|(_, commands)| commands)
    }
    fn steering_boundary(&self, _config: &crate::AgentLaunchConfig) -> SteeringBoundary {
        SteeringBoundary::Held
    }
    fn supports_auto_title_generation(&self) -> bool {
        true
    }
    fn title_model(
        &self,
        catalog: &ConfigurationCatalog,
        active_model: Option<&crate::extensions::Model>,
    ) -> Option<crate::extensions::Model> {
        let preferences: &[&str] = match active_model.map(|model| model.provider.as_str()) {
            Some("openai-codex" | "openai") => &["gpt-5.6-luna", "luna", "nano", "mini"],
            Some("anthropic") => &["haiku"],
            Some("google") => &["flash-lite", "flash"],
            Some(_) => &["nano", "mini", "small", "lite", "flash"],
            None => &[],
        };
        super::super::auxiliary::select_title_model(
            catalog,
            active_model,
            "FARCASTER_PI_TITLE_MODEL",
            preferences,
            true,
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
        super::super::auxiliary::generate_pi_title(
            &super::launch_configuration(config),
            project,
            first_prompt,
            selection,
            effort.as_deref(),
        )
    }
    fn access_modes(
        &self,
        _model: Option<&crate::extensions::Model>,
        sandbox_adapter: Option<&str>,
    ) -> Vec<crate::HarnessAccessMode> {
        super::sandbox::access_modes(sandbox_adapter).to_vec()
    }
    fn delegated_worker_access_mode(
        &self,
        mode: crate::HarnessAccessMode,
    ) -> crate::HarnessAccessMode {
        match mode {
            crate::HarnessAccessMode::Sandboxed => crate::HarnessAccessMode::Auto,
            mode => mode,
        }
    }
    fn worker_access_modes(
        &self,
        model: Option<&crate::extensions::Model>,
        sandbox_adapter: Option<&str>,
    ) -> Vec<crate::HarnessAccessMode> {
        if sandbox_adapter.is_none() {
            return Vec::new();
        }
        self.access_modes(model, sandbox_adapter)
    }
    fn supports_sandbox_discovery(&self) -> bool {
        true
    }
    fn annotate_history_message(&self, message: &mut serde_json::Value) {
        super::annotate_history_message(message);
    }
    fn trust_description(&self) -> Option<&'static str> {
        Some(
            "Trusting allows Pi to load project settings and resources, install missing project packages, and execute project extensions.",
        )
    }
    fn project_trust(&self, project: &Path) -> Result<StartupTrust, String> {
        super::trust::startup_trust(project)
    }
    fn apply_project_trust(
        &self,
        project: &Path,
        choice: TrustChoice,
    ) -> Result<AppliedTrust, String> {
        super::trust::apply(project, choice)
    }
    fn saved_project_trust(&self, project: &Path) -> Result<Option<(PathBuf, bool)>, String> {
        super::trust::saved_decision(project)
    }
    fn spawn(
        &self,
        config: &AgentLaunchConfig,
        launch: SessionLaunch,
    ) -> Result<Box<dyn SessionTransport>, String> {
        let process =
            super::PiRpcProcess::spawn_main(config, launch, crate::core::CallerRegistry::shared())?;
        Ok(Box::new(process))
    }
    fn rename_session(
        &self,
        config: &AgentLaunchConfig,
        project: &Path,
        session: &Path,
        _id: &str,
        name: &str,
    ) -> Result<(), String> {
        super::PiRpcProcess::rename_session(config, project, session, name)
    }
    fn local_history_revision(
        &self,
        _config: &AgentLaunchConfig,
        path: &Path,
        _project: &Path,
    ) -> Option<serde_json::Value> {
        FileStamp::local_revision(path)
    }

    fn supports_history_warming(&self) -> bool {
        true
    }

    fn load_history(&self, path: &Path, _project: &Path) -> Result<LoadedHistory, String> {
        cached_history(path, None)
    }
    fn load_history_with_preview(
        &self,
        _config: &AgentLaunchConfig,
        path: &Path,
        _project: &Path,
        preview: &mut dyn FnMut(crate::HistoryPage),
    ) -> Result<LoadedHistory, String> {
        cached_history(path, Some(preview))
    }
    fn discover_sessions(
        &self,
        _root: Option<&Path>,
        query: &str,
    ) -> Result<Vec<SessionSummary>, String> {
        super::session_files::discover(query).map(|result| result.sessions)
    }
    fn historical_worker_status(
        &self,
        path: &Path,
        _profile: Option<&crate::HarnessProfile>,
    ) -> Option<crate::WorkerStatus> {
        super::session_files::worker_status(path)
    }
    fn fork_source(&self, path: &Path, _profile: Option<&crate::HarnessProfile>) -> Option<String> {
        super::session_files::fork_source(path)
    }
    fn move_family(
        &self,
        family: &[SessionSummary],
        project: &Path,
    ) -> Result<SessionTransfer, String> {
        let member_ids: std::collections::HashSet<&str> =
            family.iter().map(|session| session.id.as_str()).collect();
        let roots: Vec<&SessionSummary> = family
            .iter()
            .filter(|session| {
                session
                    .parent_session
                    .as_deref()
                    .is_none_or(|parent| !member_ids.contains(parent))
            })
            .collect();
        if roots.len() == 1 && roots[0].path == family[0].path && family[0].parent_session.is_none()
        {
            let root = &family[0];
            let members = family
                .iter()
                .map(|session| TransferMember {
                    path: session.path.clone(),
                    id: session.id.clone(),
                    parent_id: session.parent_session.clone(),
                })
                .collect::<Vec<_>>();
            return super::transfer::move_to_project(&members, &root.id, project, &root.path);
        }
        let mut children_by_parent: std::collections::HashMap<&str, Vec<&SessionSummary>> =
            std::collections::HashMap::new();
        for session in family {
            if let Some(parent) = session.parent_session.as_deref()
                && member_ids.contains(parent)
            {
                children_by_parent.entry(parent).or_default().push(session);
            }
        }
        let mut paths = std::collections::HashMap::new();
        let mut ids = std::collections::HashMap::new();
        for subtree_root in roots {
            let mut members = Vec::new();
            let mut queue = std::collections::VecDeque::from([subtree_root]);
            while let Some(current) = queue.pop_front() {
                let parent_id = (current.id != subtree_root.id)
                    .then(|| current.parent_session.clone())
                    .flatten();
                members.push(TransferMember {
                    path: current.path.clone(),
                    id: current.id.clone(),
                    parent_id,
                });
                if let Some(children) = children_by_parent.get(current.id.as_str()) {
                    queue.extend(children.iter().copied());
                }
            }
            let moved = super::transfer::move_to_project(
                &members,
                &subtree_root.id,
                project,
                &subtree_root.path,
            )?;
            paths.extend(moved.paths);
            ids.extend(moved.ids);
        }
        let root = paths
            .get(&family[0].path)
            .cloned()
            .unwrap_or_else(|| family[0].path.clone());
        Ok(SessionTransfer { root, paths, ids })
    }
    fn validate_locator(&self, path: &Path) -> Result<Option<String>, String> {
        super::session_files::validate_session_file(path).map(|_| None)
    }
    fn validate_launch_locator(&self, _launch: &SessionLaunch) -> Result<(), String> {
        Ok(())
    }
    fn delete_session(&self, _id: &str, path: &Path) -> Result<Option<PathBuf>, String> {
        Ok(Some(path.to_owned()))
    }
}

fn cached_history(
    path: &Path,
    preview: Option<&mut dyn FnMut(crate::HistoryPage)>,
) -> Result<LoadedHistory, String> {
    HISTORY.load_with_preview(
        path.to_path_buf(),
        || FileStamp::read(path),
        preview,
        |publish| super::session_files::load_history_with_preview(path, publish),
    )
}

fn load_configuration(
    config: &AgentLaunchConfig,
    project: &Path,
) -> Result<ConfigurationCatalog, String> {
    use crate::SessionTransport as _;

    let (mut process, _) = super::PiRpcProcess::spawn_catalog(config, project)?;
    process.send(crate::SessionCommand::LoadState)?;
    process.send(crate::SessionCommand::ListModels)?;
    process.send(crate::SessionCommand::ListReasoningLevels)?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut catalog = ConfigurationCatalog::default();
    let mut models_loaded = false;
    let mut efforts_loaded = false;
    while std::time::Instant::now() < deadline && !(models_loaded && efforts_loaded) {
        match process.poll() {
            Some(crate::SessionEvent::Response(response)) => {
                if matches!(&response.result, Err(e) if e.operation == crate::SessionOperation::LoadState)
                {
                    continue;
                }
                match response.result.map_err(|error| error.to_string())? {
                    crate::SessionResponsePayload::LoadState(state) => {
                        let effort = state.thinking_level;
                        catalog.default_model = state.model.map(|m| crate::CatalogDefault {
                            provider: m.provider,
                            model: m.id,
                            effort,
                        });
                    }
                    crate::SessionResponsePayload::ListModels(models) => {
                        catalog.models = models;
                        models_loaded = true;
                    }
                    crate::SessionResponsePayload::ListReasoningLevels(levels) => {
                        catalog.efforts = levels;
                        efforts_loaded = true;
                    }
                    _ => {}
                }
            }
            Some(crate::SessionEvent::Failure(error)) => return Err(error),
            Some(_) => {}
            None => std::thread::sleep(std::time::Duration::from_millis(5)),
        }
    }
    let sandbox_adapter = process.sandbox_adapter().map(str::to_owned);
    let _ = process.close();
    if models_loaded && efforts_loaded {
        catalog.sandbox_adapter = sandbox_adapter;
        Ok(catalog)
    } else {
        Err("timed out loading Pi configuration catalog".into())
    }
}
