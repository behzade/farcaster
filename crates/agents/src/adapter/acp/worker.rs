use crate::Backend;
use crate::adapter::prompt_acknowledgements::PromptAcknowledgements;
use crate::adapter::prompt_input::PromptInput as PendingPrompt;
use crate::adapter::prompt_queue::PromptQueue;
use std::{
    collections::{HashMap, VecDeque},
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

use agent_client_protocol::v1::schema::ContentBlock;
use serde_json::{Value, json};

use super::{
    AcpProfile,
    connection::AcpConnection,
    events::{AcpInbound, AcpRequestId},
    translate::{
        ConfigIds, commands_from_update, commands_from_value, content_text, find_permission_option,
        is_acceptance, merge_tool_metadata, normalize_content, normalize_tool_name, tool_args,
        tool_result, tool_result_is_error, usage_update,
    },
};
use crate::{
    adapter::{child_stderr, farcaster_mcp, main_session, prompt_batch::PromptBatch},
    agents::{
        AgentLaunchConfig, HarnessAccessMode, PeerMessage, ToolMetadata, WorkerActivity,
        WorkerActivityState, WorkerEvent, WorkerInput, WorkerInputResponse, WorkerLaunch,
        WorkerSendMode, WorkerSession, WorkerSessionFactory,
    },
};

const CANCEL_TIMEOUT: Duration = Duration::from_secs(30);
const CANCEL_OVERDUE_FRAME_LIMIT: usize = 1024;
const POST_REPLY_DRAIN_LIMIT: usize = 1024;
const POST_REPLY_TIMEOUT: Duration = Duration::from_secs(30);
const BACKGROUND_REPLY_GRACE: Duration = Duration::from_millis(250);

#[derive(Clone)]
pub struct AcpWorkerFactory {
    command: AgentLaunchConfig,
    profile: AcpProfile,
}

impl AcpWorkerFactory {
    pub fn new(command: AgentLaunchConfig, profile: AcpProfile) -> Self {
        Self { command, profile }
    }
}

impl WorkerSessionFactory for AcpWorkerFactory {
    fn create(&self, launch: WorkerLaunch) -> Result<Box<dyn WorkerSession>, String> {
        if launch.ephemeral {
            return Err(format!(
                "{} does not expose ephemeral inference",
                self.profile.name
            ));
        }
        if launch.provider.is_some() != launch.model.is_some() {
            return Err(format!(
                "{} worker provider and model must be supplied together",
                self.profile.name
            ));
        }
        if launch
            .provider
            .as_deref()
            .is_some_and(|provider| provider != self.profile.backend.as_str())
        {
            return Err(format!(
                "{} worker model must use provider {}",
                self.profile.name, self.profile.backend
            ));
        }
        let command = self.command.for_worker(self.profile.backend, &launch)?;
        let caller_identity = crate::core::CallerRegistry::shared()
            .issue_as_with_access(
                &launch.project,
                crate::core::CallerProfile {
                    backend: self.profile.backend,
                    provider: launch.provider.clone(),
                    model: launch.model.clone(),
                    effort: launch.effort.clone(),
                },
                None,
                launch.worker_id.clone(),
                launch.worker_name.clone(),
                launch.parent_worker_id.clone(),
                launch.access_mode,
            )?
            .with_slot(launch.slot.clone());
        caller_identity.set_harness_profile_id(command.profile_id.clone());
        let mode = match &launch.context {
            crate::WorkerContext::Fresh => AcpStartMode::New,
            crate::WorkerContext::Session { session_locator } => {
                if self.profile.backend != Backend::Antigravity {
                    return Err(format!(
                        "{} does not advertise ACP session fork for inherited workers",
                        self.profile.name
                    ));
                }
                AcpStartMode::Fork(session_locator.as_str())
            }
            crate::WorkerContext::Resume { session_locator } => {
                AcpStartMode::Resume(session_locator.as_str())
            }
        };
        let (mut session, _, _) =
            spawn_session_with_mode(&command, &self.profile, &launch.project, mode, None, None)?;
        if let Some(model) = launch.model.as_deref() {
            session.select_model(
                launch
                    .provider
                    .as_deref()
                    .expect("provider checked with model"),
                model,
            )?;
        }
        if let Some(effort) = launch.effort.as_deref()
            && session.config_ids.effort.is_some()
        {
            session.select_effort(effort)?;
        }
        if let Some(tier) = launch.service_tier.as_deref() {
            session.select_service_tier(tier)?;
        }
        caller_identity.bind(session.session_id.clone());
        session.events.push_back(WorkerEvent::SessionChanged {
            locator: session.session_id.clone(),
        });
        Ok(Box::new(session.with_identity(caller_identity)))
    }
}

pub fn spawn_main(
    command: &AgentLaunchConfig,
    profile: &AcpProfile,
    launch: &crate::SessionLaunch,
) -> Result<super::MainSession, String> {
    let caller_identity = crate::core::CallerRegistry::shared().issue_main_session(command, launch);
    let locator_id = match &launch.start {
        crate::SessionStart::New(_) => None,
        crate::SessionStart::Resume(_) => Some(
            main_session::launch_session_locator(launch)
                .ok_or_else(|| format!("{} resume requires a session id", profile.name))?,
        ),
        crate::SessionStart::Fork(_) => {
            if profile.backend != Backend::Antigravity {
                return Err(format!("{} does not expose ACP session fork", profile.name));
            }
            Some(
                main_session::launch_session_locator(launch)
                    .ok_or_else(|| format!("{} fork requires a session id", profile.name))?,
            )
        }
    };
    let mode = match (&launch.start, locator_id.as_deref()) {
        (crate::SessionStart::New(_), _) => AcpStartMode::New,
        (crate::SessionStart::Resume(_), Some(id)) => AcpStartMode::Resume(id),
        (crate::SessionStart::Fork(_), Some(id)) => AcpStartMode::Fork(id),
        _ => unreachable!("checked above"),
    };
    let (session, metadata, history) = spawn_session_with_mode(
        command,
        profile,
        &launch.project,
        mode,
        Some(caller_identity.token()),
        launch.wake.clone(),
    )?;
    let locator = session.session_id.clone();
    let path = main_session::caller_session_path(command, profile.backend, &locator);
    caller_identity.bind_with_locator(locator.clone(), path);
    Ok((
        Box::new(session.with_identity(caller_identity)),
        locator,
        metadata,
        history,
    ))
}

#[derive(Clone, Copy)]
enum AcpStartMode<'a> {
    New,
    Resume(&'a str),
    Fork(&'a str),
}

#[cfg(test)]
fn spawn_session(
    command: &AgentLaunchConfig,
    profile: &AcpProfile,
    project: &std::path::Path,
    resume: Option<&str>,
    caller_token: Option<&str>,
    wake: Option<thread::Thread>,
) -> Result<
    (
        AcpWorkerSession,
        super::super::main_session::MainSessionMetadata,
        Option<crate::DiscoveredHistory>,
    ),
    String,
> {
    let mode = match resume {
        Some(id) => AcpStartMode::Resume(id),
        None => AcpStartMode::New,
    };
    spawn_session_with_mode(command, profile, project, mode, caller_token, wake)
}

fn spawn_session_with_mode(
    command: &AgentLaunchConfig,
    profile: &AcpProfile,
    project: &std::path::Path,
    mode: AcpStartMode<'_>,
    caller_token: Option<&str>,
    wake: Option<thread::Thread>,
) -> Result<
    (
        AcpWorkerSession,
        super::super::main_session::MainSessionMetadata,
        Option<crate::DiscoveredHistory>,
    ),
    String,
> {
    let mut prepared = command.command(project)?;
    configure_command(&mut prepared, profile, command.access_mode)?;
    let permission_mode = if profile.backend == Backend::Antigravity
        && super::super::antigravity::integrated_cli(&prepared)
    {
        // agy takes the access policy at launch. Its session mode is a workflow setting.
        None
    } else {
        profile.permission_mode(command.access_mode)
    };
    let mut child = prepared
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("start {} ACP agent: {error}", profile.name))?;
    child_stderr::capture(&mut child, "acp-agent")?;
    let AcpSetup {
        connection,
        session_id,
        mut metadata,
        config_ids,
        features,
        history,
    } = match setup_connection(
        &mut child,
        profile,
        project,
        mode,
        caller_token,
        wake.clone(),
        &prepared,
    ) {
        Ok(setup) => setup,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{} ACP setup failed: {error}. Check the installed runtime and its authentication before retrying.",
                profile.name
            ));
        }
    };
    if profile.backend == Backend::Antigravity
        && let Some(identity) = metadata.account.take()
    {
        super::super::antigravity::observe_account(command, &prepared, project, identity);
    }
    if let Some(mode) = permission_mode {
        let (method, params) = if let Some(id) = &config_ids.mode {
            (
                "session/set_config_option",
                json!({"sessionId":session_id,"configId":id,"value":mode}),
            )
        } else {
            (
                "session/set_mode",
                json!({"sessionId":session_id,"modeId":mode}),
            )
        };
        if let Err(error) = connection.request_blocking(method, params) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "{} could not apply access mode: {error}",
                profile.name
            ));
        }
        if let Some(index) = metadata
            .modes
            .iter()
            .position(|entry| entry.get("id").and_then(Value::as_str) == Some(mode))
        {
            metadata.modes.swap(0, index);
        }
    }
    Ok((
        AcpWorkerSession {
            profile: profile.clone(),
            profile_id: command.profile_id.clone(),
            child,
            connection,
            conversation_db: (profile.backend == Backend::Antigravity)
                .then(|| super::super::antigravity::conversation_db(&prepared, &session_id))
                .flatten(),
            compact: None,
            session_id,
            current_prompt: None,
            current_inputs: PromptBatch::default(),
            next_steer: None,
            waiting_steers: VecDeque::new(),
            current_is_steer: false,
            prompt_acks: PromptAcknowledgements::default(),
            queued_prompts: PromptQueue::default(),
            handoff: None,
            output: String::new(),
            thought_started: false,
            pending_inputs: HashMap::new(),
            tool_states: HashMap::new(),
            background_turn: BackgroundTurn::default(),
            peer_messages: VecDeque::new(),
            events: VecDeque::new(),
            config_ids,
            features,
            caller_identity: None,
            pending_prompt_result: None,
            post_reply_frames: 0,
            reply_deadline: None,
            cancel_deadline: None,
            cancel_overdue_frames: 0,
            wake,
        },
        metadata,
        history,
    ))
}

