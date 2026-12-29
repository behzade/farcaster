use std::{
    collections::HashMap,
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, OnceLock, mpsc},
    thread,
    time::{Duration, Instant},
};

use super::super::backend::RequestError;
use serde_json::{Value, json};

use super::{
    AcpProfile,
    connection::AcpConnection,
    events::AcpInbound,
    translate::{
        commands_from_update, merge_tool_metadata, normalize_tool_name, tool_args, tool_metadata,
        tool_result,
    },
    worker::configure_command,
};
use crate::{AgentLaunchConfig, DiscoveredHistory, HarnessAccessMode, ToolMetadata};

use super::super::{child_stderr, main_session};

pub fn list_sessions(profile: &AcpProfile) -> Result<Vec<Value>, String> {
    list_sessions_with_config(profile, &default_catalog_config(profile))
}

pub(in crate::adapter) fn list_sessions_with_config(
    profile: &AcpProfile,
    config: &AgentLaunchConfig,
) -> Result<Vec<Value>, String> {
    let project = std::env::current_dir().map_err(|error| error.to_string())?;
    with_connection_kind(
        profile,
        config,
        &project,
        "listing",
        |connection, _, _, _| {
            let mut sessions = Vec::new();
            let mut cursor = None;
            let mut seen = std::collections::HashSet::new();
            loop {
                let params = cursor
                    .as_ref()
                    .map_or_else(|| json!({}), |cursor: &String| json!({"cursor":cursor}));
                let response = connection.request_blocking("session/list", params)?;
                sessions.extend(
                    response
                        .get("sessions")
                        .and_then(Value::as_array)
                        .ok_or("ACP session/list omitted sessions")?
                        .iter()
                        .cloned(),
                );
                cursor = response
                    .get("nextCursor")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let Some(next) = &cursor else {
                    return Ok(sessions);
                };
                if !seen.insert(next.clone()) || seen.len() > 100 {
                    return Err("ACP session/list returned invalid pagination".into());
                }
            }
        },
    )
}

pub fn load_configuration_with_cleanup(
    profile: &AcpProfile,
    config: &AgentLaunchConfig,
    project: &Path,
    cleanup: impl FnOnce(&str) + Send + 'static,
) -> Result<(main_session::MainSessionMetadata, String), String> {
    with_connection(
        profile,
        config,
        project,
        move |connection, profile, project, catalog_key| {
            let response = connection.request_blocking(
                "session/new",
                json!({"cwd": project.to_string_lossy(), "mcpServers": []}),
            )?;
            let session_id = response
                .get("sessionId")
                .and_then(Value::as_str)
                .ok_or_else(|| format!("{} did not provide an ACP session id", profile.name))?;
            let result = (|| {
                let catalog =
                    super::configuration::model_catalog(connection, profile, catalog_key)?;
                let (mut metadata, _) = super::configuration::metadata(profile, &response, catalog);
                if let Some(commands) = connection
                    .drain_queued()?
                    .iter()
                    .filter_map(|message| commands_from_update(message, session_id))
                    .next_back()
                {
                    metadata.commands = commands;
                }
                Ok::<_, String>(metadata)
            })();
            close_session(connection, session_id);
            cleanup(session_id);
            result.map(|metadata| (metadata, session_id.to_owned()))
        },
    )
}

pub fn load_history(
    profile: &AcpProfile,
    config: &AgentLaunchConfig,
    path: &Path,
    project: &Path,
) -> Result<DiscoveredHistory, String> {
    let locator =
        main_session::external_session_locator(profile.backend, path).ok_or_else(|| {
            format!(
                "invalid {} session locator: {}",
                profile.name,
                path.display()
            )
        })?;
    with_connection_kind(
        profile,
        config,
        project,
        "history",
        move |connection, profile, project, _| {
            let started = Instant::now();
            let response = connection.request_blocking(
                "session/load",
                json!({
                    "sessionId": locator,
                    "cwd": project.to_string_lossy(),
                    "mcpServers": [],
                }),
            )?;
            let queued = connection.drain_queued()?;
            let queued_count = queued.len();
            let history = discovered_history(profile, queued, &response, &locator);
            close_session(connection, &locator);
            zlog::info!(
                "PERF operation=history.acp_load agent={} queued={} messages={} elapsed_ms={:.2}",
                profile.name,
                queued_count,
                history.messages.len(),
                started.elapsed().as_secs_f64() * 1_000.0
            );
            Ok(history)
        },
    )
}

