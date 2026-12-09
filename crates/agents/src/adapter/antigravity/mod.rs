mod auth;
mod backend;
mod history;
mod migration;
mod options;
mod transfer;
use super::acp::AcpProfile;
use crate::Backend;
pub(super) use backend::AntigravityAdapter;
pub(in crate::adapter) use options::SessionOptions;

pub(super) const PROFILE: AcpProfile = AcpProfile {
    backend: Backend::Antigravity,
    name: "Antigravity",
    command: if cfg!(windows) { "agy.exe" } else { "agy" },
    path_environment: "FARCASTER_ANTIGRAVITY_ACP_PATH",
    arguments: &[],
    auth_method: None,
    force_argument: None,
    resume_method: "session/resume",
    permission_modes: Some(("default", "yolo")),
};

pub(super) fn descriptor() -> crate::contract::AgentBackendDescriptor {
    use crate::contract::CapabilitySupport::Available;
    let mut descriptor = super::acp::backend::descriptor(&PROFILE, true);
    descriptor.capabilities.sessions.fork = Available;
    descriptor.capabilities.sessions.move_project = Available;
    descriptor.capabilities.sessions.delete = Available;
    descriptor.capabilities.turns.steer = Available;
    descriptor.capabilities.turns.compact = Available;
    descriptor.capabilities.interactions.questions = Available;
    descriptor.capabilities.observation.usage = Available;
    descriptor
}

fn gemini_home(command: &std::process::Command) -> Option<std::path::PathBuf> {
    let env = |name| super::process_command::environment(command, name);
    env("GEMINI_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            env("HOME")
                .or_else(|| env("USERPROFILE"))
                .map(|home| std::path::PathBuf::from(home).join(".gemini"))
        })
}

pub(super) fn app_data_dir(command: &std::process::Command) -> &'static str {
    if integrated_cli(command) {
        migration::DEFAULT_APP_DATA_DIR
    } else {
        migration::LEGACY_APP_DATA_DIR
    }
}

fn valid_local_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

pub(super) fn conversation_db(
    command: &std::process::Command,
    id: &str,
) -> Option<std::path::PathBuf> {
    if !valid_local_id(id) {
        return None;
    }
    Some(
        gemini_home(command)?
            .join(app_data_dir(command))
            .join("conversations")
            .join(format!("{id}.db")),
    )
}

// Antigravity stores completed CHECKPOINT steps with type 23 and status 3.
// Compare their indices across this request so an older checkpoint cannot confirm it.
pub(super) fn latest_checkpoint(path: &std::path::Path) -> Option<i64> {
    let db =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    db.busy_timeout(std::time::Duration::ZERO).ok()?;
    db.query_row(
        "SELECT COALESCE(MAX(idx), -1) FROM steps WHERE step_type = 23 AND status = 3",
        [],
        |row| row.get(0),
    )
    .ok()
}

fn conversation_project_in(
    home: &std::path::Path,
    app_dir: &str,
    session_id: &str,
) -> Option<std::path::PathBuf> {
    let meta = home
        .join(app_dir)
        .join("conversations")
        .join(format!("{session_id}.meta"));
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta).ok()?).ok()?;
    Some(std::path::PathBuf::from(value.get("cwd")?.as_str()?))
}

pub(super) fn load_history(
    config: &crate::AgentLaunchConfig,
    path: &std::path::Path,
    fallback_project: &std::path::Path,
) -> Result<crate::DiscoveredHistory, String> {
    let id = super::main_session::external_session_locator(PROFILE.backend, path)
        .ok_or_else(|| format!("invalid Antigravity session locator: {}", path.display()))?;
    // A locator is decoded from the ACP identifier, not a local filesystem path.
    let command = valid_local_id(&id)
        .then(|| config.command(fallback_project).ok())
        .flatten();
    let app_dir = command
        .as_ref()
        .map_or(migration::DEFAULT_APP_DATA_DIR, app_data_dir);
    let home = command.as_ref().and_then(gemini_home);
    let project = home
        .as_deref()
        .and_then(|home| conversation_project_in(home, app_dir, &id))
        .unwrap_or_else(|| fallback_project.to_owned());
    let mut replay = super::acp::load_history(&PROFILE, config, path, &project)?;
    if let Some(home) = home {
        history::recover_text_tail(&home, app_dir, &id, &mut replay);
    }
    Ok(replay)
}

