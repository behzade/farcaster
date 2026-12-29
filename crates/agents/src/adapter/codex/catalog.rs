use crate::Backend;
use std::{
    collections::{HashMap, HashSet},
    io::BufReader,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};

use super::{connection::CodexConnection, contract::CodexClientInfo, tool};
use crate::{DiscoveredHistory, DiscoveredSession, DiscoveredUsage};

use super::super::{
    child_stderr,
    main_session::{external_session_locator, external_session_path},
};

#[path = "history_cache.rs"]
mod history_cache;
#[path = "history_images.rs"]
mod history_images;

const INTERACTIVE_SOURCE_KINDS: &[&str] = &["cli", "vscode", "exec", "appServer", "unknown"];
const AGENT_SOURCE_KINDS: &[&str] = &[
    "subAgent",
    "subAgentReview",
    "subAgentCompact",
    "subAgentThreadSpawn",
    "subAgentOther",
];
const EPHEMERAL_MODELS: &[&str] = &["codex-auto-review"];

pub(super) fn ordinary_source(source: &Value) -> bool {
    matches!(
        source.as_str(),
        Some("cli" | "vscode" | "exec" | "appServer")
    )
}

pub fn discover(locator_root: &Path, query: &str) -> Result<Vec<DiscoveredSession>, String> {
    with_connection_and_home(|connection, home| {
        discover_with_client(connection, home, locator_root, query)
    })
}

pub(super) fn discover_with_config(
    config: &crate::AgentLaunchConfig,
    locator_root: &Path,
    query: &str,
) -> Result<Vec<DiscoveredSession>, String> {
    with_connection_and_home_using(Some(config), None, |connection, home| {
        discover_with_client(connection, home, locator_root, query)
    })
}

pub(super) fn discover_with_client<R: std::io::BufRead, W: std::io::Write>(
    connection: &mut CodexConnection<R, W>,
    home: &Path,
    locator_root: &Path,
    query: &str,
) -> Result<Vec<DiscoveredSession>, String> {
    let mut sessions = Vec::new();
    for archived in [false, true] {
        for source_kinds in [INTERACTIVE_SOURCE_KINDS, AGENT_SOURCE_KINDS] {
            let id = connection.send_request(
                "thread/list",
                thread_list_params(archived, query, source_kinds),
            )?;
            let response: Value = connection.wait_response(&id)?;
            for thread in response
                .get("data")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(summary) = discovered_summary(home, locator_root, thread, archived)? {
                    sessions.push(summary);
                }
            }
        }
    }
    let roots: Vec<_> = sessions.iter().map(|session| session.id.clone()).collect();
    let mut seen: std::collections::HashSet<_> =
        sessions.iter().map(|session| session.id.clone()).collect();
    for root in roots {
        for archived in [false, true] {
            let mut cursor = None;
            loop {
                let id = connection.send_request(
                    "thread/list",
                    descendant_list_params(&root, archived, cursor.as_deref()),
                )?;
                let response: Value = connection.wait_response(&id)?;
                for thread in response
                    .get("data")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let Some(id) = string(thread, &["id"]) else {
                        continue;
                    };
                    if !seen.insert(id.to_owned()) {
                        continue;
                    }
                    if let Some(session) = discovered_summary(home, locator_root, thread, archived)?
                    {
                        sessions.push(session);
                    }
                }
                let next = string(&response, &["nextCursor"]).map(str::to_owned);
                if next.is_none() || next == cursor {
                    break;
                }
                cursor = next;
            }
        }
    }
    let ids = sessions
        .iter()
        .map(|session| session.id.as_str())
        .collect::<Vec<_>>();
    match stored_identities(home, &ids) {
        Ok(mut identities) => {
            for session in &mut sessions {
                if let Some(identity) = identities.remove(&session.id) {
                    session.model = Some((identity.provider, identity.model));
                    session.thinking_level = identity.effort;
                }
            }
        }
        Err(error) => {
            zlog::warn!("Codex catalog identity unavailable: {error}");
        }
    }
    Ok(sessions)
}