struct AcpSetup {
    connection: AcpConnection,
    session_id: String,
    metadata: super::super::main_session::MainSessionMetadata,
    config_ids: ConfigIds,
    features: AcpFeatures,
    history: Option<crate::DiscoveredHistory>,
}

fn setup_connection(
    child: &mut Child,
    profile: &AcpProfile,
    project: &std::path::Path,
    mode: AcpStartMode<'_>,
    caller_token: Option<&str>,
    wake: Option<thread::Thread>,
    command: &std::process::Command,
) -> Result<AcpSetup, String> {
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| format!("{} ACP stdin must be piped", profile.name))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("{} ACP stdout must be piped", profile.name))?;
    let mut connection = AcpConnection::new(
        blocking::Unblock::new(stdout),
        blocking::Unblock::new(stdin),
        wake,
    )?;
    let initialized = connection.initialize(profile)?;
    let mut features = AcpFeatures::from_initialize(&initialized);
    features.native_steer = profile.backend == Backend::Antigravity
        && super::super::antigravity::integrated_cli(command);
    let mut params = json!({
        "cwd": project.to_string_lossy(),
        "mcpServers": acp_mcp_servers(caller_token),
    });
    if features.native_steer {
        super::super::antigravity::SessionOptions::from_environment()?
            .apply(&mut params, &initialized)?;
    }
    let response = match mode {
        AcpStartMode::New => connection.request_blocking("session/new", params)?,
        AcpStartMode::Resume(session_id) => connection.request_blocking(
            profile.resume_method,
            merge(params, "sessionId", Value::String(session_id.into())),
        )?,
        AcpStartMode::Fork(session_id) => {
            if !features.fork {
                return Err(format!(
                    "{} does not advertise ACP session fork; upgrade the CLI",
                    profile.name
                ));
            }
            connection.request_blocking(
                "session/fork",
                merge(params, "sessionId", Value::String(session_id.into())),
            )?
        }
    };
    let session_id = match mode {
        AcpStartMode::New => response
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{} ACP agent did not provide a session id", profile.name))?
            .to_owned(),
        AcpStartMode::Resume(expected) => {
            let session_id = response
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or(expected)
                .to_owned();
            if expected != session_id {
                return Err(format!("{} resumed a different session", profile.name));
            }
            session_id
        }
        AcpStartMode::Fork(source) => {
            let session_id = response
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| {
                    format!("{} ACP fork did not provide a new session id", profile.name)
                })?
                .to_owned();
            if session_id == source {
                return Err(format!(
                    "{} fork returned the source session id instead of a new session",
                    profile.name
                ));
            }
            session_id
        }
    };
    let runtime_key = super::configuration::AcpRuntimeKey::from_command(command);
    let catalog = super::configuration::model_catalog(&connection, profile, &runtime_key)?;
    let (mut metadata, config_ids) = super::configuration::metadata(profile, &response, catalog);
    let queued = connection.drain_queued()?;
    if let Some(commands) = queued
        .iter()
        .filter_map(|message| commands_from_update(message, &session_id))
        .next_back()
    {
        metadata.commands = commands;
    }
    let history = (matches!(mode, AcpStartMode::Resume(_))
        && profile.resume_method == "session/load")
        .then(|| {
            let mut history = super::catalog::discovered_history(
                profile,
                queued.iter().cloned(),
                &response,
                &session_id,
            );
            if let Some(model) = &config_ids.selected_model {
                history.model = Some((profile.backend.into(), model.clone()));
            }
            history
        });
    if history.is_none() {
        connection.restore_queued(queued);
    }
    Ok(AcpSetup {
        connection,
        session_id,
        metadata,
        config_ids,
        features,
        history,
    })
}

fn merge(mut object: Value, key: &str, value: Value) -> Value {
    object[key] = value;
    object
}

fn prompt_content(inputs: &[PendingPrompt], embedded_context: bool) -> Result<Vec<Value>, String> {
    let mut prompt = Vec::new();
    for input in inputs {
        if let Some(blocks) = embedded_context
            .then(|| super::resources::pasted_resources(&input.message))
            .flatten()
        {
            prompt.extend(blocks);
        } else {
            prompt.push(json!({"type": "text", "text": input.message}));
        }
        for image in &input.images {
            let image = image.clone().into_inline()?;
            prompt.push(json!({"type": "image", "mimeType": image.mime_type, "data": image.data}));
        }
    }
    Ok(prompt)
}

pub fn configure_command(
    command: &mut std::process::Command,
    profile: &AcpProfile,
    access_mode: HarnessAccessMode,
) -> Result<(), String> {
    if profile.backend == Backend::Antigravity {
        super::super::antigravity::configure(command, access_mode)?;
    }
    if profile.backend == Backend::Cursor {
        command.args([
            "--sandbox",
            if access_mode == HarnessAccessMode::Full {
                "disabled"
            } else {
                "enabled"
            },
        ]);
    }
    if matches!(
        access_mode,
        HarnessAccessMode::Auto | HarnessAccessMode::Full
    ) && let Some(argument) = profile.force_argument
    {
        command.arg(argument);
    }
    command.args(profile.arguments);
    Ok(())
}

fn acp_mcp_servers(caller_token: Option<&str>) -> Vec<Value> {
    if !farcaster_mcp::enabled() {
        return Vec::new();
    }
    caller_token
        .map(|token| {
            vec![json!({
                "type": "http",
                "name": "farcaster",
                "url": farcaster_mcp::url(),
                "headers": [{"name": farcaster_mcp::CALLER_HEADER, "value": token}],
            })]
        })
        .unwrap_or_default()
}

struct AcpFeatures {
    close: bool,
    fork: bool,
    embedded_context: bool,
    native_steer: bool,
}

impl AcpFeatures {
    fn from_initialize(value: &Value) -> Self {
        let cap_enabled = |pointer: &str| {
            value
                .pointer(pointer)
                .is_some_and(|cap| cap.is_object() || cap.as_bool() == Some(true))
        };
        Self {
            embedded_context: value
                .pointer("/agentCapabilities/promptCapabilities/embeddedContext")
                .and_then(Value::as_bool)
                == Some(true),
            native_steer: false,
            close: cap_enabled("/agentCapabilities/sessionCapabilities/close")
                || cap_enabled("/agentCapabilities/session_capabilities/close"),
            fork: cap_enabled("/agentCapabilities/sessionCapabilities/fork")
                || cap_enabled("/agentCapabilities/session_capabilities/fork"),
        }
    }
}

struct PendingInput {
    request: AcpRequestId,
    kind: PendingInputKind,
}

struct Handoff {
    interrupted_prompt: AcpRequestId,
    inputs: Vec<PendingPrompt>,
}

