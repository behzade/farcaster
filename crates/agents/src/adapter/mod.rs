use crate::Backend;

const MAX_FILTERED_EVENTS_PER_POLL: usize = 256;

mod accounts;
mod acp;
pub use accounts::{account_capabilities, logout_account, read_accounts};
mod antigravity;
mod auxiliary;
mod backend;
mod catalog_cache;
pub use catalog_cache::{
    cached_configuration_catalog, refresh_configuration_catalog, seed_configuration_catalog,
};
mod child_stderr;
mod claude;
#[allow(dead_code)]
mod codex;
mod cursor;
mod farcaster_mcp;
mod handler;
mod history_cache;
#[cfg(test)]
mod live_basic_tests;
#[cfg(test)]
mod live_input_tests;
#[cfg(any(test, feature = "test-support"))]
pub mod live_tests;
mod main_session;
mod mcp_confirmation;
#[allow(dead_code)]
mod opencode;
mod pi;
mod process_command;
mod prompt_acknowledgements;
mod prompt_batch;
mod prompt_boundary;
mod prompt_input;
mod prompt_queue;
mod queued_session;
mod session_storage;
mod shell_environment;
mod sign_in;
mod stream_text;
use backend::for_backend;
pub fn cli_command_hint(backend: Backend, name: &str) -> Option<&'static str> {
    for_backend(backend).cli_command_hint(name)
}

pub fn model_display_name(harness: Backend, model: &crate::extensions::Model) -> String {
    let name = if model.name.is_empty() {
        &model.id
    } else {
        &model.name
    };
    match harness {
        Backend::Cursor | Backend::Antigravity => acp::display_model_name(name),
        _ => name.to_owned(),
    }
}
pub use sign_in::{
    SignIn, SignInEvent, refresh_login, sign_in, sign_in_methods, sign_in_required,
    sign_in_with_method, supports_sign_in, terminal_sign_in,
};
pub fn profile_data_environment_key(backend: Backend) -> Option<&'static str> {
    for_backend(backend).profile_data_environment_key()
}
pub use session_storage::{
    SessionChangeError, SessionStoreMigrationPreview, SessionStoreMigrationReport,
    can_restore_session, delete_session_family, delete_session_family_with_config,
    delete_session_family_with_progress, discover_sessions_for, discover_sessions_for_profile,
    historical_worker_status, inspect_session_store_migration, load_session_history,
    load_session_history_for_import, load_session_history_for_profile,
    load_session_history_with_page, load_session_history_with_preview, local_history_revision,
    move_session_family, move_session_family_with_config, move_session_family_with_progress,
    pending_session_store_migrations, run_session_store_migration, session_fork_source,
    supports_session_delete, supports_session_move, supports_session_rename,
    validate_session_delete_with_config, validate_session_move, validate_session_move_with_config,
    warm_session_history_for_profile,
};
mod trust;
pub use trust::{
    apply_project_trust, project_trust, project_trust_description, project_trust_snapshot,
    saved_project_trust,
};

pub use auxiliary::{generate_session_title, supports_auto_title_generation};
#[cfg(feature = "test-support")]
pub use shell_environment::set_test_project_environment;
pub use shell_environment::{
    app_shell_environment, default_login_shell, project_shell_environment,
};

pub fn available_access_modes(
    harness: impl Into<Option<Backend>>,
    model: Option<&crate::extensions::Model>,
    sandbox_adapter: Option<&str>,
) -> Vec<crate::HarnessAccessMode> {
    let Some(harness) = harness.into() else {
        return Vec::new();
    };
    for_backend(harness).access_modes(model, sandbox_adapter)
}

pub fn delegated_worker_access_mode(
    harness: Backend,
    mode: crate::HarnessAccessMode,
) -> crate::HarnessAccessMode {
    for_backend(harness).delegated_worker_access_mode(mode)
}

pub fn worker_access_modes(
    harness: Backend,
    model: Option<&crate::extensions::Model>,
    sandbox_adapter: Option<&str>,
) -> Vec<crate::HarnessAccessMode> {
    for_backend(harness).worker_access_modes(model, sandbox_adapter)
}

pub fn supports_sandbox_discovery(harness: impl Into<Option<Backend>>) -> bool {
    let Some(harness) = harness.into() else {
        return false;
    };
    for_backend(harness).supports_sandbox_discovery()
}

pub fn supports_steering(harness: impl Into<Option<Backend>>) -> bool {
    let Some(harness) = harness.into() else {
        return false;
    };
    for_backend(harness).descriptor().capabilities.turns.steer
        == super::contract::CapabilitySupport::Available
}

pub fn supports_individual_queue_cancellation(harness: impl Into<Option<Backend>>) -> bool {
    harness.into().is_some()
}

pub fn supports_reasoning_effort(harness: impl Into<Option<Backend>>) -> bool {
    let Some(harness) = harness.into() else {
        return false;
    };
    for_backend(harness)
        .descriptor()
        .capabilities
        .configuration
        .reasoning_effort
        == super::contract::CapabilitySupport::Available
}