fn discovered_summary(
    home: &Path,
    locator_root: &Path,
    thread: &Value,
    archived: bool,
) -> Result<Option<DiscoveredSession>, String> {
    let mut thread = thread.clone();
    if let Some(id) = string(&thread, &["id"])
        && let Some(project) =
            super::transfer::saved_project(&super::transfer::project_database(home), id)?
    {
        thread["cwd"] = json!(project);
    }
    summary(locator_root, &thread, archived)
}

fn descendant_list_params(root: &str, archived: bool, cursor: Option<&str>) -> Value {
    let mut params = thread_list_params(archived, "", AGENT_SOURCE_KINDS);
    params["ancestorThreadId"] = json!(root);
    params["cursor"] = json!(cursor);
    params
}

fn thread_list_params(archived: bool, query: &str, source_kinds: &[&str]) -> Value {
    json!({
        "archived": archived,
        "limit": 100,
        "searchTerm": (!query.is_empty()).then_some(query),
        "sortKey": "updated_at",
        "sortDirection": "desc",
        "sourceKinds": source_kinds,
    })
}

pub fn rename_session(session_id: &str, name: &str) -> Result<(), String> {
    rename_session_using(None, None, session_id, name)
}

pub(super) fn rename_session_with_config(
    config: &crate::AgentLaunchConfig,
    project: &Path,
    session_id: &str,
    name: &str,
) -> Result<(), String> {
    rename_session_using(Some(config), Some(project), session_id, name)
}

fn rename_session_using(
    config: Option<&crate::AgentLaunchConfig>,
    project: Option<&Path>,
    session_id: &str,
    name: &str,
) -> Result<(), String> {
    with_connection_and_home_using(config, project, |connection, _| {
        let id = connection.send_request(
            "thread/name/set",
            json!({"threadId": session_id, "name": name}),
        )?;
        connection.wait_response::<Value>(&id).map(|_| ())
    })
}

pub fn delete_session(session_id: &str) -> Result<(), String> {
    delete_session_using(None, session_id)
}

pub(super) fn delete_session_with_config(
    config: &crate::AgentLaunchConfig,
    session_id: &str,
) -> Result<(), String> {
    delete_session_using(Some(config), session_id)
}

fn delete_session_using(
    config: Option<&crate::AgentLaunchConfig>,
    session_id: &str,
) -> Result<(), String> {
    with_connection_and_home_using(config, None, |connection, _| {
        let id = connection.send_request("thread/delete", json!({"threadId": session_id}))?;
        connection.wait_response::<Value>(&id).map(|_| ())
    })
}

pub fn load_history(path: &Path) -> Result<DiscoveredHistory, String> {
    load_history_using(None, path, None, None, false).map(|(history, _)| history)
}

pub(super) fn load_history_with_config(
    config: &crate::AgentLaunchConfig,
    path: &Path,
    project: &Path,
    preview: Option<&mut dyn FnMut(crate::HistoryPage)>,
) -> Result<DiscoveredHistory, String> {
    load_history_using(Some(config), path, Some(project), preview, false)
        .map(|(history, _)| history)
}

pub(super) fn load_history_for_import(
    config: &crate::AgentLaunchConfig,
    path: &Path,
    project: &Path,
    preview: Option<&mut dyn FnMut(crate::HistoryPage)>,
) -> Result<(DiscoveredHistory, Option<Value>), String> {
    load_history_using(Some(config), path, Some(project), preview, true)
}

pub(super) fn local_history_revision(
    config: &crate::AgentLaunchConfig,
    path: &Path,
    project: &Path,
) -> Option<Value> {
    let thread = external_session_locator(Backend::Codex, path)?;
    let mut command = if config.profile_id.is_some() {
        config.cached_command(project)?
    } else {
        default_catalog_command()
    };
    command.args(["app-server", "--stdio"]);
    history_cache::Scope::new(&command, Some(config), Some(project)).local_revision(&thread, None)
}

