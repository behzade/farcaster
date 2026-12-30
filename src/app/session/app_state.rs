use crate::app::*;
use crate::runtime::RunStatus;

pub(in crate::app) struct SessionState {
    pub(in crate::app) writer: super::state_writer::SessionStateWriter,
    pub(in crate::app) visible: crate::sessions::SessionCatalog,
    pub(in crate::app) all: crate::sessions::SessionCatalog,
    pub(in crate::app) order: crate::sessions::SessionOrder,
    pub(in crate::app) folders: session_folders::SessionFolders,
    pub(in crate::app) folder_moves: HashMap<i64, session_folders::FolderMove>,
    pub(in crate::app) collapsed_projects: HashSet<PathBuf>,
    pub(in crate::app) editing_folder: Option<session_folders::FolderEdit>,
    pub(in crate::app) group_drop_target:
        Option<(views::GroupTarget, ui::primitives::ReorderPosition)>,
    pub(in crate::app) drop_target: Option<(i64, ui::primitives::ReorderPosition)>,
    pub(in crate::app) drafts: Vec<sessions::DraftSession>,
    pub(in crate::app) draft_session_ids: HashMap<String, i64>,
    pub(in crate::app) draft_receipts: super::state_writer::DraftReceipts,
    pub(in crate::app) allocating_drafts: HashMap<String, sessions::DraftSession>,
    pub(in crate::app) draft_changes: HashMap<String, super::drafts::DraftChange>,
    pub(in crate::app) pending_draft_starts: HashSet<String>,
    pub(in crate::app) pending_draft_saves: HashSet<String>,
    pub(in crate::app) pending_folder_drafts: HashMap<String, u64>,
    pub(in crate::app) selected_draft: Option<String>,
    pub(in crate::app) preferred_harness: Option<Backend>,
    pub(in crate::app) preferred_profile_id: Option<String>,
    pub(in crate::app) submitted_drafts: HashMap<String, Option<PathBuf>>,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) project_filter: Option<PathBuf>,
    pub(in crate::app) status_filter: Option<views::SessionStatusFilter>,
    pub(in crate::app) generation: u64,
    pub(in crate::app) title_input: Entity<InputState>,
    pub(in crate::app) editing_title: Option<SessionTitleEdit>,
    pub(in crate::app) pending_titles: super::titles::PendingTitles,
    pub(in crate::app) pending_title_focus: bool,
    pub(in crate::app) archive_writes: super::archive::ArchiveWrites,
    pub(in crate::app) pending_archive: Option<session::archive::PendingArchive>,
    pub(in crate::app) deleting_folders: HashMap<u64, HashSet<sessions::SessionKey>>,
    pub(in crate::app) pending_delete: Option<session::deletion::PendingDelete>,
    pub(in crate::app) pending_move: Option<session::lifecycle::PendingMove>,
    pub(in crate::app) import: Option<session::import::SessionImportDialog>,
    pub(in crate::app) import_generation: u64,
    pub(in crate::app) store_migration:
        Option<session::store_migration::SessionStoreMigrationDialog>,
    pub(in crate::app) available_store_migrations: Vec<crate::agents::SessionStoreMigrationPreview>,
    pub(in crate::app) dismissed_store_migrations: std::collections::BTreeSet<String>,
    pub(in crate::app) store_migration_task: Option<Task<()>>,
    pub(in crate::app) archived_expanded: bool,
    pub(in crate::app) _title_subscription: Subscription,
}

impl SessionState {
    pub(in crate::app) fn row_for_key(
        &self,
        key: &crate::sessions::SessionKey,
    ) -> Option<&crate::sessions::SessionSummary> {
        self.all.by_key(key).or_else(|| self.visible.by_key(key))
    }
}

pub(in crate::app) struct ActivityState {
    pub(in crate::app) agents: HashMap<crate::agent_activity::WorkerActivityKey, AgentActivity>,
    pub(in crate::app) row_focus: HashMap<crate::agent_activity::WorkerActivityKey, FocusHandle>,
    pub(in crate::app) background_jobs: Vec<BackgroundJob>,
    pub(in crate::app) run_statuses: HashMap<String, RunStatus>,
    pub(in crate::app) working_sessions: Vec<super::archive::RailSessionIdentity>,
    pub(in crate::app) status_details: HashMap<String, Arc<str>>,
    pub(in crate::app) recent_completions: HashMap<String, Instant>,
    pub(in crate::app) recent_completion_expiries: HashMap<String, (Instant, Task<()>)>,
    pub(in crate::app) system_notification_targets: HashMap<String, (PathBuf, PathBuf)>,
}
