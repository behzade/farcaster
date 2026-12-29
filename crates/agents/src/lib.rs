extern crate self as agents;

#[cfg(any(test, feature = "test-support"))]
use farcaster_conversation as conversation;

pub mod accounts;
mod adapter;
pub mod builtin_mcp;
pub use farcaster_agent_protocol as contract;
mod core;
pub use core::{WorkerActivitySubscription, subscribe_worker_activity};
mod profiles;
pub use profiles::{HarnessProfile, HarnessProfiles, profile_id_from_locator};

pub use adapter::profile_data_environment_key;
pub use adapter::project_shell_environment;
#[cfg(feature = "test-support")]
pub use adapter::set_test_project_environment;
pub use adapter::{
    SignIn, SignInEvent, refresh_login, sign_in, sign_in_methods, sign_in_required,
    sign_in_with_method, supports_sign_in, terminal_sign_in,
};
pub use adapter::{account_capabilities, logout_account, read_accounts};
pub use adapter::{invocation_commands, supports_inline_skills};

pub use adapter::restore_stored_tool_calls;
pub use adapter::{
    SessionChangeError, SessionStoreMigrationPreview, SessionStoreMigrationReport,
    annotate_history_message, app_shell_environment, apply_project_trust, available_access_modes,
    backend_display_name, backend_statuses, cached_configuration_catalog, can_restore_session,
    default_login_shell, delete_session_family, delete_session_family_with_config,
    delete_session_family_with_progress, discover_sessions_for, discover_sessions_for_profile,
    effort_label, external_session_identity, generate_session_title, historical_worker_status,
    inspect_session_store_migration, load_configuration_catalog, load_session_history,
    load_session_history_for_import, load_session_history_for_profile,
    load_session_history_with_page, load_session_history_with_preview, local_history_revision,
    move_session_family, move_session_family_with_config, move_session_family_with_progress,
    pending_session_store_migrations, project_trust, project_trust_description,
    project_trust_snapshot, refresh_configuration_catalog, rename_session,
    run_session_store_migration, saved_project_trust, seed_configuration_catalog,
    service_tier_policy, session_fork_source, spawn_session, supports_auto_title_generation,
    supports_individual_queue_cancellation, supports_reasoning_effort, supports_reasoning_reset,
    supports_sandbox_discovery, supports_session_delete, supports_session_fork,
    supports_session_move, supports_session_rename, supports_session_resume,
    supports_startup_command, supports_steering, validate_launch,
    validate_session_delete_with_config, validate_session_move, validate_session_move_with_config,
    warm_session_history_for_profile, worker_factories,
};
pub use adapter::{cli_command_hint, model_display_name};
pub use adapter::{delegated_worker_access_mode, worker_access_modes};
pub use contract::WorkerStatus;
pub use contract::extensions;
pub use contract::{
    Backend, CatalogDefault, ConfigurationCatalog, DeliveredMessage, DeliveryStatus,
    DiscoveredHistory, DiscoveredSession, DiscoveredUsage, HarnessAccessMode, PeerMessage,
    PromptOutcome, PromptPresentation, PromptRejection, QueuedPrompt, RejectionReason,
    SandboxState, ServiceTierApplication, ServiceTierPolicy, SessionActivityKind, SessionCommand,
    SessionContextUsage, SessionEvent, SessionGoal, SessionHistory, SessionInbox, SessionLaunch,
    SessionMetadata, SessionOperation, SessionResponse, SessionResponseErrorKind,
    SessionResponsePayload, SessionStart, SessionTransport, SessionUsage, SessionUsageTokens,
    StartWorker, SteerErrorRecovery, WorkerContext, WorkerInput, WorkerInputResponse, effort_rank,
    model_efforts, valid_worker_name, validate_child_access,
};
pub use contract::{Question, QuestionOption, QuestionRequest, QuestionResponse};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryCoverage {
    Suffix,
    Complete,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryPage<T = Vec<serde_json::Value>> {
    pub content: T,
    pub coverage: HistoryCoverage,
}

#[derive(Clone, Default)]
pub struct AgentLaunchConfig {
    pub program: std::path::PathBuf,
    pub prefix_args: Vec<String>,
    pub access_mode: HarnessAccessMode,
    pub app_proxy: Option<String>,
    pub session_locator_root: Option<std::path::PathBuf>,
    pub prompt_boundary_url: Option<String>,
    pub profiles: std::sync::Arc<HarnessProfiles>,
    pub profile_id: Option<String>,
}
pub use core::{
    CallerContext, CallerProfile, CallerRegistry, ChildSessionOutcome, CommonTool,
    ExecutionBinding, MessageSource, PromptStore, TokenUsage, ToolCategory, ToolMetadata,
    ToolReviewState, WorkerActivity, WorkerActivityState, WorkerAssignment, WorkerEvent,
    WorkerExecution, WorkerFamilyLink, WorkerFamilyStop, WorkerLaunch, WorkerModelSelection,
    WorkerPool, WorkerPoolUpdate, WorkerProfile, WorkerProfiles, WorkerRouting, WorkerSendMode,
    WorkerSession, WorkerSessionFactory, WorkerSnapshot, WorkerStopMode, WorkerUsage, begin_prompt,
    is_child_input_id, queued_prompts,
};

#[cfg(any(test, feature = "test-support"))]
pub use adapter::live_tests::support as live_e2e_support;
#[cfg(any(test, feature = "test-support"))]
pub use core::CallerIdentity;