fn load_history_using(
    config: Option<&crate::AgentLaunchConfig>,
    path: &Path,
    project: Option<&Path>,
    preview: Option<&mut dyn FnMut(crate::HistoryPage)>,
    capture_revision: bool,
) -> Result<(DiscoveredHistory, Option<Value>), String> {
    let locator = external_session_locator(Backend::Codex, path)
        .ok_or_else(|| format!("invalid Codex session locator: {}", path.display()))?;
    with_connection_and_home_and_scope_using(config, project, |connection, codex_home, scope| {
        load_history_with_client(
            connection,
            codex_home,
            &locator,
            scope,
            preview,
            capture_revision,
        )
    })
}

fn load_history_with_client<R: std::io::BufRead, W: std::io::Write>(
    connection: &mut CodexConnection<R, W>,
    home: &Path,
    locator: &str,
    scope: history_cache::Scope,
    preview: Option<&mut dyn FnMut(crate::HistoryPage)>,
    capture_revision: bool,
) -> Result<(DiscoveredHistory, Option<Value>), String> {
    if scope.has_sqlite_home_override() {
        return read_history(connection, home, locator, None).map(|history| (history, None));
    }
    if !history_cache::has_revision(home, locator) || !can_cache_persisted_history(connection, home)
    {
        return read_history(connection, home, locator, None).map(|history| (history, None));
    }
    let before = capture_revision
        .then(|| scope.local_revision(locator, Some(home)))
        .flatten();
    let after_scope = before.as_ref().map(|_| scope.clone());
    let history = history_cache::load(home, locator, scope, || {
        read_history(connection, home, locator, preview)
    })?;
    let revision = before.filter(|before| {
        after_scope
            .as_ref()
            .and_then(|scope| scope.local_revision(locator, Some(home)))
            .as_ref()
            == Some(before)
    });
    Ok((history, revision))
}

fn can_cache_persisted_history<R: std::io::BufRead, W: std::io::Write>(
    connection: &mut CodexConnection<R, W>,
    home: &Path,
) -> bool {
    let check = || -> Result<bool, String> {
        let id = connection.send_request("thread/loaded/list", json!({}))?;
        let loaded: Value = connection.wait_response(&id)?;
        if !loaded
            .get("data")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty)
            || !loaded["nextCursor"].is_null()
        {
            return Ok(false);
        }
        let id = connection.send_request("config/read", json!({"includeLayers": false}))?;
        let config: Value = connection.wait_response(&id)?;
        let Some(config) = config.get("config").and_then(Value::as_object) else {
            return Ok(false);
        };
        Ok(match config.get("sqlite_home") {
            None | Some(Value::Null) => true,
            Some(Value::String(path)) if Path::new(path).is_absolute() => {
                std::fs::canonicalize(path)
                    .ok()
                    .zip(std::fs::canonicalize(home).ok())
                    .is_some_and(|(left, right)| left == right)
            }
            _ => false,
        })
    };
    let mut check = check;
    check().unwrap_or(false)
}

fn read_history<R: std::io::BufRead, W: std::io::Write>(
    connection: &mut CodexConnection<R, W>,
    codex_home: &Path,
    locator: &str,
    preview: Option<&mut dyn FnMut(crate::HistoryPage)>,
) -> Result<DiscoveredHistory, String> {
    if let Some(preview) = preview
        && let Some(page) = recent_turn_messages(connection, codex_home, locator)
        && !page.content.is_empty()
    {
        preview(page);
    }
    let id = connection.send_request(
        "thread/read",
        json!({"threadId": locator, "includeTurns": true}),
    )?;
    let response = connection.wait_response_value(&id)?;
    let thread = response.get("thread").unwrap_or(&response);
    let mut messages = Vec::new();
    let mut delivered = Vec::new();
    for turn in thread
        .get("turns")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for item in turn
            .get("items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(id) = delivered_submission_id(item) {
                delivered.push(id.to_owned());
            }
            messages.extend(turn_item_messages(turn, item));
        }
    }
    history_images::restore(&mut messages, thread, codex_home, locator);
    let identity = stored_identities(codex_home, &[locator])?.remove(locator);
    let (model, thinking_level) = identity.map_or((None, None), |identity| {
        (Some((identity.provider, identity.model)), identity.effort)
    });
    Ok(DiscoveredHistory {
        messages: messages.into(),
        model,
        thinking_level,
        prompt_deliveries: Some(farcaster_sessions::PromptDeliveryReconciliation {
            delivered,
            pending: Vec::new(),
            absence_is_not_delivered: false,
        }),
    })
}

