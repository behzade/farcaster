use crate::app::*;

pub(in crate::app) struct ProjectState {
    pub(in crate::app) panel: super::panel::ProjectPanel,
    pub(in crate::app) catalog: super::catalog::ProjectCatalog,
    pub(in crate::app) launch: Option<(crate::storage::ProjectLocation, Vec<PathBuf>)>,
    pub(in crate::app) launch_task: Option<Task<()>>,
    pub(in crate::app) loading_defaults: std::collections::BTreeSet<PathBuf>,
    pub(in crate::app) saving_location: bool,
    pub(in crate::app) preparing: Option<String>,
    pub(in crate::app) first_send: Option<crate::app::composer::submissions::FirstSend>,
    pub(in crate::app) remote_ids: HashMap<PathBuf, [u8; 16]>,
    pub(in crate::app) defaults: HashMap<PathBuf, PathBuf>,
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
    pub(in crate::app) fn default_for<'a>(&'a self, path: &'a Path) -> &'a Path {
        self.defaults.get(path).map_or(path, PathBuf::as_path)
    }
}