pub(in crate::adapter) fn fork_session(
    profile: &AcpProfile,
    config: &AgentLaunchConfig,
    source_id: &str,
    destination: &Path,
) -> Result<String, String> {
    let source = source_id.to_owned();
    with_connection_kind_with_caps(
        profile,
        config,
        destination,
        "session",
        move |connection, profile, project, _, caps| {
            if !caps.fork {
                return Err(format!(
                    "{} does not advertise ACP session fork; upgrade the CLI",
                    profile.name
                ));
            }
            let response = connection.request_blocking(
                "session/fork",
                json!({
                    "sessionId": source,
                    "cwd": project.to_string_lossy(),
                    "mcpServers": [],
                }),
            )?;
            let new_id = response
                .get("sessionId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| {
                    format!("{} ACP fork did not provide a new session id", profile.name)
                })?
                .to_owned();
            if new_id == source {
                return Err(format!(
                    "{} fork returned the source session id instead of a new session",
                    profile.name
                ));
            }
            close_session(connection, &new_id);
            Ok(new_id)
        },
    )
}

pub(in crate::adapter) fn try_delete_session(
    profile: &AcpProfile,
    config: &AgentLaunchConfig,
    project: &Path,
    session_id: &str,
) -> Result<bool, RequestError> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let id = session_id.to_owned();
    // A catalog timeout can drop the operation's reply while the request is in flight.
    let unconfirmed = Arc::new(AtomicBool::new(false));
    let pending = unconfirmed.clone();
    with_connection_kind_with_caps(
        profile,
        config,
        project,
        "session",
        move |connection, _, _, _, caps| {
            if !caps.delete {
                return Ok(false);
            }
            pending.store(true, Ordering::Release);
            let result = connection.request_checked("session/delete", json!({"sessionId": id}));
            if matches!(result, Err(RequestError::Refused(_))) {
                pending.store(false, Ordering::Release);
            }
            result.map(|_| true).map_err(RequestError::into_message)
        },
    )
    .map_err(|error| {
        if unconfirmed.load(Ordering::Acquire) {
            RequestError::Unconfirmed(error)
        } else {
            RequestError::Refused(error)
        }
    })
}

#[derive(Clone, Copy, Default)]
struct CatalogCapabilities {
    fork: bool,
    delete: bool,
}

impl CatalogCapabilities {
    fn from_initialize(value: &Value) -> Self {
        let enabled = |pointer: &str| {
            value
                .pointer(pointer)
                .is_some_and(|cap| cap.is_object() || cap.as_bool() == Some(true))
        };
        Self {
            fork: enabled("/agentCapabilities/sessionCapabilities/fork")
                || enabled("/agentCapabilities/session_capabilities/fork"),
            delete: enabled("/agentCapabilities/sessionCapabilities/delete")
                || enabled("/agentCapabilities/session_capabilities/delete"),
        }
    }
}

struct CatalogProcess {
    child: Option<Child>,
    connection: Option<AcpConnection>,
    launch: CatalogLaunch,
    capabilities: CatalogCapabilities,
}

impl CatalogProcess {
    fn take_parts(mut self) -> Option<(Child, AcpConnection, CatalogCapabilities)> {
        match (self.child.take(), self.connection.take()) {
            (Some(child), Some(connection)) => Some((child, connection, self.capabilities)),
            (Some(mut child), None) => {
                let _ = child.kill();
                let _ = child.wait();
                None
            }
            _ => None,
        }
    }
}