pub(super) fn account_identity(
    response: &serde_json::Value,
) -> Option<crate::accounts::AccountIdentity> {
    let plan = response
        .pointer("/_meta/antigravity/tier/name")?
        .as_str()?
        .trim();
    if plan.is_empty() {
        return None;
    }
    Some(crate::accounts::AccountIdentity {
        authority: "google".into(),
        plan: Some(plan.into()),
        plan_id: response
            .pointer("/_meta/antigravity/tier/id")
            .and_then(|v| v.as_str())
            .map(str::to_owned),
        upgrade_url: response
            .pointer("/_meta/antigravity/tier/upgradeUri")
            .and_then(|v| v.as_str())
            .and_then(|v| url::Url::parse(v).ok())
            .filter(|url| url.scheme() == "https")
            .map(Into::into),
        ..Default::default()
    })
}

fn identity_cache()
-> &'static std::sync::Mutex<std::collections::HashMap<String, crate::accounts::AccountIdentity>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, crate::accounts::AccountIdentity>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub(super) fn cache_identity(
    source: &crate::accounts::AccountSource,
    identity: &crate::accounts::AccountIdentity,
) {
    if let Ok(mut cache) = identity_cache().lock() {
        cache.insert(source.key(), identity.clone());
    }
}

pub(super) fn cached_identity(
    source: &crate::accounts::AccountSource,
) -> Option<crate::accounts::AccountIdentity> {
    identity_cache().lock().ok()?.get(&source.key()).cloned()
}

pub(super) fn clear_cached_identity(source: &crate::accounts::AccountSource) {
    if let Ok(mut cache) = identity_cache().lock() {
        cache.remove(&source.key());
    }
}

pub(super) fn load_configuration_cleaned(
    launch_config: &crate::AgentLaunchConfig,
    project: &std::path::Path,
) -> Result<(super::main_session::MainSessionMetadata, String), String> {
    let cleanup_dir = launch_config.command(project).ok().and_then(|command| {
        let home = gemini_home(&command)?;
        Some(home.join(app_data_dir(&command)).join("conversations"))
    });
    super::acp::catalog::load_configuration_with_cleanup(
        &PROFILE,
        launch_config,
        project,
        move |session_id| {
            let Some(conversations) = cleanup_dir else {
                return;
            };
            if !valid_local_id(session_id) {
                return;
            }
            for suffix in [".db", ".db-wal", ".db-shm", ".meta"] {
                let _ = std::fs::remove_file(conversations.join(format!("{session_id}{suffix}")));
            }
        },
    )
}

pub(super) fn observe_account(
    config: &crate::AgentLaunchConfig,
    command: &std::process::Command,
    project: &std::path::Path,
    identity: crate::accounts::AccountIdentity,
) {
    use crate::accounts::*;
    let Some(source) = account_source(config, command, project) else {
        return;
    };
    cache_identity(&source, &identity);
    let capabilities = auth::capabilities(command);
    publish_account_event(AccountEvent::Observed {
        observation: AccountObservation {
            source,
            identity: Some(identity),
            auth: AccountAuthState::SignedIn,
            limits: Vec::new(),
            complete_limits: false,
            limits_failed: false,
            observed_at: account_now(),
            capabilities,
        },
        run_id: None,
        evidence: AccountBindingEvidence::ObservedAtStartup,
    });
}

fn account_source(
    config: &crate::AgentLaunchConfig,
    command: &std::process::Command,
    project: &std::path::Path,
) -> Option<crate::accounts::AccountSource> {
    let home = gemini_home(command)?;
    Some(super::accounts::source(
        config,
        Backend::Antigravity,
        project,
        "google",
        format!("native:{}", home.join(app_data_dir(command)).display()),
    ))
}

pub(super) fn integrated_cli(command: &std::process::Command) -> bool {
    std::path::Path::new(command.get_program()).file_stem() == Some("agy".as_ref())
}

pub(super) fn configure(
    command: &mut std::process::Command,
    mode: crate::HarnessAccessMode,
) -> Result<(), String> {
    if integrated_cli(command) {
        command.arg("acp");
        if mode == crate::HarnessAccessMode::Full {
            command.arg("--dangerously-skip-permissions");
        } else {
            command.arg("--sandbox");
        }
        return Ok(());
    }
    if cfg!(target_os = "linux") {
        command.arg("--uid=");
    }
    let helper = std::path::Path::new(command.get_program())
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join(if cfg!(windows) {
            "localharness_external.exe"
        } else {
            "localharness_external"
        });
    if !helper.is_file() {
        return Err(format!(
            "Antigravity ACP requires its matching helper beside the executable: {}",
            helper.display()
        ));
    }
    command.env("ANTIGRAVITY_HARNESS_PATH", helper);
    Ok(())
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