const RECENT_TURN_LIMIT: usize = 8;

fn recent_turn_messages<R: std::io::BufRead, W: std::io::Write>(
    connection: &mut CodexConnection<R, W>,
    home: &Path,
    locator: &str,
) -> Option<crate::HistoryPage> {
    let before = history_cache::paginated_revision(home, locator)?;
    let id = connection.send_request(
        "thread/turns/list",
        json!({"threadId": locator, "limit": RECENT_TURN_LIMIT, "sortDirection": "desc", "itemsView": "full"}),
    ).ok()?;
    let page = connection.wait_response_value(&id).ok()?;
    let messages = recent_page_messages(&page)?;
    (history_cache::paginated_revision(home, locator)? == before).then_some(messages)
}

fn recent_page_messages(page: &Value) -> Option<crate::HistoryPage> {
    let turns = page.get("data")?.as_array()?;
    if turns.len() > RECENT_TURN_LIMIT {
        return None;
    }
    let mut turn_ids = HashSet::new();
    for turn in turns {
        let id = turn.get("id")?.as_str()?;
        if id.is_empty() || !turn_ids.insert(id) {
            return None;
        }
    }

    let mut recent = Vec::new();
    for turn in turns {
        if turn["itemsView"] != "full"
            || !matches!(
                turn["status"].as_str(),
                Some("completed" | "interrupted" | "failed")
            )
        {
            break;
        }
        let Some(items) = turn["items"].as_array() else {
            break;
        };
        let mut item_ids = HashSet::new();
        if !items.iter().all(|item| {
            item["id"]
                .as_str()
                .is_some_and(|id| !id.is_empty() && item_ids.insert(id))
                && preview_item_is_complete(item)
        }) {
            break;
        }
        let messages: Vec<_> = items
            .iter()
            .flat_map(|item| turn_item_messages(turn, item))
            .collect();
        if history_images::needs_restore(&messages) {
            break;
        }
        recent.push(messages);
    }
    let coverage = if page.get("nextCursor") == Some(&Value::Null) && recent.len() == turns.len() {
        crate::HistoryCoverage::Complete
    } else {
        crate::HistoryCoverage::Suffix
    };
    Some(crate::HistoryPage {
        content: recent.into_iter().rev().flatten().collect(),
        coverage,
    })
}

fn preview_item_is_complete(item: &Value) -> bool {
    if item["outputDeferred"].as_bool() == Some(true) {
        return false;
    }
    match item["type"].as_str() {
        Some("agentMessage") => item["text"].is_string(),
        Some("userMessage") => item["content"].is_array(),
        // Reading a mutable saved file twice could produce two different images.
        Some("imageGeneration") => item["savedPath"].is_null(),
        Some(_) => true,
        None => false,
    }
}

fn delivered_submission_id(item: &Value) -> Option<&str> {
    if item.get("type").and_then(Value::as_str) != Some("userMessage") {
        return None;
    }
    let client_id = item.get("clientId").and_then(Value::as_str)?;
    ["farcaster-normal-", "farcaster-steer-", "farcaster-queue-"]
        .iter()
        .find_map(|prefix| client_id.strip_prefix(prefix))
        .filter(|id| id.starts_with("codex-cli-"))
}

pub(super) type CatalogConnection = CodexConnection<BufReader<ChildStdout>, ChildStdin>;

fn with_connection<T>(
    operation: impl FnOnce(&mut CatalogConnection) -> Result<T, String>,
) -> Result<T, String> {
    with_connection_and_home(|connection, _| operation(connection))
}