impl Drop for CatalogProcess {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct CatalogLaunch {
    runtime: super::configuration::AcpRuntimeKey,
}

impl CatalogLaunch {
    fn from_command(command: &Command) -> Self {
        Self {
            runtime: super::configuration::AcpRuntimeKey::from_command(command),
        }
    }
}

fn catalog_is_reusable(existing: &CatalogLaunch, requested: &CatalogLaunch, running: bool) -> bool {
    running && existing == requested
}

type CatalogKey = (crate::Backend, &'static str);
type CatalogSlot = Arc<Mutex<Option<CatalogProcess>>>;

fn catalog_processes() -> &'static Mutex<HashMap<CatalogKey, CatalogSlot>> {
    static PROCESSES: OnceLock<Mutex<HashMap<CatalogKey, CatalogSlot>>> = OnceLock::new();
    PROCESSES.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(in crate::adapter) fn invalidate_processes(backend: crate::Backend) {
    if let Ok(mut processes) = catalog_processes().lock() {
        processes.retain(|(owner, _), _| *owner != backend);
    }
}

fn with_connection<T: Send + 'static>(
    profile: &AcpProfile,
    config: &AgentLaunchConfig,
    project: &Path,
    operation: impl FnOnce(
        &mut AcpConnection,
        &AcpProfile,
        &Path,
        &super::configuration::AcpRuntimeKey,
    ) -> Result<T, String>
    + Send
    + 'static,
) -> Result<T, String> {
    with_connection_kind(profile, config, project, "session", operation)
}

fn with_connection_kind<T: Send + 'static>(
    profile: &AcpProfile,
    config: &AgentLaunchConfig,
    project: &Path,
    kind: &'static str,
    operation: impl FnOnce(
        &mut AcpConnection,
        &AcpProfile,
        &Path,
        &super::configuration::AcpRuntimeKey,
    ) -> Result<T, String>
    + Send
    + 'static,
) -> Result<T, String> {
    with_connection_kind_with_caps(
        profile,
        config,
        project,
        kind,
        move |connection, profile, project, runtime_key, _| {
            operation(connection, profile, project, runtime_key)
        },
    )
}

fn with_connection_kind_with_caps<T: Send + 'static>(
    profile: &AcpProfile,
    config: &AgentLaunchConfig,
    project: &Path,
    kind: &'static str,
    operation: impl FnOnce(
        &mut AcpConnection,
        &AcpProfile,
        &Path,
        &super::configuration::AcpRuntimeKey,
        CatalogCapabilities,
    ) -> Result<T, String>
    + Send
    + 'static,
) -> Result<T, String> {
    let key = (profile.backend, kind);
    let (command, launch) = catalog_command(profile, config, project)?;
    let slot = {
        let mut processes = catalog_processes()
            .lock()
            .map_err(|error| format!("{} ACP catalog map lock: {error}", profile.name))?;
        Arc::clone(processes.entry(key).or_default())
    };
    let mut cached = slot
        .lock()
        .map_err(|error| format!("{} ACP catalog lock: {error}", profile.name))?;
    let reused = cached.take().and_then(|mut process| {
        let running = matches!(process.child.as_mut().map(Child::try_wait), Some(Ok(None)));
        if catalog_is_reusable(&process.launch, &launch, running) {
            process.take_parts()
        } else {
            None
        }
    });
    let initialized = reused.is_some();
    let spawn_started = Instant::now();
    let (mut child, connection, initial_caps) = match reused {
        Some((child, connection, caps)) => (child, connection, Some(caps)),
        None => {
            let (child, connection) = spawn_catalog_child(profile, command)?;
            (child, connection, None)
        }
    };
    zlog::info!(
        "PERF operation=acp.catalog agent={} mode={} elapsed_ms={:.2}",
        profile.name,
        if initialized { "reused" } else { "spawned" },
        spawn_started.elapsed().as_secs_f64() * 1_000.0
    );
    let profile_owned = profile.clone();
    let project_owned = project.to_owned();
    let runtime_key = launch.runtime.clone();
    let result = run_catalog_operation(Duration::from_secs(30), move || {
        let mut connection = connection;
        let result = (|| {
            let caps = if let Some(caps) = initial_caps {
                connection.drain_queued()?;
                caps
            } else {
                let init = connection.initialize(&profile_owned)?;
                CatalogCapabilities::from_initialize(&init)
            };
            let value = operation(
                &mut connection,
                &profile_owned,
                &project_owned,
                &runtime_key,
                caps,
            )?;
            Ok::<_, String>((value, caps))
        })();
        (result, connection)
    });
    match result {
        Ok((Ok((value, capabilities)), connection)) => {
            *cached = Some(CatalogProcess {
                child: Some(child),
                connection: Some(connection),
                launch,
                capabilities,
            });
            Ok(value)
        }
        Ok((Err(error), _)) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(format!("{} ACP catalog: {error}", profile.name))
        }
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(format!("{} ACP catalog: {error}", profile.name))
        }
    }
}