enum PendingInputKind {
    Form(super::elicitation::Form),
    McpConfirmation(super::super::mcp_confirmation::Confirmation),
    Permission {
        option_ids: HashMap<String, String>,
        allow_option: Option<String>,
        reject_option: Option<String>,
    },
    CursorQuestions {
        title: String,
        questions: Vec<super::cursor_extension::CursorQuestion>,
        index: usize,
        option_index: usize,
        selected: Vec<String>,
        answers: Vec<Value>,
    },
    CursorPlan,
}

#[derive(Clone, Default)]
struct ToolState {
    name: String,
    args: Value,
    metadata: ToolMetadata,
    started: bool,
    finished: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AntigravityCommand {
    Finite,
    Daemon,
}

impl ToolState {
    fn antigravity_command(&self) -> Option<AntigravityCommand> {
        let native = self.metadata.native.as_ref()?;
        (native["name"] == "run_command").then(|| {
            if self.args["IsDaemon"].as_bool() == Some(true) {
                AntigravityCommand::Daemon
            } else {
                AntigravityCommand::Finite
            }
        })
    }

    fn waiting_command(&self) -> bool {
        !self.finished
            && self.antigravity_command() == Some(AntigravityCommand::Finite)
            && self
                .metadata
                .native
                .as_ref()
                .is_some_and(|native| native["status"] == "in_progress")
    }
}

#[derive(Default)]
enum BackgroundTurn {
    #[default]
    None,
    Waiting,
    Running(BackgroundReply),
    Quiet,
}

enum BackgroundReply {
    Working,
    Text,
    Draining(Instant),
}

struct ManualCompact {
    previous_checkpoint: Option<i64>,
}

struct AcpWorkerSession {
    profile: AcpProfile,
    profile_id: Option<String>,
    child: Child,
    connection: AcpConnection,
    session_id: String,
    conversation_db: Option<std::path::PathBuf>,
    compact: Option<ManualCompact>,
    current_prompt: Option<AcpRequestId>,
    current_inputs: PromptBatch,
    next_steer: Option<(AcpRequestId, PromptBatch)>,
    waiting_steers: VecDeque<PendingPrompt>,
    current_is_steer: bool,
    prompt_acks: PromptAcknowledgements,
    queued_prompts: PromptQueue<PendingPrompt>,
    handoff: Option<Handoff>,
    output: String,
    thought_started: bool,
    pending_inputs: HashMap<String, PendingInput>,
    tool_states: HashMap<String, ToolState>,
    background_turn: BackgroundTurn,
    peer_messages: VecDeque<PeerMessage>,
    events: VecDeque<WorkerEvent>,
    config_ids: ConfigIds,
    features: AcpFeatures,
    caller_identity: Option<crate::core::CallerIdentity>,
    pending_prompt_result: Option<AcpRequestId>,
    post_reply_frames: usize,
    reply_deadline: Option<Instant>,
    cancel_deadline: Option<(AcpRequestId, Instant)>,
    cancel_overdue_frames: usize,
    wake: Option<thread::Thread>,
}

impl AcpWorkerSession {
    fn with_identity(mut self, identity: crate::core::CallerIdentity) -> Self {
        self.caller_identity = Some(identity);
        self.sync_caller_selection();
        self
    }

