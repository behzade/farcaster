use crate::{app::*, storage::ProjectLocation};

pub(in crate::app) struct ProjectState {
    pub(in crate::app) panel: super::panel::ProjectPanel,
    pub(in crate::app) catalog: super::catalog::ProjectCatalog,
    pub(in crate::app) launch: Option<(ProjectLocation, Vec<PathBuf>)>,
    pub(in crate::app) launch_task: Option<Task<()>>,
    pub(in crate::app) loading_defaults: std::collections::BTreeSet<PathBuf>,
    pub(in crate::app) saving_location: bool,
    pub(in crate::app) preparing: Option<String>,
    pub(in crate::app) first_send: Option<crate::app::composer::submissions::FirstSend>,
    pub(in crate::app) remote_ids: HashMap<PathBuf, [u8; 16]>,
    pub(in crate::app) defaults: HashMap<PathBuf, PathBuf>,
    // Checkouts share a name through their default path, including managed worktrees.
    pub(in crate::app) names: HashMap<PathBuf, String>,
    pub(in crate::app) path: PathBuf,
    pub(in crate::app) registered: Vec<PathBuf>,
    pub(in crate::app) excluded: Vec<PathBuf>,
    pub(in crate::app) repository: repository::RepositoryState,
    pub(in crate::app) navigation_trust: Option<Task<()>>,
    pub(in crate::app) trust_display: Option<String>,
    pub(in crate::app) trust_display_task: Option<Task<()>>,
    pub(in crate::app) trust_error: Option<String>,
    pub(in crate::app) trust_project: Option<PathBuf>,
    pub(in crate::app) trust_backend: Option<Backend>,
    pub(in crate::app) pending_trust_command: Option<RuntimeCommand>,
    pub(in crate::app) pending_trust_action: Option<super::trust::PendingTrustAction>,
}

impl ProjectState {
    pub(in crate::app) fn remember_name(&mut self, location: &ProjectLocation) {
        self.names
            .insert(location.default_path.clone(), location.name.clone());
    }

    // A background lookup may finish after the user chose a new default.
    pub(in crate::app) fn cache_location(&mut self, path: PathBuf, location: ProjectLocation) {
        let default = location.default_path;
        if location.remote {
            self.remote_ids.entry(path.clone()).or_insert(location.uid);
            self.remote_ids
                .entry(default.clone())
                .or_insert(location.uid);
        }
        self.names.entry(default.clone()).or_insert(location.name);
        self.defaults.entry(path).or_insert(default);
    }

    pub(in crate::app) fn clear_defaults(&mut self) {
        self.defaults.clear();
        self.names.clear();
    }

    pub(in crate::app) fn default_for<'a>(&'a self, path: &'a Path) -> &'a Path {
        self.defaults.get(path).map_or(path, PathBuf::as_path)
    }
}