fn catalog_command(
    profile: &AcpProfile,
    config: &AgentLaunchConfig,
    project: &Path,
) -> Result<(Command, CatalogLaunch), String> {
    let mut command = config.command(project)?;
    configure_command(&mut command, profile, config.access_mode)?;
    let launch = CatalogLaunch::from_command(&command);
    Ok((command, launch))
}

fn default_catalog_config(profile: &AcpProfile) -> AgentLaunchConfig {
    AgentLaunchConfig {
        program: profile.program(),
        access_mode: HarnessAccessMode::Sandboxed,
        ..AgentLaunchConfig::default()
    }
}

pub(in crate::adapter) fn spawn_catalog_child(
    profile: &AcpProfile,
    mut command: Command,
) -> Result<(Child, AcpConnection), String> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("start {} ACP catalog: {error}", profile.name))?;
    child_stderr::capture(&mut child, "acp-catalog")?;
    let stdin = match child.stdin.take() {
        Some(stdin) => stdin,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{} ACP catalog stdin must be piped", profile.name));
        }
    };
    let stdout = match child.stdout.take() {
        Some(stdout) => stdout,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("{} ACP catalog stdout must be piped", profile.name));
        }
    };
    match AcpConnection::new(
        blocking::Unblock::new(stdout),
        blocking::Unblock::new(stdin),
        None,
    ) {
        Ok(connection) => Ok((child, connection)),
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(error)
        }
    }
}

fn close_session(connection: &mut AcpConnection, session_id: &str) {
    let _ = connection.request_blocking("session/close", json!({"sessionId": session_id}));
}

fn run_catalog_operation<T: Send + 'static>(
    timeout: Duration,
    operation: impl FnOnce() -> (Result<T, String>, AcpConnection) + Send + 'static,
) -> Result<(Result<T, String>, AcpConnection), String> {
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new()
        .name("acp-catalog-handshake".into())
        .spawn(move || {
            let _ = sender.send(operation());
        })
        .map_err(|error| format!("start ACP catalog handshake: {error}"))?;
    match receiver.recv_timeout(timeout) {
        Ok(result) => Ok(result),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(format!(
            "timed out loading configuration after {} seconds; check the agent's authentication and connection",
            timeout.as_secs()
        )),
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err("ACP catalog handshake stopped unexpectedly".into())
        }
    }
}

#[derive(Default)]
struct HistoryToolState {
    index: usize,
    name: String,
    metadata: ToolMetadata,
    finished: bool,
}