    fn sync_caller_selection(&self) {
        if let Some(identity) = &self.caller_identity {
            if let Some(model) = self.config_ids.selected_model.as_deref() {
                identity.select_model(self.profile.backend.as_str(), model);
            }
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<AcpRequestId, String> {
        self.connection.send_request(method, params)
    }

    fn request_prompt(&mut self, inputs: &[PendingPrompt]) -> Result<AcpRequestId, String> {
        let prompt = prompt_content(inputs, self.features.embedded_context)?;
        self.request(
            "session/prompt",
            json!({"sessionId": self.session_id, "prompt": prompt}),
        )
    }

    fn start_prompt_request(&mut self, inputs: Vec<PendingPrompt>) -> Result<(), String> {
        let compact =
            matches!(inputs.as_slice(), [input] if self.is_compact(input)).then(|| ManualCompact {
                previous_checkpoint: self.latest_checkpoint(),
            });
        let id = self.request_prompt(&inputs)?;
        self.output.clear();
        self.thought_started = false;
        let antigravity = self.profile.backend == Backend::Antigravity;
        self.tool_states.retain(|_, tool| {
            antigravity && !tool.finished && tool.antigravity_command().is_some()
        });
        self.background_turn = BackgroundTurn::None;
        self.pending_prompt_result = None;
        if let Some(identity) = &self.caller_identity {
            identity.begin_execution(
                inputs
                    .first()
                    .and_then(|input| input.submission_id.as_deref()),
            );
        }
        self.current_prompt = Some(id);
        self.current_is_steer = self.features.native_steer
            && inputs
                .first()
                .is_some_and(|input| input.mode == WorkerSendMode::Steer);
        self.events.push_back(WorkerEvent::Started);
        self.current_inputs = if compact.is_some() {
            self.events
                .push_back(WorkerEvent::Activity(WorkerActivity::CompactionStarted));
            inputs
                .into_iter()
                .filter_map(|input| {
                    input
                        .submission_id
                        .map(|submission_id| WorkerActivity::CommandCompleted { submission_id })
                })
                .collect::<Vec<_>>()
                .into()
        } else {
            inputs.into()
        };
        self.compact = compact;
        if let Some(identity) = &self.caller_identity {
            identity.set_activity(WorkerActivityState::Working);
        }
        Ok(())
    }

    fn is_compact(&self, input: &PendingPrompt) -> bool {
        self.profile.backend == Backend::Antigravity
            && input.images.is_empty()
            && input.message.trim() == "/compact"
    }

    fn latest_checkpoint(&self) -> Option<i64> {
        self.conversation_db
            .as_deref()
            .and_then(super::super::antigravity::latest_checkpoint)
    }

    // Concurrent agy handlers can consume prompts out of wire order.
    fn dispatch_next_steer(&mut self) {
        if self.compact.is_some()
            || self.next_steer.is_some()
            || !self.current_inputs.is_delivered()
            || self.pending_prompt_result.is_some()
            || self.cancel_deadline.is_some()
        {
            return;
        }
        while let Some(input) = self.waiting_steers.pop_front() {
            if self.is_compact(&input) {
                self.waiting_steers.push_front(input);
                return;
            }
            match self.request_prompt(std::slice::from_ref(&input)) {
                Ok(id) => {
                    self.next_steer = Some((id, vec![input].into()));
                    return;
                }
                Err(error) => self.reject_unsent_steer(input, error),
            }
        }
    }

    fn reject_unsent_steer(&mut self, input: PendingPrompt, error: String) {
        if input.submission_id.is_some() {
            self.reject_inputs(vec![input], error.into());
        } else {
            self.events.push_back(WorkerEvent::RequestFailed {
                operation: "ACP steer".into(),
                error,
            });
        }
    }

    fn admit(&mut self, input: PendingPrompt) -> Result<(), String> {
        if self.current_prompt.is_some() {
            if input.mode == WorkerSendMode::Steer && self.features.native_steer {
                self.waiting_steers.push_back(input);
                self.dispatch_next_steer();
                return Ok(());
            }
            if matches!(input.mode, WorkerSendMode::Queue | WorkerSendMode::Steer) {
                self.queued_prompts.push(input);
                return Ok(());
            }
            return Err(format!(
                "{} ACP session is already working",
                self.profile.name
            ));
        }
        self.start_prompt_request(vec![input])
    }

    fn request_and_wait(&mut self, method: &str, params: Value) -> Result<(), String> {
        let response = self.connection.request_blocking(method, params)?;
        if response.get("configOptions").is_some() {
            self.refresh_configuration(&response);
        }
        Ok(())
    }

    fn set_config_option(&mut self, config_id: &str, value: &str) -> Result<(), String> {
        if self
            .config_ids
            .current
            .get(config_id)
            .is_some_and(|current| current == value)
        {
            return Ok(());
        }
        let response = self.connection.request_blocking(
            "session/set_config_option",
            json!({"sessionId": self.session_id, "configId": config_id, "value": value}),
        )?;
        if response.get("configOptions").is_some() {
            self.refresh_configuration(&response);
        } else {
            self.config_ids.current.clear();
            self.config_ids
                .current
                .insert(config_id.to_owned(), value.to_owned());
        }
        Ok(())
    }

    fn refresh_configuration(&mut self, response: &Value) {
        let (metadata, ids) = super::configuration::metadata(
            &self.profile,
            response,
            self.config_ids.catalog.clone(),
        );
        let selected_model = metadata
            .models
            .iter()
            .find(|model| model.get("id").and_then(Value::as_str) == ids.selected_model.as_deref())
            .cloned();
        let current_value = |id: Option<&str>| {
            response
                .get("configOptions")
                .and_then(Value::as_array)
                .and_then(|options| {
                    options
                        .iter()
                        .find(|option| option.get("id").and_then(Value::as_str) == id)
                })
                .and_then(|option| option.get("currentValue"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        let selected_effort = current_value(ids.effort.as_deref());
        let selected_mode = current_value(ids.mode.as_deref());
        self.config_ids = ids;
        self.sync_caller_selection();
        if let Some(identity) = &self.caller_identity {
            identity.set_effort(selected_effort.as_deref());
        }
        self.events
            .push_back(WorkerEvent::Activity(WorkerActivity::ServiceTierChanged {
                selected: metadata.service_tier,
                options: metadata.service_tiers,
            }));
        self.events.push_back(WorkerEvent::Activity(
            WorkerActivity::ConfigurationChanged {
                models: metadata.models,
                efforts: metadata.efforts,
                modes: metadata.modes,
                selected_model,
                selected_effort,
            },
        ));
        if let Some(mode) = selected_mode {
            self.events
                .push_back(WorkerEvent::Activity(WorkerActivity::ModeChanged(mode)));
        }
    }

    fn update(&mut self, params: Value) -> Option<WorkerEvent> {
        let session_id = params.get("sessionId").and_then(Value::as_str);
        if session_id != Some(&self.session_id) {
            if session_id.is_none() {
                log_bad_acp_message(
                    self.profile.name,
                    "session/update",
                    &params,
                    "missing sessionId",
                );
            }
            return None;
        }
        let update = params.get("update");
        let update_type = update
            .and_then(|update| update.get("sessionUpdate"))
            .and_then(Value::as_str);
        let (Some(update), Some(update_type)) = (update, update_type) else {
            log_bad_acp_message(
                self.profile.name,
                "session/update",
                &params,
                "malformed update",
            );
            return None;
        };
        match update_type {
            "current_mode_update" => update
                .get("currentModeId")
                .and_then(Value::as_str)
                .map(|mode| WorkerEvent::Activity(WorkerActivity::ModeChanged(mode.into()))),
            "session_info_update" => update
                .get("title")
                .and_then(Value::as_str)
                .map(|title| WorkerEvent::Activity(WorkerActivity::TitleChanged(title.into()))),
            "plan" => {
                let todos = update
                    .get("entries")?
                    .as_array()?
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        json!({"id": index.to_string(), "content": entry.get("content"),
                        "status": entry.get("status"), "priority": entry.get("priority")})
                    })
                    .collect::<Vec<_>>();
                let summary = todos
                    .iter()
                    .map(|todo| {
                        format!(
                            "{}: {}",
                            todo.get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("pending"),
                            todo.get("content")
                                .and_then(Value::as_str)
                                .unwrap_or_default(),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                let id = format!(
                    "plan-{}",
                    self.current_prompt
                        .as_ref()
                        .map(ToString::to_string)
                        .unwrap_or_default()
                );
                if let Some(state) = self.tool_states.get_mut(&id) {
                    state.finished = false;
                }
                self.tool_update(
                    &json!({"toolCallId":id,"title":"Update plan","kind":"other",
                    "status":"completed","rawInput":{"todos":todos},
                    "content":[{"type":"content","content":{"type":"text","text":summary}}]}),
                )
            }
            "user_message_chunk" => {
                serde_json::from_value::<ContentBlock>(update.get("content")?.clone()).ok()?;
                if self.next_steer.is_none() {
                    self.acknowledge_current_prompt_started();
                }
                self.events.pop_front()
            }
            "agent_message_chunk" => {
                let text = content_text(update.get("content")?)?;
                self.output.push_str(&text);
                Some(WorkerEvent::Activity(WorkerActivity::TextDelta {
                    content_index: usize::from(self.thought_started),
                    delta: text,
                }))
            }
            "agent_thought_chunk" => {
                let text = content_text(update.get("content")?)?;
                self.thought_started = true;
                Some(WorkerEvent::Activity(WorkerActivity::ThinkingDelta {
                    content_index: 0,
                    delta: text,
                }))
            }
            "tool_call" | "tool_call_update" => self.tool_update(update),
            "usage_update" => usage_update(update)
                .map(WorkerActivity::Usage)
                .map(WorkerEvent::Activity),
            "available_commands_update" => commands_from_value(update).map(|commands| {
                WorkerEvent::Activity(WorkerActivity::CommandsChanged { commands })
            }),
            "config_option_update" => {
                update.get("configOptions")?.as_array()?;
                self.refresh_configuration(update);
                self.events.pop_front()
            }
            _ => {
                log_bad_acp_message(
                    self.profile.name,
                    "session/update",
                    &params,
                    "unmapped same-session update",
                );
                None
            }
        }
    }

    fn tool_update(&mut self, update: &Value) -> Option<WorkerEvent> {
        let id = update.get("toolCallId")?.as_str()?.to_owned();
        let mut emitted = VecDeque::new();
        {
            let state = self.tool_states.entry(id.clone()).or_default();
            let metadata_changed = merge_tool_metadata(&mut state.metadata, update);
            let args_changed = if metadata_changed {
                let args = tool_args(&state.metadata);
                if state.args != args {
                    state.args = args;
                    true
                } else {
                    false
                }
            } else {
                false
            };

            if !state.started {
                state.started = true;
                let title = state.metadata.title.as_deref().unwrap_or("tool");
                let native = state.metadata.native.as_ref().unwrap_or(update);
                state.name = normalize_tool_name(native, title);
                emitted.push_back(WorkerEvent::Activity(WorkerActivity::ToolStarted {
                    id: id.clone(),
                    name: state.name.clone(),
                    args: state.args.clone(),
                    metadata: state.metadata.clone(),
                }));
            } else if metadata_changed {
                emitted.push_back(WorkerEvent::Activity(WorkerActivity::ToolMetadataChanged {
                    id: id.clone(),
                    args: args_changed.then(|| state.args.clone()),
                    metadata: state.metadata.clone(),
                }));
            }

            let status = update.get("status").and_then(Value::as_str);
            if matches!(status, Some("completed" | "failed")) && !state.finished {
                state.finished = true;
                emitted.push_back(WorkerEvent::Activity(WorkerActivity::ToolFinished {
                    id: id.clone(),
                    result: tool_result(&state.metadata, update),
                    is_error: status == Some("failed")
                        || tool_result_is_error(&state.metadata, update),
                }));
            } else if !state.finished
                && let Some(content) = update.get("content").or_else(|| update.get("rawOutput"))
            {
                emitted.push_back(WorkerEvent::Activity(WorkerActivity::ToolUpdated {
                    id: id.clone(),
                    content: normalize_content(content),
                }));
            }
        }
        let first = emitted.pop_front();
        self.events.extend(emitted);
        first
    }

    fn permission_request(&mut self, id: &AcpRequestId, params: &Value) -> Option<WorkerEvent> {
        if params.get("sessionId").and_then(Value::as_str) != Some(&self.session_id) {
            return None;
        }
        let options = params.get("options")?.as_array()?;
        let input_id = id.to_string();
        let choices = options
            .iter()
            .filter_map(|option| {
                let id = option
                    .get("optionId")
                    .or_else(|| option.get("id"))
                    .and_then(Value::as_str)?;
                let label = option
                    .get("name")
                    .or_else(|| option.get("label"))
                    .and_then(Value::as_str)
                    .unwrap_or(id);
                Some((label.to_owned(), id.to_owned()))
            })
            .collect::<Vec<_>>();
        let labels = choices
            .iter()
            .map(|(label, _)| label.clone())
            .collect::<Vec<_>>();
        let option_ids = choices.into_iter().collect();
        let allow_option = find_permission_option(options, true);
        let reject_option = find_permission_option(options, false);
        self.pending_inputs.insert(
            input_id.clone(),
            PendingInput {
                request: id.clone(),
                kind: PendingInputKind::Permission {
                    option_ids,
                    allow_option,
                    reject_option,
                },
            },
        );
        let title = params
            .pointer("/toolCall/title")
            .or_else(|| params.get("title"))
            .and_then(Value::as_str)
            .unwrap_or("Agent requests permission");
        Some(WorkerEvent::NeedsInput(WorkerInput {
            id: input_id,
            prompt: title.into(),
            options: if labels.is_empty() {
                vec!["Allow".into(), "Decline".into()]
            } else {
                labels
            },
            secret: false,
        }))
    }

    fn mcp_confirmation(&mut self, id: &AcpRequestId, params: &Value) -> Option<WorkerEvent> {
        if params["sessionId"].as_str() != Some(&self.session_id) {
            return None;
        }
        if let Some(form) = super::elicitation::Form::parse(id.to_string(), params) {
            let request = form.request.clone();
            self.pending_inputs.insert(
                request.id.clone(),
                PendingInput {
                    request: id.clone(),
                    kind: PendingInputKind::Form(form),
                },
            );
            return Some(WorkerEvent::QuestionsRequested(request));
        }
        let confirmation =
            super::super::mcp_confirmation::Confirmation::parse(self.profile.name, params).ok()?;
        let options = confirmation.options();
        let prompt = confirmation.prompt.clone();
        let input_id = id.to_string();
        self.pending_inputs.insert(
            input_id.clone(),
            PendingInput {
                request: id.clone(),
                kind: PendingInputKind::McpConfirmation(confirmation),
            },
        );
        Some(WorkerEvent::NeedsInput(WorkerInput {
            id: input_id,
            prompt,
            options,
            secret: false,
        }))
    }

    fn cursor_request(
        &mut self,
        id: &AcpRequestId,
        method: &str,
        params: &Value,
    ) -> Option<WorkerEvent> {
        if self.profile.backend != Backend::Cursor {
            return None;
        }
        let (input, kind) = match super::cursor_extension::request(method, params)? {
            super::cursor_extension::CursorRequest::Questions { title, questions } => {
                let input =
                    super::cursor_extension::question_input(id, &title, questions.first()?, 0, 0);
                (
                    input,
                    PendingInputKind::CursorQuestions {
                        title,
                        questions,
                        index: 0,
                        option_index: 0,
                        selected: Vec::new(),
                        answers: Vec::new(),
                    },
                )
            }
            super::cursor_extension::CursorRequest::Plan { prompt } => (
                super::cursor_extension::plan_input(id, prompt),
                PendingInputKind::CursorPlan,
            ),
        };
        self.pending_inputs.insert(
            input.id.clone(),
            PendingInput {
                request: id.clone(),
                kind,
            },
        );
        Some(WorkerEvent::NeedsInput(input))
    }

    fn cursor_notification(&mut self, method: &str, params: &Value) -> Option<WorkerEvent> {
        if self.profile.backend != Backend::Cursor {
            return None;
        }
        let (started, finished) = super::cursor_extension::notification(method, params)?;
        self.events.push_back(finished);
        Some(started)
    }

    fn reject_request(&mut self, id: &AcpRequestId) -> Result<(), String> {
        self.connection
            .respond(id, json!({"outcome": {"outcome": "cancelled"}}))
    }

    fn acknowledge_current_prompt_started(&mut self) {
        if self.current_prompt.is_none() || self.compact.is_some() {
            return;
        }
        self.current_inputs
            .acknowledge(&mut self.prompt_acks, &mut self.events);
    }

    fn acknowledge_current_prompt_before(&mut self, event: WorkerEvent) -> WorkerEvent {
        let deferred = std::mem::take(&mut self.events);
        self.acknowledge_current_prompt_started();
        self.events.push_back(event);
        self.events.extend(deferred);
        self.events
            .pop_front()
            .expect("the translated ACP event was queued")
    }

    fn reject_inputs(&mut self, inputs: Vec<PendingPrompt>, error: crate::PromptRejection) {
        PromptBatch::from(inputs).reject(error, &mut self.prompt_acks);
    }

    fn mark_current_prompt_unknown(&mut self, error: &str) {
        self.current_inputs.mark_unknown(error, &mut self.events);
    }

    fn cancel_pending_inputs(&mut self) -> Result<(), String> {
        let mut first_error = None;
        for pending in self.pending_inputs.drain().map(|(_, pending)| pending) {
            let result = match pending.kind {
                PendingInputKind::Form(_) | PendingInputKind::McpConfirmation(_) => {
                    json!({"action":"cancel"})
                }
                _ => json!({"outcome": {"outcome": "cancelled"}}),
            };
            if let Err(error) = self.connection.respond(&pending.request, result)
                && first_error.is_none()
            {
                first_error = Some(error);
            }
        }
        match self
            .connection
            .notify("session/cancel", json!({"sessionId": self.session_id}))
        {
            Err(error) => Err(error),
            Ok(()) => first_error.map_or(Ok(()), Err),
        }
    }

    fn start_waiting_handoff(&mut self, completed: &AcpRequestId) {
        let Some(handoff) = self.handoff.take() else {
            return;
        };
        if handoff.interrupted_prompt != *completed {
            self.handoff = Some(handoff);
            return;
        }
        if let Err(error) = self.start_prompt_request(handoff.inputs.clone()) {
            self.reject_inputs(handoff.inputs, error.as_str().into());
            self.events.push_back(WorkerEvent::Failed(error));
        }
    }

    fn take_next_prompt_batch(&mut self) -> Vec<PendingPrompt> {
        // agy interprets a slash command at the start of the entire request.
        let Some(index) = self
            .queued_prompts
            .iter()
            .position(|input| self.is_compact(input))
        else {
            return self.queued_prompts.take_all();
        };
        (0..index.max(1))
            .filter_map(|_| self.queued_prompts.pop())
            .collect()
    }

    fn start_next_queued_prompt(&mut self) {
        while let Some(steer) = self.waiting_steers.pop_front() {
            match self.start_prompt_request(vec![steer.clone()]) {
                Ok(()) => return,
                Err(error) => self.reject_unsent_steer(steer, error),
            }
        }
        if self.queued_prompts.is_empty() {
            if let Some(identity) = &self.caller_identity {
                identity.set_activity(WorkerActivityState::Idle);
            }
            return;
        }
        let inputs = self.take_next_prompt_batch();
        if let Err(error) = self.start_prompt_request(inputs.clone()) {
            self.reject_inputs(inputs, error.as_str().into());
            self.events.push_back(WorkerEvent::Failed(error));
        }
    }

    fn update_proves_prompt_execution(params: &Value) -> bool {
        matches!(
            params
                .pointer("/update/sessionUpdate")
                .and_then(Value::as_str),
            Some(
                "agent_message_chunk"
                    | "agent_thought_chunk"
                    | "tool_call"
                    | "tool_call_update"
                    | "plan"
            )
        )
    }

    fn prompt_stop_reason_is_receipt(stop_reason: &str) -> bool {
        matches!(
            stop_reason,
            "end_turn" | "max_tokens" | "max_turn_requests" | "refusal"
        )
    }

    fn record_prompt_result(&mut self, id: AcpRequestId, result: Value) {
        if self.pending_prompt_result.as_ref() == Some(&id) {
            return;
        }
        if self
            .cancel_deadline
            .as_ref()
            .is_some_and(|(cancelled, _)| cancelled == &id)
            && self.next_steer.is_none()
        {
            self.cancel_deadline = None;
        }
        self.post_reply_frames = 0;
        self.reply_deadline = Some(Instant::now() + POST_REPLY_TIMEOUT);
        let stop_reason = result.get("stopReason").and_then(Value::as_str);
        if let Some(compact) = self.compact.take() {
            let activity = match stop_reason {
                Some("end_turn") => WorkerActivity::ManualCompactionEnded {
                    confirmed: compact
                        .previous_checkpoint
                        .zip(self.latest_checkpoint())
                        .is_some_and(|(before, after)| after > before),
                },
                Some("cancelled") => WorkerActivity::CompactionFinished {
                    aborted: true,
                    error: None,
                },
                reason => WorkerActivity::CompactionFinished {
                    aborted: false,
                    error: Some(format!(
                        "Antigravity stopped with {}",
                        reason.unwrap_or("no stop reason")
                    )),
                },
            };
            self.acknowledge_current_prompt_started();
            self.events.push_back(WorkerEvent::Activity(activity));
            self.advance_after_prompt_reply(id);
            return;
        }
        match stop_reason {
            Some("cancelled") => self
                .mark_current_prompt_unknown("ACP prompt stopped before delivery acknowledgement"),
            Some(stop_reason) if Self::prompt_stop_reason_is_receipt(stop_reason) => {
                if self.current_inputs.is_delivered() || self.current_is_steer {
                    self.acknowledge_current_prompt_started();
                } else {
                    self.mark_current_prompt_unknown(
                        "ACP prompt stopped without model delivery evidence",
                    );
                }
            }
            invalid => {
                let detail = invalid.map_or_else(
                    || "response has no stop reason".to_owned(),
                    |reason| format!("response has invalid stop reason: {reason}"),
                );
                self.mark_current_prompt_unknown("ACP prompt response has no delivery receipt");
                self.events.push_back(WorkerEvent::RequestFailed {
                    operation: "ACP prompt".into(),
                    error: detail,
                });
            }
        }
        self.advance_after_prompt_reply(id);
    }

    fn advance_after_prompt_reply(&mut self, id: AcpRequestId) {
        // agy ends the previous RPC when a steer takes over the stream.
        if let Some((next_id, inputs)) = self.next_steer.take() {
            if let Some((cancelled, _)) = &mut self.cancel_deadline {
                *cancelled = next_id.clone();
            }
            self.current_prompt = Some(next_id);
            self.current_inputs = inputs;
            self.current_is_steer = true;
            self.post_reply_frames = 0;
            self.reply_deadline = None;
        } else {
            self.pending_prompt_result = Some(id);
        }
    }

    fn finish_current_prompt(&mut self, id: &AcpRequestId) {
        if self
            .cancel_deadline
            .as_ref()
            .is_some_and(|(cancelled, _)| cancelled == id)
        {
            self.cancel_deadline = None;
        }
        self.current_prompt = None;
        self.current_inputs = PromptBatch::default();
        self.pending_prompt_result = None;
        self.post_reply_frames = 0;
        self.reply_deadline = None;
        if self.handoff.is_some() {
            self.start_waiting_handoff(id);
        } else {
            self.start_next_queued_prompt();
        }
    }

    fn settle_prompt_if_idle(&mut self) -> Option<WorkerEvent> {
        self.pending_prompt_result.as_ref()?;
        self.mark_current_prompt_unknown("ACP prompt stopped without model delivery evidence");
        if let Some(event) = self.events.pop_front() {
            return Some(event);
        }
        let id = self.pending_prompt_result.take()?;
        let event = self.finish_observed_turn();
        self.finish_current_prompt(&id);
        Some(event)
    }

    fn is_waited_command_completion(&self, params: &Value) -> bool {
        let update = &params["update"];
        self.profile.backend == Backend::Antigravity
            && self.pending_prompt_result.is_some()
            && params["sessionId"].as_str() == Some(self.session_id.as_str())
            && update["sessionUpdate"] == "tool_call_update"
            && matches!(update["status"].as_str(), Some("completed" | "failed"))
            && update["toolCallId"]
                .as_str()
                .and_then(|id| self.tool_states.get(id))
                .is_some_and(ToolState::waiting_command)
    }

    fn finish_observed_turn(&mut self) -> WorkerEvent {
        self.thought_started = false;
        let output = std::mem::take(&mut self.output);
        if self.profile.backend == Backend::Antigravity
            && self.tool_states.values().any(ToolState::waiting_command)
        {
            self.background_turn = BackgroundTurn::Waiting;
            WorkerEvent::Waiting
        } else {
            self.background_turn = if matches!(self.background_turn, BackgroundTurn::Running(_)) {
                BackgroundTurn::Quiet
            } else {
                BackgroundTurn::None
            };
            if self.profile.backend == Backend::Antigravity {
                crate::accounts::publish_account_event(crate::accounts::AccountEvent::LimitsStale {
                    backend: Backend::Antigravity,
                    profile_id: self.profile_id.clone(),
                });
            }
            WorkerEvent::Settled { output }
        }
    }

    fn observe_background_update(&mut self, event: &WorkerEvent) -> bool {
        let WorkerEvent::Activity(activity) = event else {
            return false;
        };
        if matches!(self.background_turn, BackgroundTurn::None) {
            return false;
        }
        let reply = match activity {
            WorkerActivity::TextDelta { delta, .. } if !delta.is_empty() => BackgroundReply::Text,
            WorkerActivity::ThinkingDelta { .. } | WorkerActivity::ToolStarted { .. } => {
                BackgroundReply::Working
            }
            WorkerActivity::Usage(_)
                if matches!(
                    self.background_turn,
                    BackgroundTurn::Running(BackgroundReply::Text)
                ) =>
            {
                // Antigravity sends usage after unsolicited text. Wait briefly for any
                // following tool calls because there is no prompt response to end this turn.
                let deadline = Instant::now() + BACKGROUND_REPLY_GRACE;
                let deadline = self
                    .wake_at(deadline, "acp-background-reply")
                    .map_or_else(|_| Instant::now(), |()| deadline);
                BackgroundReply::Draining(deadline)
            }
            _ => return false,
        };
        let started = !matches!(self.background_turn, BackgroundTurn::Running(_));
        self.background_turn = BackgroundTurn::Running(reply);
        if started && let Some(identity) = &self.caller_identity {
            identity.set_activity(WorkerActivityState::Working);
        }
        started
    }

    fn wake_at(&self, deadline: Instant, name: &str) -> std::io::Result<()> {
        if let Some(wake) = self.wake.clone() {
            thread::Builder::new().name(name.into()).spawn(move || {
                thread::sleep(deadline.saturating_duration_since(Instant::now()));
                wake.unpark();
            })?;
        }
        Ok(())
    }

    fn settle_background_reply(&mut self, now: Instant) -> Option<WorkerEvent> {
        if !matches!(
            self.background_turn,
            BackgroundTurn::Running(BackgroundReply::Draining(deadline)) if now >= deadline
        ) || self.tool_states.values().any(|tool| {
            !tool.finished
                && tool.antigravity_command() != Some(AntigravityCommand::Daemon)
                && !tool.waiting_command()
        }) || !self.pending_inputs.is_empty()
        {
            return None;
        }
        if let Some(identity) = &self.caller_identity {
            identity.set_activity(WorkerActivityState::Idle);
        }
        Some(self.finish_observed_turn())
    }

    fn cancel_is_overdue(&self) -> bool {
        self.cancel_deadline.as_ref().is_some_and(|(id, deadline)| {
            self.current_prompt.as_ref() == Some(id) && Instant::now() >= *deadline
        })
    }

    fn fail_stalled_prompt(&mut self, reason: &str) -> WorkerEvent {
        self.cancel_deadline = None;
        let stopped = match self.child.try_wait() {
            Ok(Some(_)) => Ok(()),
            Ok(None) => self
                .child
                .kill()
                .and_then(|_| self.child.wait().map(|_| ())),
            Err(error) => Err(error),
        };
        let error = match stopped {
            Ok(()) => format!(
                "{} ACP {reason}; agent process terminated",
                self.profile.name
            ),
            Err(error) => format!(
                "{} ACP {reason}; could not terminate agent: {error}",
                self.profile.name
            ),
        };
        WorkerEvent::Failed(error)
    }
}

impl WorkerSession for AcpWorkerSession {
    fn has_exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    fn retain_inbox(&self) -> Result<Option<Box<dyn crate::SessionInbox>>, String> {
        self.caller_identity
            .as_ref()
            .map_or(Ok(None), |caller| caller.retain_inbox())
    }

    fn can_retire(&self) -> bool {
        self.current_prompt.is_none()
            && matches!(
                self.background_turn,
                BackgroundTurn::None | BackgroundTurn::Quiet
            )
            && self.next_steer.is_none()
            && self.waiting_steers.is_empty()
            && self.current_inputs.is_empty()
            && self.queued_prompts.is_empty()
            && self.handoff.is_none()
            && self.pending_inputs.is_empty()
            && self.tool_states.values().all(|tool| tool.finished)
            && self.peer_messages.is_empty()
            && self.events.is_empty()
            && self.prompt_acks.is_empty()
            && self.pending_prompt_result.is_none()
            && self.cancel_deadline.is_none()
            && self
                .caller_identity
                .as_ref()
                .is_none_or(|caller| !caller.has_pending_messages())
    }

    fn tracks_prompt_delivery(&self, _mode: WorkerSendMode) -> bool {
        true
    }

    fn send(&mut self, message: String, mode: WorkerSendMode) -> Result<(), String> {
        self.send_with_images(message, mode, Vec::new())
    }

    fn send_with_images(
        &mut self,
        message: String,
        mode: WorkerSendMode,
        images: Vec<crate::extensions::PromptImage>,
    ) -> Result<(), String> {
        self.admit(PendingPrompt {
            mode,
            message,
            images,
            submission_id: None,
        })
    }

    fn submit_prompt(
        &mut self,
        id: String,
        message: String,
        mode: WorkerSendMode,
        images: Vec<crate::extensions::PromptImage>,
    ) -> Result<bool, crate::PromptRejection> {
        self.admit(PendingPrompt {
            mode,
            message,
            images,
            submission_id: Some(id),
        })?;
        Ok(false)
    }

    fn poll_prompt_ack(&mut self) -> Option<(String, Result<(), crate::PromptRejection>)> {
        self.prompt_acks.pop()
    }

    fn respond_questions(&mut self, response: crate::QuestionResponse) -> Result<(), String> {
        let Some(PendingInput {
            request,
            kind: PendingInputKind::Form(form),
        }) = self.pending_inputs.get(&response.id)
        else {
            return Err("Unknown ACP form".into());
        };
        let result = match form.reply(&response) {
            Ok(result) => result,
            Err(error) => {
                self.events
                    .push_back(WorkerEvent::QuestionsRequested(form.request.clone()));
                return Err(error);
            }
        };
        self.connection.respond(request, result)?;
        self.pending_inputs.remove(&response.id);
        Ok(())
    }

    fn respond(&mut self, response: WorkerInputResponse) -> Result<(), String> {
        if let Some(PendingInput {
            kind: PendingInputKind::Form(_),
            ..
        }) = self.pending_inputs.get(&response.id)
        {
            if response.cancel {
                return self.respond_questions(crate::QuestionResponse {
                    id: response.id,
                    answers: Default::default(),
                    cancelled: true,
                });
            }
            return Err("ACP form requires structured answers".into());
        }
        let pending = self
            .pending_inputs
            .remove(&response.id)
            .ok_or_else(|| format!("unknown ACP interaction: {}", response.id))?;
        let PendingInput { request, kind } = pending;
        let result = match kind {
            PendingInputKind::Form(_) => unreachable!("handled above"),
            PendingInputKind::McpConfirmation(confirmation) => {
                confirmation.reply(response.value.as_deref(), response.cancel)
            }
            PendingInputKind::Permission {
                option_ids,
                allow_option,
                reject_option,
            } => {
                if response.cancel {
                    json!({"outcome": {"outcome": "cancelled"}})
                } else {
                    let value = response.value.as_deref().unwrap_or_default();
                    let option_id = option_ids.get(value).cloned().or_else(|| {
                        if is_acceptance(value) {
                            allow_option
                        } else {
                            reject_option
                        }
                    });
                    let option_id = option_id.ok_or_else(|| {
                        "ACP permission response has no matching option".to_owned()
                    })?;
                    json!({"outcome": {"outcome": "selected", "optionId": option_id}})
                }
            }
            PendingInputKind::CursorPlan => {
                let outcome = if response.cancel {
                    json!({"outcome": "cancelled"})
                } else if is_acceptance(response.value.as_deref().unwrap_or_default()) {
                    json!({"outcome": "accepted"})
                } else {
                    json!({"outcome": "rejected"})
                };
                json!({"outcome": outcome})
            }
            PendingInputKind::CursorQuestions {
                title,
                questions,
                index,
                option_index,
                mut selected,
                mut answers,
            } => {
                if response.cancel {
                    json!({"outcome": {"outcome": "cancelled"}})
                } else {
                    let question = questions
                        .get(index)
                        .ok_or_else(|| "Cursor question index is invalid".to_owned())?;
                    let value = response.value.as_deref().unwrap_or_default();
                    if question.allow_multiple {
                        if is_acceptance(value) {
                            selected.push(question.options[option_index].1.clone());
                        }
                        let next_option = option_index + 1;
                        if next_option < question.options.len() {
                            let input = super::cursor_extension::question_input(
                                &request,
                                &title,
                                question,
                                index,
                                next_option,
                            );
                            self.pending_inputs.insert(
                                input.id.clone(),
                                PendingInput {
                                    request,
                                    kind: PendingInputKind::CursorQuestions {
                                        title,
                                        questions,
                                        index,
                                        option_index: next_option,
                                        selected,
                                        answers,
                                    },
                                },
                            );
                            self.events.push_back(WorkerEvent::NeedsInput(input));
                            return Ok(());
                        }
                    } else {
                        selected.push(
                            question
                                .options
                                .iter()
                                .find(|(label, id)| label == value || id == value)
                                .map(|(_, id)| id.clone())
                                .ok_or_else(|| {
                                    "Cursor question response has no matching option".to_owned()
                                })?,
                        );
                    }
                    answers.push(json!({
                        "questionId": question.id,
                        "selectedOptionIds": selected,
                    }));
                    let next = index + 1;
                    if let Some(question) = questions.get(next) {
                        let input = super::cursor_extension::question_input(
                            &request, &title, question, next, 0,
                        );
                        self.pending_inputs.insert(
                            input.id.clone(),
                            PendingInput {
                                request,
                                kind: PendingInputKind::CursorQuestions {
                                    title,
                                    questions,
                                    index: next,
                                    option_index: 0,
                                    selected: Vec::new(),
                                    answers,
                                },
                            },
                        );
                        self.events.push_back(WorkerEvent::NeedsInput(input));
                        return Ok(());
                    }
                    json!({"outcome": {"outcome": "answered", "answers": answers}})
                }
            }
        };
        self.connection.respond(&request, result)
    }

    fn abort(&mut self) -> Result<(), String> {
        let mut unsent = self.queued_prompts.take_all();
        unsent.extend(self.waiting_steers.drain(..));
        PromptBatch::from(unsent).reject(
            "Prompt cancelled before delivery".into(),
            &mut self.prompt_acks,
        );
        if let Some(handoff) = self.handoff.take() {
            self.reject_inputs(handoff.inputs, "Prompt cancelled before delivery".into());
        }
        if self.current_prompt.is_some() {
            if self.cancel_deadline.is_none() {
                let deadline = Instant::now() + CANCEL_TIMEOUT;
                self.cancel_deadline = self.current_prompt.clone().map(|id| (id, deadline));
                self.cancel_overdue_frames = 0;
                self.wake_at(deadline, "acp-cancel-deadline")
                    .map_err(|error| format!("schedule ACP cancel deadline: {error}"))?;
            }
        }
        if self.current_prompt.is_some()
            || matches!(self.background_turn, BackgroundTurn::Running(_))
        {
            self.cancel_pending_inputs()?;
        }
        Ok(())
    }

    fn apply_steering(&mut self) -> Result<(), String> {
        if self.handoff.is_some() || self.queued_prompts.is_empty() {
            return Ok(());
        }
        let inputs = self.take_next_prompt_batch();
        let Some(interrupted_prompt) = self.current_prompt.clone() else {
            self.start_prompt_request(inputs)?;
            return Ok(());
        };
        if self.features.native_steer && self.cancel_deadline.is_none() {
            self.waiting_steers.extend(inputs);
            self.dispatch_next_steer();
            return Ok(());
        }
        self.handoff = Some(Handoff {
            interrupted_prompt,
            inputs,
        });
        self.cancel_pending_inputs()
    }

    fn compact(&mut self) -> Result<(), String> {
        if self.profile.backend == Backend::Antigravity {
            return self.send("/compact".into(), WorkerSendMode::Prompt);
        }
        Err(format!(
            "{} does not expose ACP compaction",
            self.profile.name
        ))
    }

    fn rename(&mut self, name: &str) -> Result<(), String> {
        if self.profile.backend == Backend::Cursor {
            crate::adapter::cursor::rename_session(&self.session_id, name)
        } else {
            Err(format!(
                "{} does not expose ACP session naming",
                self.profile.name
            ))
        }
    }

    fn select_model(&mut self, _provider: &str, model: &str) -> Result<(), String> {
        let service_tier = self.config_ids.selected_service_tier.clone();
        let Some(config_id) = self.config_ids.model.clone() else {
            self.request_and_wait(
                "session/set_model",
                json!({"sessionId":self.session_id,"modelId":model}),
            )?;
            self.config_ids.selected_model = Some(model.into());
            self.sync_caller_selection();
            return Ok(());
        };
        let selection = self.config_ids.selections.get(model).cloned();
        let base = selection
            .as_ref()
            .map_or(model, |selection| selection.model.as_str());
        self.set_config_option(&config_id, base)?;
        if let Some(selection) = selection {
            for (config_id, value) in selection.parameters {
                self.set_config_option(&config_id, &value)?;
            }
        }
        if let Some(tier) = service_tier
            && self.config_ids.service_tiers.contains(&tier)
        {
            self.select_service_tier(&tier)?;
        }
        self.config_ids.selected_model = Some(model.into());
        self.sync_caller_selection();
        Ok(())
    }

    fn select_effort(&mut self, effort: &str) -> Result<(), String> {
        let config_id = self.config_ids.effort.clone().ok_or_else(|| {
            format!(
                "{} did not advertise an ACP effort option",
                self.profile.name
            )
        })?;
        self.set_config_option(&config_id, effort)?;
        if let Some(identity) = &self.caller_identity {
            identity.set_effort(Some(effort));
        }
        Ok(())
    }

    fn model_selection(&self) -> Option<crate::WorkerModelSelection> {
        Some(crate::WorkerModelSelection {
            model: self
                .config_ids
                .selected_model
                .clone()
                .map(|model| (self.profile.backend.into(), model)),
            effort: self
                .config_ids
                .effort
                .as_ref()
                .and_then(|id| self.config_ids.current.get(id))
                .cloned(),
        })
    }

    fn select_service_tier(&mut self, tier: &str) -> Result<(), String> {
        if !self
            .config_ids
            .service_tiers
            .iter()
            .any(|option| option == tier)
        {
            return Err(format!(
                "Service tier is not available for this model: {tier}"
            ));
        }
        let config_id = self
            .config_ids
            .service_tier
            .clone()
            .ok_or("Agent did not advertise a service tier option")?;
        let value = super::configuration::CURSOR_SERVICE_TIERS
            .iter()
            .find(|(candidate, _)| *candidate == tier)
            .map(|(_, value)| *value)
            .ok_or_else(|| format!("Unknown service tier: {tier}"))?;
        self.set_config_option(&config_id, value)
    }

    fn select_mode(&mut self, mode: &str) -> Result<(), String> {
        if let Some(config_id) = self.config_ids.mode.clone() {
            self.set_config_option(&config_id, mode)
        } else {
            self.request_and_wait(
                "session/set_mode",
                json!({"sessionId": self.session_id, "modeId": mode}),
            )
        }
    }

    fn poll(&mut self) -> Option<WorkerEvent> {
        if let Some(event) = self.events.pop_front() {
            return Some(event);
        }
        if let Some(identity) = &self.caller_identity
            && let Some(message) = identity.try_recv()
        {
            self.peer_messages.push_back(message);
        }
        if self.current_prompt.is_none()
            && !self.peer_messages.is_empty()
            && self
                .caller_identity
                .as_ref()
                .is_none_or(|identity| identity.try_activate())
            && let Some(message) = self.peer_messages.pop_front()
        {
            if let Err(error) = self.send_peer_message(&message, WorkerSendMode::Prompt) {
                return Some(WorkerEvent::Failed(error));
            }
        }
        loop {
            if let Some(event) = self.events.pop_front() {
                return Some(event);
            }
            self.dispatch_next_steer();
            if self.pending_prompt_result.is_some()
                && self.post_reply_frames >= POST_REPLY_DRAIN_LIMIT
            {
                return Some(self.fail_stalled_prompt("kept sending updates after a prompt reply"));
            }
            if self.cancel_is_overdue() && self.cancel_overdue_frames >= CANCEL_OVERDUE_FRAME_LIMIT
            {
                return Some(self.fail_stalled_prompt("cancellation timed out"));
            }
            let Some(incoming) = self.connection.poll() else {
                if self.cancel_is_overdue() {
                    return Some(self.fail_stalled_prompt("cancellation timed out"));
                }
                if let Some(event) = self.events.pop_front() {
                    return Some(event);
                }
                return self
                    .settle_prompt_if_idle()
                    .or_else(|| self.settle_background_reply(Instant::now()));
            };
            if self.cancel_is_overdue() {
                self.cancel_overdue_frames += 1;
            }
            if self.pending_prompt_result.is_some() {
                self.post_reply_frames += 1;
                if self
                    .reply_deadline
                    .is_some_and(|deadline| Instant::now() >= deadline)
                {
                    self.post_reply_frames = POST_REPLY_DRAIN_LIMIT;
                }
            }
            match incoming {
                Ok(AcpInbound::Response { id, result })
                    if self.current_prompt.as_ref() == Some(&id) =>
                {
                    self.record_prompt_result(id, result);
                    continue;
                }
                Ok(AcpInbound::Response { id, result }) => {
                    if self
                        .next_steer
                        .as_ref()
                        .is_some_and(|(next, _)| next == &id)
                    {
                        if result["stopReason"]
                            .as_str()
                            .is_some_and(Self::prompt_stop_reason_is_receipt)
                        {
                            self.advance_after_prompt_reply(id.clone());
                            self.record_prompt_result(id, result);
                        } else {
                            let (_, mut batch) = self.next_steer.take().expect("matching steer");
                            batch.mark_unknown(
                                "ACP steering stopped without acknowledgement",
                                &mut self.events,
                            );
                        }
                    }
                }
                Ok(AcpInbound::Error { id, rejection }) => {
                    if self
                        .next_steer
                        .as_ref()
                        .is_some_and(|(next, _)| next == &id)
                    {
                        let (_, batch) = self.next_steer.take().expect("matching steer");
                        batch.reject(rejection, &mut self.prompt_acks);
                        continue;
                    }
                    if self.pending_prompt_result.as_ref() == Some(&id) {
                        continue;
                    }
                    let rejected_current_prompt = self.current_prompt.as_ref() == Some(&id);
                    if rejected_current_prompt {
                        if self.compact.take().is_some() {
                            self.events.push_back(WorkerEvent::Activity(
                                WorkerActivity::CompactionFinished {
                                    aborted: false,
                                    error: Some(rejection.to_string()),
                                },
                            ));
                        }
                        let inputs = std::mem::take(&mut self.current_inputs);
                        inputs.reject(rejection, &mut self.prompt_acks);
                        self.advance_after_prompt_reply(id);
                        continue;
                    }
                    if self.features.native_steer {
                        continue;
                    }
                    return Some(WorkerEvent::Failed(format!(
                        "{} ACP error: {rejection}",
                        self.profile.name
                    )));
                }
                Ok(AcpInbound::Notification { method, params }) => {
                    if method == "session/update" {
                        // The command can finish while updates for the prompt reply are draining.
                        // Close that prompt before consuming the result that wakes the agent.
                        if self.is_waited_command_completion(&params)
                            && let Some(event) = self.settle_prompt_if_idle()
                        {
                            self.connection
                                .put_back(AcpInbound::Notification { method, params });
                            return Some(event);
                        }
                        let proves_execution = Self::update_proves_prompt_execution(&params);
                        if let Some(event) = self.update(params) {
                            if self.observe_background_update(&event) {
                                self.events.push_front(event);
                                return Some(WorkerEvent::Started);
                            }
                            if proves_execution {
                                return Some(self.acknowledge_current_prompt_before(event));
                            }
                            return Some(event);
                        }
                    } else if let Some(event) = self.cursor_notification(&method, &params) {
                        return Some(self.acknowledge_current_prompt_before(event));
                    } else {
                        log_bad_acp_message(
                            self.profile.name,
                            &method,
                            &params,
                            "unmapped notification",
                        );
                    }
                }
                Ok(AcpInbound::AgentRequest { id, method, params }) => {
                    if method == "elicitation/create"
                        && let Some(event) = self.mcp_confirmation(&id, &params)
                    {
                        self.acknowledge_current_prompt_started();
                        return Some(event);
                    }
                    if method == "session/request_permission"
                        && let Some(event) = self.permission_request(&id, &params)
                    {
                        self.acknowledge_current_prompt_started();
                        return Some(event);
                    }
                    if let Some(event) = self.cursor_request(&id, &method, &params) {
                        self.acknowledge_current_prompt_started();
                        return Some(event);
                    }
                    let reason = if method == "session/request_permission" {
                        "malformed permission request"
                    } else {
                        "unsupported agent request"
                    };
                    log_bad_acp_message(self.profile.name, &method, &params, reason);
                    let reply = if method == "elicitation/create" {
                        self.connection.respond(&id, json!({"action":"cancel"}))
                    } else {
                        self.reject_request(&id)
                    };
                    if let Err(error) = reply {
                        return Some(WorkerEvent::Failed(error));
                    }
                }
                Err(error) => return Some(WorkerEvent::Failed(error)),
            }
        }
    }

    fn close(&mut self) -> Result<(), String> {
        let mut errors = Vec::new();
        if (self.features.close || self.profile.backend == Backend::Cursor)
            && self
                .child
                .try_wait()
                .map_err(|error| format!("check {} ACP agent: {error}", self.profile.name))?
                .is_none()
            && let Err(error) = self
                .connection
                .request_blocking("session/close", json!({"sessionId": self.session_id}))
        {
            errors.push(format!("close {} session: {error}", self.profile.name));
        }
        if self
            .child
            .try_wait()
            .map_err(|error| format!("check {} ACP agent: {error}", self.profile.name))?
            .is_none()
            && let Err(error) = self.child.kill()
        {
            errors.push(format!(
                "terminate {} ACP agent: {error}",
                self.profile.name
            ));
        }
        if let Err(error) = self.child.wait() {
            errors.push(format!("reap {} ACP agent: {error}", self.profile.name));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; "))
        }
    }
}

impl Drop for AcpWorkerSession {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn log_bad_acp_message(profile: &str, method: &str, params: &Value, reason: &str) {
    zlog::warn!(
        "{profile} ACP message was not mapped correctly ({reason}): method={method} params={params}"
    );
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