fn with_connection_and_home<T>(
    operation: impl FnOnce(&mut CatalogConnection, &Path) -> Result<T, String>,
) -> Result<T, String> {
    with_connection_and_home_using(None, None, operation)
}

fn with_connection_and_home_using<T>(
    config: Option<&crate::AgentLaunchConfig>,
    project: Option<&Path>,
    operation: impl FnOnce(&mut CatalogConnection, &Path) -> Result<T, String>,
) -> Result<T, String> {
    with_connection_and_home_and_scope_using(config, project, |connection, home, _| {
        operation(connection, home)
    })
}

fn default_catalog_command() -> Command {
    Command::new(
        std::env::var_os("FARCASTER_CODEX_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| "codex".into()),
    )
}

fn with_connection_and_home_and_scope_using<T>(
    config: Option<&crate::AgentLaunchConfig>,
    project: Option<&Path>,
    operation: impl FnOnce(&mut CatalogConnection, &Path, history_cache::Scope) -> Result<T, String>,
) -> Result<T, String> {
    let mut command = if let Some(config) = config.filter(|config| config.profile_id.is_some()) {
        let project = match project {
            Some(project) => project.to_path_buf(),
            None => std::env::current_dir()
                .map_err(|error| format!("Codex catalog project: {error}"))?,
        };
        config.command(&project)?
    } else {
        default_catalog_command()
    };
    command.args(["app-server", "--stdio"]);
    let scope = history_cache::Scope::new(&command, config, project);
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("start Codex catalog app-server: {error}"))?;
    child_stderr::capture(&mut child, "codex-catalog")?;
    let result = connect(&mut child)
        .and_then(|(mut connection, codex_home)| operation(&mut connection, &codex_home, scope));
    let _ = child.kill();
    let _ = child.wait();
    result
}

fn connect(child: &mut Child) -> Result<(CatalogConnection, PathBuf), String> {
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Codex catalog stdin must be piped".to_owned())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Codex catalog stdout must be piped".to_owned())?;
    let mut connection = CodexConnection::new(BufReader::new(stdout), stdin);
    let initialized = connection.initialize_experimental(CodexClientInfo {
        name: "farcaster-catalog".into(),
        title: Some("Farcaster".into()),
        version: env!("CARGO_PKG_VERSION").into(),
    })?;
    Ok((connection, PathBuf::from(initialized.codex_home)))
}

struct CodexIdentity {
    provider: String,
    model: String,
    effort: Option<String>,
}

fn stored_identities(
    codex_home: &Path,
    thread_ids: &[&str],
) -> Result<HashMap<String, CodexIdentity>, String> {
    let database = codex_home.join("state_5.sqlite");
    if thread_ids.is_empty() || !database.is_file() {
        return Ok(HashMap::new());
    }
    let connection = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("open Codex state database {}: {error}", database.display()))?;
    let mut statement = connection
        .prepare(
            "SELECT id, model_provider, model, reasoning_effort FROM threads
         WHERE id IN (SELECT value FROM json_each(?1)) AND model IS NOT NULL",
        )
        .map_err(|error| format!("prepare Codex identity query: {error}"))?;
    statement
        .query_map(params![json!(thread_ids).to_string()], |row| {
            Ok((
                row.get(0)?,
                CodexIdentity {
                    provider: row.get(1)?,
                    model: row.get(2)?,
                    effort: row.get(3)?,
                },
            ))
        })
        .and_then(|rows| rows.collect())
        .map_err(|error| format!("read Codex session identities: {error}"))
}

pub(super) fn stored_identity(
    codex_home: &Path,
    thread_id: &str,
) -> Result<Option<crate::WorkerModelSelection>, String> {
    Ok(stored_identities(codex_home, &[thread_id])?
        .remove(thread_id)
        .map(|identity| crate::WorkerModelSelection {
            model: Some((identity.provider, identity.model)),
            effort: identity.effort,
        }))
}