pub(super) fn discovered_history(
    profile: &AcpProfile,
    queued: impl IntoIterator<Item = AcpInbound>,
    response: &Value,
    session_id: &str,
) -> DiscoveredHistory {
    DiscoveredHistory {
        messages: replay_history_for_session(queued, Some(session_id)).into(),
        model: selected_model(profile, response),
        thinking_level: selected_option(response, &["thought_level", "reasoning", "effort"]),
        prompt_deliveries: None,
    }
}

#[cfg(test)]
fn replay_history(messages: impl IntoIterator<Item = AcpInbound>) -> Vec<Value> {
    replay_history_for_session(messages, None)
}

fn replay_history_for_session(
    messages: impl IntoIterator<Item = AcpInbound>,
    session_id: Option<&str>,
) -> Vec<Value> {
    let mut history = Vec::new();
    let mut last_chunk = None;
    let mut tools = std::collections::HashMap::<String, HistoryToolState>::new();
    for message in messages {
        let AcpInbound::Notification { method, params } = message else {
            continue;
        };
        if method != "session/update" {
            continue;
        }
        if let Some(expected) = session_id
            && let Some(actual) = params.get("sessionId").and_then(Value::as_str)
            && actual != expected
        {
            continue;
        }
        let Some(update) = params.get("update") else {
            continue;
        };
        match update.get("sessionUpdate").and_then(Value::as_str) {
            Some("user_message_chunk") => {
                if let Some(content) = update.get("content") {
                    append_history_chunk(
                        &mut history,
                        &mut last_chunk,
                        "user",
                        update.get("messageId").and_then(Value::as_str),
                        content.clone(),
                    );
                }
            }
            Some("agent_message_chunk") => {
                if let Some(content) = update.get("content") {
                    append_history_chunk(
                        &mut history,
                        &mut last_chunk,
                        "assistant",
                        update.get("messageId").and_then(Value::as_str),
                        content.clone(),
                    );
                }
            }
            Some("agent_thought_chunk") => {
                if let Some(text) = update.pointer("/content/text").and_then(Value::as_str) {
                    append_history_chunk(
                        &mut history,
                        &mut last_chunk,
                        "assistant",
                        update.get("messageId").and_then(Value::as_str),
                        json!({"type":"thinking", "thinking":text}),
                    );
                }
            }
            Some("tool_call" | "tool_call_update") => {
                last_chunk = None;
                let Some(id) = update.get("toolCallId").and_then(Value::as_str) else {
                    continue;
                };
                if !tools.contains_key(id) {
                    let metadata = tool_metadata(update);
                    let title = metadata.title.as_deref().unwrap_or("tool");
                    let native = metadata.native.as_ref().unwrap_or(update);
                    let name = normalize_tool_name(native, title);
                    let index = history.len();
                    history.push(json!({
                        "role":"assistant",
                        "content":[{
                            "type":"toolCall",
                            "id":id,
                            "name":name,
                            "arguments":tool_args(&metadata),
                            "toolMetadata":metadata,
                        }],
                    }));
                    tools.insert(
                        id.to_owned(),
                        HistoryToolState {
                            index,
                            name,
                            metadata,
                            finished: false,
                        },
                    );
                } else {
                    let state = tools.get_mut(id).expect("tool checked above");
                    merge_tool_metadata(&mut state.metadata, update);
                    if let Some(call) = history
                        .get_mut(state.index)
                        .and_then(|message| message.pointer_mut("/content/0"))
                    {
                        call["arguments"] = tool_args(&state.metadata);
                        call["toolMetadata"] = json!(state.metadata);
                    }
                }

                let state = tools.get_mut(id).expect("tool inserted above");
                let status = update.get("status").and_then(Value::as_str);
                if matches!(status, Some("completed" | "failed")) && !state.finished {
                    state.finished = true;
                    let mut message = tool_result(&state.metadata, update);
                    message["role"] = json!("toolResult");
                    message["toolCallId"] = json!(id);
                    message["toolName"] = json!(state.name);
                    message["isError"] = json!(status == Some("failed"));
                    history.push(message);
                }
            }
            _ => {}
        }
    }
    history
}