pub fn supports_reasoning_reset(harness: impl Into<Option<Backend>>) -> bool {
    let Some(harness) = harness.into() else {
        return false;
    };
    for_backend(harness)
        .descriptor()
        .capabilities
        .configuration
        .reset_reasoning_effort
        == super::contract::CapabilitySupport::Available
}

pub fn effort_label(harness: impl Into<Option<Backend>>) -> &'static str {
    let Some(harness) = harness.into() else {
        return "Effort";
    };
    for_backend(harness)
        .descriptor()
        .capabilities
        .configuration
        .effort_label
}

pub fn service_tier_policy(harness: impl Into<Option<Backend>>) -> crate::ServiceTierPolicy {
    harness.into().map_or_else(Default::default, |harness| {
        for_backend(harness)
            .descriptor()
            .capabilities
            .configuration
            .service_tier
    })
}

pub fn supports_session_resume(harness: impl Into<Option<Backend>>) -> bool {
    harness.into().is_some_and(|harness| {
        for_backend(harness)
            .descriptor()
            .capabilities
            .sessions
            .resume
            == super::contract::CapabilitySupport::Available
    })
}

pub fn supports_session_fork(harness: impl Into<Option<Backend>>) -> bool {
    let Some(harness) = harness.into() else {
        return false;
    };
    for_backend(harness).descriptor().capabilities.sessions.fork
        == super::contract::CapabilitySupport::Available
}

pub fn validate_launch(
    config: &crate::AgentLaunchConfig,
    harness: impl Into<Option<Backend>>,
    project: &std::path::Path,
) -> Result<(), String> {
    let Some(harness) = harness.into() else {
        return Err("Choose a backend before launching a session.".into());
    };
    launch_configuration(config, harness)?
        .command(project)
        .map(|_| ())
}

fn launch_configuration(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
) -> Result<crate::AgentLaunchConfig, String> {
    config.validate_profile_backend(harness)?;
    Ok(for_backend(harness).launch_configuration(config))
}

pub fn worker_factories(
    config: crate::AgentLaunchConfig,
) -> (
    std::collections::BTreeMap<Backend, std::sync::Arc<dyn crate::WorkerSessionFactory>>,
    Backend,
) {
    let factories = Backend::ALL
        .into_iter()
        .map(|backend| (backend, for_backend(backend).worker_factory(config.clone())))
        .collect();
    (factories, Backend::Pi)
}

pub fn supports_inline_skills(harness: Backend) -> bool {
    for_backend(harness).supports_inline_skills()
}

/// Discover skill and prompt names without creating or resuming a session.
pub fn invocation_commands(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    project: &std::path::Path,
) -> Result<Vec<crate::extensions::SlashCommand>, String> {
    config.validate_profile_backend(harness)?;
    for_backend(harness).invocation_commands(config, project)
}

pub fn load_configuration_catalog(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    project: &std::path::Path,
) -> Result<crate::ConfigurationCatalog, String> {
    catalog_cache::load(config, harness, project, || {
        for_backend(harness).configuration_catalog(config, project)
    })
}

fn configuration_launch(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
) -> Result<crate::AgentLaunchConfig, String> {
    config.validate_profile_backend(harness)?;
    let mut command = for_backend(harness).launch_configuration(config);
    command.access_mode = configuration_access_mode(harness, config.access_mode)?;
    Ok(command)
}

fn configuration_access_mode(
    harness: Backend,
    requested: crate::HarnessAccessMode,
) -> Result<crate::HarnessAccessMode, String> {
    use crate::HarnessAccessMode::{Auto, Sandboxed};

    if supports_sandbox_discovery(harness) {
        return Ok(requested);
    }
    let descriptor = for_backend(harness).descriptor();
    let supported = descriptor.capabilities.configuration.access_modes;
    if supported.contains(&requested) {
        return Ok(requested);
    }
    if requested == Auto && supported.contains(&Sandboxed) {
        return Ok(Sandboxed);
    }
    Err(format!(
        "{harness} does not support the requested {requested:?} access mode"
    ))
}

fn configuration_catalog(
    metadata: main_session::MainSessionMetadata,
) -> Result<crate::ConfigurationCatalog, String> {
    let models = metadata
        .models
        .into_iter()
        .map(serde_json::from_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("decode model catalog: {error}"))?;
    Ok(crate::ConfigurationCatalog {
        default_model: metadata.default_model,
        models,
        efforts: metadata.efforts,
        sandbox_adapter: None,
    })
}