fn summary(
    locator_root: &Path,
    thread: &Value,
    archived: bool,
) -> Result<Option<DiscoveredSession>, String> {
    let Some(id) = string(thread, &["id"]) else {
        return Ok(None);
    };
    let Some(cwd) = string(thread, &["cwd"]) else {
        return Ok(None);
    };
    if thread
        .pointer("/source/subAgent/other")
        .and_then(Value::as_str)
        == Some("guardian")
        || string(thread, &["model"]).is_some_and(|model| EPHEMERAL_MODELS.contains(&model))
    {
        return Ok(None);
    }
    let project = PathBuf::from(cwd);
    if !project.is_dir() || farcaster_projects::is_temporary_project(&project) {
        return Ok(None);
    }
    let title = string(thread, &["name", "title", "preview"])
        .filter(|title| !title.trim().is_empty())
        .or_else(|| {
            thread
                .pointer("/source/subAgent/thread_spawn/agent_path")
                .and_then(Value::as_str)
        })
        .unwrap_or("New Codex session")
        .to_owned();
    let first_user_message = string(thread, &["preview"]).unwrap_or_default().to_owned();
    let modified = timestamp(
        thread,
        &["updatedAt", "updated_at", "createdAt", "created_at"],
    );
    let timestamp = ["createdAt", "created_at"]
        .into_iter()
        .find_map(|key| {
            let value = thread.get(key)?;
            if let Some(value) = value.as_str() {
                return Some(value.to_owned());
            }
            time::OffsetDateTime::from_unix_timestamp(value.as_i64()?)
                .ok()?
                .format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default();
    let native_parent = string(thread, &["parentThreadId", "parent_thread_id"]);
    let ordinary_fork = ordinary_source(&thread["source"]);
    let parent_session = crate::core::CallerRegistry::shared()
        .session_parent(Backend::Codex, id)
        .or_else(|| native_parent.filter(|_| !ordinary_fork).map(str::to_owned));
    let forked_from = native_parent
        .filter(|parent| parent_session.as_deref() != Some(*parent))
        .map(str::to_owned);
    let is_running = super::subagents::is_running(id).unwrap_or_else(|| {
        status(thread).is_some_and(|status| {
            matches!(status, "active" | "running" | "inProgress" | "in_progress")
        })
    });
    let path = external_session_path(locator_root, Backend::Codex, id);
    let search = format!("{title} {first_user_message} {cwd} codex");
    Ok(Some(DiscoveredSession {
        id: id.to_owned(),
        harness: Backend::Codex,
        path,
        project,
        title,
        first_user_message,
        timestamp,
        parent_session,
        forked_from,
        modified,
        message_count: thread
            .get("turns")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
        usage: codex_usage(thread),
        archived,
        is_running,
        model: None,
        thinking_level: None,
        search,
    }))
}

fn codex_usage(thread: &Value) -> DiscoveredUsage {
    let usage = thread
        .pointer("/tokenUsage/total")
        .or_else(|| thread.pointer("/usage/total"));
    let Some(usage) = usage else {
        return DiscoveredUsage::default();
    };
    let reported_input = usage
        .get("inputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output = usage
        .get("outputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_read = usage
        .get("cachedInputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write = usage
        .get("cacheWriteInputTokens")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let input = reported_input.saturating_sub(cache_read.saturating_add(cache_write));
    DiscoveredUsage {
        input,
        output,
        cache_read,
        cache_write,
        total: input
            .saturating_add(output)
            .saturating_add(cache_read)
            .saturating_add(cache_write),
        cost_micros: 0,
    }
}

fn turn_item_messages(turn: &Value, item: &Value) -> Vec<Value> {
    let mut messages = history_messages(item);
    for message in &mut messages {
        if let Some(id) = item["id"].as_str() {
            message["nativeMessageId"] = Value::from(id);
        }
        if let Some(id) = turn["id"].as_str() {
            message["nativeTurnId"] = Value::from(id);
        }
        if let Some(id) = delivered_submission_id(item) {
            message["submissionId"] = Value::from(id);
            message["deliveryStatus"] = Value::from("delivered");
        }
    }
    messages
}

fn history_messages(item: &Value) -> Vec<Value> {
    match item.get("type").and_then(Value::as_str) {
        Some("userMessage") => vec![history_user_message(item)],
        Some("agentMessage") => vec![json!({
            "role": "assistant",
            "content": [{"type": "text", "text": string(item, &["text"]).unwrap_or_default()}],
        })],
        Some("reasoning") => vec![json!({
            "role": "assistant",
            "content": [{"type": "thinking", "thinking": reasoning_text(item)}],
        })],
        Some(kind) if tool::is_tool_kind(kind) => history_tool_messages(item, kind),
        _ => Vec::new(),
    }
}

fn history_tool_messages(item: &Value, kind: &str) -> Vec<Value> {
    let Some(id) = item.get("id").and_then(Value::as_str) else {
        return Vec::new();
    };
    let projection = tool::project(item, kind);
    let (result, is_error) = tool::completion(item, kind);
    let mut result = match result {
        Value::Object(fields) => Value::Object(fields),
        content => json!({"content":content}),
    };
    result["role"] = "toolResult".into();
    result["toolCallId"] = id.into();
    result["toolName"] = Value::from(projection.name.as_str());
    result["isError"] = is_error.into();
    vec![
        json!({
            "role": "assistant",
            "content": [{
                "type": "toolCall",
                "id": id,
                "name": projection.name,
                "arguments": projection.args,
                "toolMetadata": projection.metadata,
            }],
        }),
        result,
    ]
}

fn history_user_message(item: &Value) -> Value {
    let mut content = user_content(item.get("content"));
    let mut skills = item["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|part| part["type"] == "skill")
        .filter_map(|part| part["name"].as_str())
        .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))
        .peekable();
    if skills.peek().is_none() {
        return json!({"role":"user", "content":content});
    }
    // Codex can echo a selection in both text and structured input. Include
    // each missing name once, without the local SKILL.md path.
    let mut shown = content
        .iter()
        .filter_map(|part| part["text"].as_str())
        .flat_map(str::split_whitespace)
        .enumerate()
        .filter_map(|(i, token)| super::skills::invocation(token, i == 0).map(|(name, _)| name))
        .collect::<HashSet<_>>();
    let missing: Vec<_> = skills
        .filter(|name| shown.insert(name))
        .map(|name| format!("${name}"))
        .collect();
    if !missing.is_empty() {
        content.insert(0, json!({"type":"text", "text":missing.join(" ")}));
    }
    json!({"role":"user", "content":content, "farcasterInvocationResolution":""})
}

pub(super) fn user_content(content: Option<&Value>) -> Vec<Value> {
    content
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|part| {
            if part.get("type").and_then(Value::as_str) == Some("image") {
                let (mime, data) = part
                    .get("url")?
                    .as_str()?
                    .strip_prefix("data:")?
                    .split_once(";base64,")?;
                return mime
                    .starts_with("image/")
                    .then(|| json!({"type":"image", "mimeType":mime, "data":data}));
            }
            let text = string(part, &["text"])?;
            let display = super::questions::async_reply_display(text);
            let text = display.as_deref().unwrap_or(text);
            Some(json!({"type": "text", "text": text}))
        })
        .collect()
}

pub(super) fn reasoning_text(item: &Value) -> String {
    string(item, &["text"])
        .map(str::to_owned)
        .or_else(|| {
            item.get("summary").and_then(Value::as_array).map(|parts| {
                parts
                    .iter()
                    .filter_map(|part| string(part, &["text"]))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        })
        .unwrap_or_default()
}

fn status(value: &Value) -> Option<&str> {
    value
        .get("status")
        .and_then(|status| status.as_str().or_else(|| status.get("type")?.as_str()))
}

fn string<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| value.get(*key)?.as_str())
}

fn timestamp(value: &Value, keys: &[&str]) -> SystemTime {
    let raw = keys.iter().find_map(|key| value.get(*key));
    let seconds = raw
        .and_then(|value| value.as_u64().or_else(|| value.as_i64()?.try_into().ok()))
        .unwrap_or(0);
    if seconds == 0 {
        SystemTime::now()
    } else {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
