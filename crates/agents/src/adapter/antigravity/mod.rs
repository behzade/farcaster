mod auth;
mod backend;
mod history;
mod options;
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
    descriptor.capabilities.turns.steer = Available;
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

fn conversation_project_in(home: &std::path::Path, session_id: &str) -> Option<std::path::PathBuf> {
    let meta = home
        .join("antigravity-acp")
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
    let home = (!id.is_empty()
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')))
    .then(|| {
        config
            .command(fallback_project)
            .ok()
            .as_ref()
            .and_then(gemini_home)
    })
    .flatten();
    let project = home
        .as_deref()
        .and_then(|home| conversation_project_in(home, &id))
        .unwrap_or_else(|| fallback_project.to_owned());
    let mut replay = super::acp::load_history(&PROFILE, config, path, &project)?;
    if let Some(home) = home {
        history::recover_text_tail(&home, &id, &mut replay);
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
    let capabilities = auth::capabilities(command);
    publish_account_event(AccountEvent::Observed {
        observation: AccountObservation {
            source,
            identity: Some(identity),
            auth: AccountAuthState::SignedIn,
            limits: Vec::new(),
            complete_limits: true,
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
        format!("native:{}", home.join("antigravity-acp").display()),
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
        command.args(["acp", "--app-data-dir", "antigravity-acp"]);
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
