use super::*;
use crate::agents::Backend;

pub use farcaster_conversation::RunStatus;

#[derive(Clone, Debug)]
pub struct TaskSettings {
    pub project: PathBuf,
    pub harness: Option<Backend>,
    pub model: Option<Model>,
    pub effort: Option<String>,
    pub access_mode: HarnessAccessMode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeSignal {
    Abort,
    ApplySteering,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
pub enum ArchiveTarget {
    Draft(String),
    Native(crate::sessions::SessionTarget),
    App(crate::sessions::AppSessionId),
    Path(PathBuf),
}

#[derive(Clone, Debug)]
pub struct ArchiveRequest {
    pub target: ArchiveTarget,
    pub archived: bool,
    /// UI writes carry a sequence so a failed write cannot roll back a later click.
    pub sequence: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct RenameRequest {
    pub session: Box<SessionSummary>,
    pub sequence: u64,
    pub name: String,
}

impl RenameRequest {
    pub(super) fn result(&self, result: Result<SessionSummary, String>) -> RuntimeEvent {
        RuntimeEvent::SessionRenameResult {
            key: self.session.catalog_key(),
            sequence: self.sequence,
            result: result.map(Box::new),
        }
    }
}

#[derive(Clone)]
pub enum DraftArchiveIdentity {
    Saved(crate::sessions::AppSessionId),
    Pending(async_channel::Receiver<Result<crate::sessions::AppSessionId, String>>),
}

#[derive(Clone)]
#[allow(dead_code)]
pub enum RuntimeCommand {
    RefreshAccounts,
    RefreshStaleAccounts,
    Prompt {
        submission_id: String,
        target: String,
        mode: PromptMode,
        message: String,
        provisional_title: Option<String>,
        display_message: Option<String>,
        invocation: Option<String>,
        images: Vec<PromptImage>,
        allow_while_running: bool,
    },
    UpdateConfigurationCatalog {
        harness: Backend,
        project: PathBuf,
        catalog: crate::agents::ConfigurationCatalog,
    },
    CancelQueued {
        target: String,
        id: String,
    },
    ClearQueue,
    DismissReceipt {
        session: PathBuf,
        id: String,
    },
    StopSessionFamily {
        path: PathBuf,
        key: Option<crate::sessions::SessionKey>,
    },
    StopAndArchiveDraft {
        draft: String,
        identity: DraftArchiveIdentity,
    },
    StopAndDeleteSessionFamily {
        family: Arc<[SessionSummary]>,
    },
    StopAndMoveSession {
        family: Arc<[SessionSummary]>,
        target_project: PathBuf,
    },
    DeleteSessionFamily {
        family: Arc<[SessionSummary]>,
    },
    Reload,
    LoadConfiguration {
        harness: Backend,
        project: PathBuf,
    },
    Compact {
        custom_instructions: Option<String>,
    },
    ExportHtml {
        output_path: Option<String>,
    },
    RenameSession(RenameRequest),
    MoveSession {
        family: Arc<[SessionSummary]>,
        target_project: PathBuf,
    },
    NewSession {
        request: Option<u64>,
        id: String,
        harness: Option<Backend>,
        profile_id: Option<String>,
        project: PathBuf,
    },
    StartTask {
        reuse_idle_draft: bool,
        submission_id: String,
        id: String,
        settings: TaskSettings,
        message: String,
        images: Vec<PromptImage>,
    },
    ApplySessionControls {
        session: Box<crate::sessions::SessionSummary>,
        model: Model,
        effort: Option<String>,
        reply: async_channel::Sender<Result<(), String>>,
    },
    InspectSession {
        session: Box<crate::sessions::SessionSummary>,
        reply: async_channel::Sender<(
            Option<Arc<RuntimeSnapshot>>,
            Option<agents::QuestionRequest>,
        )>,
    },
    AnswerSessionQuestions {
        session: Box<crate::sessions::SessionSummary>,
        response: agents::QuestionResponse,
        reply: async_channel::Sender<Result<(), String>>,
    },
    StopSessionTurn {
        session: Box<crate::sessions::SessionSummary>,
        reply: async_channel::Sender<Result<(), String>>,
    },
    SendToSession {
        submission_id: String,
        target: String,
        session: Option<crate::sessions::SessionTarget>,
        session_key: Option<crate::sessions::SessionKey>,
        project: PathBuf,
        message: String,
        images: Vec<PromptImage>,
        mode: Option<PromptMode>,
    },
    ForkSession {
        path: PathBuf,
        harness: Backend,
        session_id: String,
        project: PathBuf,
    },
    ResumeDraft {
        request: Option<u64>,
        id: String,
        harness: Option<Backend>,
        project: PathBuf,
    },
    SelectSession {
        display_stamp: Option<farcaster_storage::TranscriptStamp>,
        key: Option<crate::sessions::SessionKey>,
        request: Option<u64>,
        path: PathBuf,
        harness: Backend,
        session_id: String,
        project: PathBuf,
    },
    RestartSession {
        key: Option<crate::sessions::SessionKey>,
        request: Option<u64>,
        path: PathBuf,
        harness: Backend,
        session_id: String,
        project: PathBuf,
    },
    RefreshSessionDocument {
        path: PathBuf,
        project: PathBuf,
        harness: Option<Backend>,
    },
    SetModel(Model),
    SetModelWithAccessMode {
        model: Model,
        access_mode: HarnessAccessMode,
    },
    SetThinking(String),
    ResetThinking,
    SetServiceTier(String),
    SetAccessMode(HarnessAccessMode),
    RestoreAccessMode(HarnessAccessMode),
    SetAppProxy(Option<String>),
    ExtensionResponse(ExtensionUiResponse),
    RecoverPending(crate::agents::QueuedPrompt),
    SendSaved {
        target: String,
        id: i64,
    },
    RemoveSaved {
        target: String,
        id: i64,
    },
    SetSessionArchived {
        request: ArchiveRequest,
        draft_saved: Option<async_channel::Receiver<Result<crate::sessions::AppSessionId, String>>>,
    },
    LoadSessions(String),
    RefreshSessions,
    RefreshWorkerStatus(String),
    UpdateSessionMetadata(agents::SessionMetadata),
    CommitSessionRename(RenameRequest),
    PreviewImport {
        harness: Backend,
        profile_id: Option<String>,
        generation: u64,
    },
    CommitImport {
        sessions: Vec<SessionSummary>,
    },
    SystemWake,
    Shutdown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotificationKind {
    General,
    Question(u64),
    Input(u64),
    Failed,
    Completed,
}

impl NotificationKind {
    pub fn input_id(self) -> Option<u64> {
        match self {
            Self::Question(id) | Self::Input(id) => Some(id),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub enum RuntimeEvent {
    SelectionRouted(u64),
    SelectionRejected(u64),
    AccountsChanged(Arc<agents::accounts::AccountsSnapshot>),
    SessionTarget(crate::sessions::SessionTarget),
    SystemNotification {
        kind: NotificationKind,
        title: String,
        body: String,
        target: Option<(PathBuf, PathBuf)>,
    },
    SessionInputResolved(u64),
    Snapshot {
        generation: u64,
        snapshot: Arc<RuntimeSnapshot>,
    },
    SessionReset {
        generation: u64,
        preserve_submission: bool,
    },
    HistoryReset {
        generation: u64,
    },
    Sessions {
        generation: u64,
        sessions: Vec<SessionSummary>,
        all_sessions: Vec<SessionSummary>,
        activities: Option<(
            HashMap<crate::agent_activity::WorkerActivityKey, AgentActivity>,
            bool,
        )>,
    },
    SessionsFailed {
        generation: u64,
        message: String,
    },
    SessionMoved {
        family: Arc<[SessionSummary]>,
        target_project: PathBuf,
        transfer: Arc<crate::sessions::SessionTransfer>,
    },
    SessionDeleted {
        generation: u64,
        family: Arc<[SessionSummary]>,
    },
    RefreshCatalog,
    SessionMetadata(agents::SessionMetadata),
    SessionRenameConfirmed(RenameRequest),
    SessionUpdated(SessionSummary),
    DraftPromptCommitted {
        draft: String,
        app_session_id: crate::sessions::AppSessionId,
        provisional_title: Option<String>,
    },
    DraftIdentitySaved {
        draft: String,
        app_session_id: crate::sessions::AppSessionId,
    },
    SessionRenameResult {
        key: sessions::SessionKey,
        sequence: u64,
        result: Result<Box<SessionSummary>, String>,
    },
    SessionArchiveResult {
        request: ArchiveRequest,
        rows: Result<Vec<SessionSummary>, String>,
    },
    WorkerSnapshot(agents::WorkerSnapshot),
    AgentActivityUpdated {
        key: crate::agent_activity::WorkerActivityKey,
        activity: AgentActivity,
    },
    ExtensionUi {
        generation: u64,
        request: crate::protocol::ExtensionUiRequest,
        system_notification_target: Option<(PathBuf, PathBuf)>,
    },
    ExtensionUiDismissed {
        generation: u64,
        id: String,
    },
    PromptResult {
        submission_id: Option<String>,
        target: String,
        outcome: crate::agents::PromptOutcome,
        session: Option<PathBuf>,
    },
    SessionStatus {
        target: String,
        record: Option<crate::agent_activity::SessionStatusRecord>,
        session: Option<PathBuf>,
        status: RunStatus,
        detail: Option<Arc<str>>,
    },
    ImportPreview {
        generation: u64,
        harness: Backend,
        sessions: Vec<SessionSummary>,
    },
    ImportPreviewFailed {
        generation: u64,
        harness: Backend,
        message: String,
    },
    Stopped,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ConfigurationStatus {
    #[default]
    Loading,
    Loaded,
    Failed(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SavedHistory {
    Complete,
    RefreshingPartial,
    Partial,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RuntimeSnapshot {
    pub connected: bool,
    pub document_ready: bool,
    pub saved_history: Option<SavedHistory>,
    pub transcript_stamp: Option<farcaster_storage::TranscriptStamp>,
    pub status: String,
    pub harness: Option<Backend>,
    pub profile_id: Option<String>,
    pub project: PathBuf,
    pub live_session: Option<PathBuf>,
    pub live_status: RunStatus,
    pub session: Option<SessionState>,
    pub prefill_model: Option<Model>,
    pub pending_initial_model: bool,
    pub prefill_thinking_level: Option<String>,
    pub observed_service_tier: Option<String>,
    pub prefill_service_tier: Option<String>,
    pub pending_initial_service_tier: bool,
    pub selected_session: Option<PathBuf>,
    pub conversation: Arc<ConversationState>,
    /// Client submission ID and local row awaiting proof of delivery.
    pub pending_user: Option<(String, Arc<TranscriptItem>)>,
    pub history_tail: Option<Arc<crate::agents::HistoryPage<ConversationState>>>,
    pub prompt_queue: Option<Arc<crate::conversation::QueueState>>,
    pub models: Vec<Model>,
    pub thinking_levels: Vec<String>,
    pub configuration_status: ConfigurationStatus,
    pub modes: Vec<AgentMode>,
    pub selected_mode: Option<String>,
    pub session_goal: Option<crate::agents::SessionGoal>,
    pub last_outcome: Option<farcaster_storage::SessionOutcome>,
    pub run_outcome: Option<farcaster_storage::SessionOutcome>,
    pub stats: Value,
    pub commands: Vec<SlashCommand>,
    pub stderr: String,
    pub auto_retry: bool,
    pub access_mode: HarnessAccessMode,
    pub history_preview: bool,
    pub sandbox_adapter: Option<String>,
    pub sandbox_state: crate::agents::SandboxState,
    pub pending_question: Option<ExtensionUiRequest>,
    pub transcript: Option<Arc<crate::reviews::presentation::TranscriptPresentation>>,
}

impl RuntimeSnapshot {
    pub fn history_coverage(&self) -> Option<agents::HistoryCoverage> {
        if !self.document_ready
            && self.status == "Loading history"
            && self.conversation.items.is_empty()
        {
            None
        } else {
            Some(match self.saved_history {
                Some(SavedHistory::RefreshingPartial | SavedHistory::Partial) => {
                    agents::HistoryCoverage::Suffix
                }
                _ => agents::HistoryCoverage::Complete,
            })
        }
    }

    pub(super) fn needs_saved_revision(
        &self,
        displayed: Option<farcaster_storage::TranscriptStamp>,
    ) -> bool {
        displayed.is_some()
            && !self.connected
            && !self.conversation.running
            && self.document_ready
            && self.transcript_stamp != displayed
    }

    pub fn prompt_queue(&self) -> &crate::conversation::QueueState {
        self.prompt_queue
            .as_deref()
            .unwrap_or(&self.conversation.queue)
    }

    pub fn transcript_presentation(
        &self,
    ) -> Arc<crate::reviews::presentation::TranscriptPresentation> {
        self.transcript
            .clone()
            .unwrap_or_else(|| Arc::new(self.conversation.as_ref().into()))
    }
}