fn append_history_chunk(
    history: &mut Vec<Value>,
    last_chunk: &mut Option<(String, Option<String>)>,
    role: &str,
    message_id: Option<&str>,
    content: Value,
) {
    let key = (role.to_owned(), message_id.map(str::to_owned));
    let can_merge = last_chunk.as_ref().is_some_and(|previous| {
        previous == &key || (previous.0 == role && previous.1.is_none() && key.1.is_none())
    });
    if can_merge
        && let Some(parts) = history
            .last_mut()
            .and_then(|message| message.get_mut("content"))
            .and_then(Value::as_array_mut)
    {
        if !append_content_text(parts, &content) {
            parts.push(content);
        }
        return;
    }
    let mut message = json!({"role": role, "content": [content]});
    if let Some(id) = message_id {
        message["nativeMessageId"] = Value::from(id);
    }
    history.push(message);
    *last_chunk = Some(key);
}

fn append_content_text(parts: &mut [Value], content: &Value) -> bool {
    let Some(last) = parts.last_mut() else {
        return false;
    };
    let field = match content.get("type").and_then(Value::as_str) {
        Some("text") => "text",
        Some("thinking") => "thinking",
        _ => return false,
    };
    if last.get("type") != content.get("type") {
        return false;
    }
    let Some(delta) = content.get(field).and_then(Value::as_str) else {
        return false;
    };
    let Some(Value::String(text)) = last.get_mut(field) else {
        return false;
    };
    text.push_str(delta);
    true
}

fn selected_model(profile: &AcpProfile, response: &Value) -> Option<(String, String)> {
    selected_option(response, &["model"]).map(|model| (profile.backend.into(), model))
}

fn selected_option(response: &Value, categories: &[&str]) -> Option<String> {
    response
        .get("configOptions")?
        .as_array()?
        .iter()
        .find(|option| {
            let category = option.get("category").and_then(Value::as_str).unwrap_or("");
            let id = option.get("id").and_then(Value::as_str).unwrap_or("");
            categories
                .iter()
                .any(|wanted| category == *wanted || id.contains(wanted))
        })?
        .get("currentValue")?
        .as_str()
        .map(str::to_owned)
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;

pub(in crate::adapter) fn listed_session(
    profile: &AcpProfile,
    locator_root: &Path,
    query: &str,
    value: &serde_json::Value,
) -> Option<crate::DiscoveredSession> {
    let id = value.get("sessionId")?.as_str()?.to_owned();
    if id.is_empty()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return None;
    }
    let project = std::path::PathBuf::from(value.get("cwd")?.as_str()?);
    if !project.is_absolute()
        || !project.is_dir()
        || farcaster_projects::is_temporary_project(&project)
    {
        return None;
    }
    let title = value
        .get("title")
        .and_then(serde_json::Value::as_str)
        .filter(|title| !title.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("New {} session", profile.name));
    let search = format!("{title} {} {}", project.display(), profile.name);
    if !query.is_empty() && !search.to_ascii_lowercase().contains(query) {
        return None;
    }
    let timestamp = value
        .get("updatedAt")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let modified =
        time::OffsetDateTime::parse(&timestamp, &time::format_description::well_known::Rfc3339)
            .ok()
            .map(std::time::SystemTime::from)
            .unwrap_or(std::time::UNIX_EPOCH);
    Some(crate::DiscoveredSession {
        path: super::super::main_session::external_session_path(locator_root, profile.backend, &id),
        parent_session: crate::core::CallerRegistry::shared().session_parent(profile.backend, &id),
        forked_from: None,
        id,
        harness: profile.backend,
        project,
        title,
        first_user_message: String::new(),
        timestamp,
        modified,
        message_count: 0,
        usage: Default::default(),
        archived: false,
        is_running: false,
        model: None,
        thinking_level: None,
        search,
    })
}