pub fn spawn_session(
    config: &crate::AgentLaunchConfig,
    launch: crate::SessionLaunch,
) -> Result<Box<dyn crate::SessionTransport>, String> {
    use queued_session::SteeringBoundary;
    let policy = for_backend(launch.harness).steering_boundary(config);
    let hook = matches!(
        policy,
        SteeringBoundary::Held | SteeringBoundary::StopAfterBatch
    )
    .then(|| prompt_boundary::PromptBoundary::new(launch.wake.clone()))
    .transpose()?;
    let mut config = config.clone();
    config.prompt_boundary_url = hook.as_ref().map(|hook| hook.url.clone());
    let inner = spawn_native_session(&config, launch)?;
    Ok(Box::new(queued_session::QueuedSession::new(
        inner, policy, hook,
    )))
}

fn spawn_native_session(
    config: &crate::AgentLaunchConfig,
    launch: crate::SessionLaunch,
) -> Result<Box<dyn crate::SessionTransport>, String> {
    config.validate_profile_backend(launch.harness)?;
    let adapter = for_backend(launch.harness);
    adapter.validate_launch_locator(&launch)?;
    adapter.spawn(config, launch)
}

pub fn rename_session(
    config: &crate::AgentLaunchConfig,
    harness: Backend,
    project: &std::path::Path,
    session: &std::path::Path,
    session_id: &str,
    name: &str,
) -> Result<(), String> {
    if !supports_session_rename(harness) {
        return Err(format!("Renaming sessions is not supported for {harness}"));
    }
    let native_id = session_storage::validate_native_id(harness, session, session_id)?;
    config.validate_profile_backend(harness)?;
    for_backend(harness).rename_session(config, project, session, &native_id, name)
}

pub fn external_session_identity(path: &std::path::Path) -> Option<(Backend, String)> {
    for backend in [
        claude::BACKEND,
        antigravity::PROFILE.backend,
        Backend::Codex,
        Backend::Cursor,
        Backend::OpenCode,
    ] {
        if let Some(locator) = main_session::external_session_locator(backend, path) {
            return Some((backend, locator));
        }
    }
    None
}

#[cfg(any(test, feature = "test-support"))]
pub fn delete_external_session(path: &std::path::Path) -> Option<Result<(), String>> {
    external_session_identity(path)
        .map(|(harness, locator)| for_backend(harness).delete_session(&locator, path))
}

pub fn annotate_history_message(harness: Backend, message: &mut serde_json::Value) {
    for_backend(harness).annotate_history_message(message);
}

pub fn restore_stored_tool_calls(harness: Backend, message: &mut serde_json::Value) {
    let adapter = for_backend(harness);
    if let Some(call) = message.get_mut("farcasterToolCall") {
        adapter.restore_stored_tool_call(call);
    }
    if message["role"] == "assistant"
        && let Some(blocks) = message
            .get_mut("content")
            .and_then(serde_json::Value::as_array_mut)
    {
        for block in blocks {
            if block["type"] == "toolCall" {
                adapter.restore_stored_tool_call(block);
            }
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn load_external_history(
    path: &std::path::Path,
    project: &std::path::Path,
) -> Option<Result<crate::DiscoveredHistory, String>> {
    external_session_identity(path)
        .map(|(harness, _)| for_backend(harness).external_history(path, project))
}

pub fn supports_startup_command(
    harness: impl Into<Option<Backend>>,
    command: &crate::SessionCommand,
) -> bool {
    let Some(harness) = harness.into() else {
        return false;
    };
    use super::contract::CapabilitySupport::Available;
    use crate::SessionCommand;

    let configuration = for_backend(harness).descriptor().capabilities.configuration;
    match command {
        SessionCommand::ListModels => configuration.models == Available,
        SessionCommand::ListReasoningLevels => configuration.reasoning_effort == Available,
        SessionCommand::ListModes => configuration.modes == Available,
        SessionCommand::ListCommands => configuration.commands == Available,
        _ => true,
    }
}

pub fn backend_display_name(harness: impl Into<Option<Backend>>) -> String {
    let Some(harness) = harness.into() else {
        return "Choose a backend".into();
    };
    for_backend(harness).descriptor().name
}

pub fn backend_statuses() -> Vec<super::contract::AgentBackendStatus> {
    known_backend_descriptors()
        .into_iter()
        .map(|descriptor| {
            let program = for_backend(descriptor.id)
                .launch_configuration(&crate::AgentLaunchConfig::default())
                .program;
            let sign_in_required =
                sign_in_required(descriptor.id, &crate::AgentLaunchConfig::default());
            super::contract::AgentBackendStatus {
                id: descriptor.id,
                name: descriptor.name,
                available: program_available(&program) && !sign_in_required,
                sign_in_required,
                program,
                capabilities: descriptor.capabilities,
            }
        })
        .collect()
}

fn program_available(program: &std::path::Path) -> bool {
    if program.is_absolute()
        || program
            .parent()
            .is_some_and(|parent| !parent.as_os_str().is_empty())
    {
        return program.is_file();
    }
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .map(|directory| directory.join(program))
            .any(|candidate| candidate.is_file())
    })
}

pub(super) fn known_backend_descriptors() -> [super::contract::AgentBackendDescriptor; 6] {
    Backend::ALL.map(|backend| for_backend(backend).descriptor())
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
