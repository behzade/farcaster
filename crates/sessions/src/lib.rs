mod composer_action;
pub use composer_action::{ComposerAction, composer_primary_action};

pub mod activity;
mod composer;
mod contract;
mod core;
mod draft;
mod folders;
mod identity;
mod order;
pub mod sidebar;

pub use composer::{
    ComposerPersistence, ComposerRecord, ComposerSessions, ComposerSnapshot, HistoryNavigation,
    composer_buffer_parts, composer_command_target, draft_id, draft_target, project_target,
    session_buffer, session_path, session_target,
};
pub use contract::{
    LoadedHistory, PromptDeliveryReconciliation, RUNNING_ACTIVITY_TIMEOUT, RestoredQuestion,
    SessionDiscovery, SessionImport, SessionSummary, SessionTarget, SessionTransfer,
    TransferMember, UsageSummary,
};
#[cfg(test)]
pub use core::descendant_sessions;
pub use core::{
    CatalogMetrics, DraftStore, SessionCatalog, SessionRootIndex, SessionStore,
    archived_root_family_for_path, cached_sessions, count_cache_hit, count_parse, count_scan,
    delete_state, descendant_sessions_for_root, document_is_live, filter_session_tree,
    index_sessions, is_subagent_path, load_drafts, normalize_lexical, normalize_session_path,
    relocate_state, remove_draft, root_session_for_path, root_sessions, save_draft,
    session_family_for_path, set_archived, take_catalog_metrics,
};
pub use draft::{
    DraftSession, establish_submission, fill_session_association, provisional_session_title,
    reconciliation_candidates, submitted_draft_associations, sync_materialized_draft,
    update_persisted_submission,
};
#[cfg(any(test, feature = "test-support"))]
pub use folders::SessionFolder;
pub use folders::{FOLDER_COLOR_COUNT, FolderDestination, SessionFolders};
pub use identity::{AppSessionId, NativeSessionIdentity, SessionKey, profile_id_from_locator};
pub use order::SessionOrder;
