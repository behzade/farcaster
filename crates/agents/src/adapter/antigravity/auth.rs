use super::super::{acp, process_command};
use crate::{
    AgentLaunchConfig,
    accounts::{
        AccountAuthState, AccountCapabilities, AccountDiscovery, AccountIdentity, AccountLimit,
        AccountObservation, account_now,
    },
};
use serde_json::{Value, json};
use std::{
    io::Read as _,
    path::Path,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

const USAGE_TIMEOUT: Duration = Duration::from_secs(30);

pub(super) const METHODS: &[(&str, &str)] = &[
    ("oauth-personal", "Google account"),
    ("oauth-business", "Gemini Enterprise"),
    ("terminal-login", "Terminal login"),
    ("gemini-api-key", "Gemini API key"),
    ("agent-platform", "Enterprise Agent Platform"),
];

pub(super) fn capabilities(command: &Command) -> AccountCapabilities {
    let environment_login = ["GEMINI_API_KEY", "GOOGLE_APPLICATION_CREDENTIALS"]
        .iter()
        .any(|key| process_command::environment(command, key).is_some_and(|v| !v.is_empty()));
    let integrated = super::integrated_cli(command);
    AccountCapabilities {
        discover: integrated,
        identity: true,
        limits: integrated,
        login: integrated,
        logout: integrated && !environment_login,
        ..Default::default()
    }
}

enum UsageRead {
    SignedOut,
    Limits(Vec<AccountLimit>),
    Failed(String),
}

pub(super) fn read_accounts(
    config: &AgentLaunchConfig,
    launch_config: &AgentLaunchConfig,
    project: &Path,
) -> Result<AccountDiscovery, String> {
    let command = launch_config.command(project)?;
    if !super::integrated_cli(&command) {
        return Err("Antigravity account discovery requires the agy CLI".into());
    }
    let source = super::account_source(config, &command, project)
        .ok_or_else(|| "Antigravity credential directory unavailable".to_owned())?;
    let caps = capabilities(&command);
    let now = account_now();

    let usage_command = launch_config.command(project)?;
    match read_usage(usage_command, now) {
        UsageRead::SignedOut => {
            super::clear_cached_identity(&source);
            let observation = AccountObservation {
                source: source.clone(),
                identity: None,
                auth: AccountAuthState::SignedOut,
                limits: Vec::new(),
                complete_limits: true,
                limits_failed: false,
                observed_at: now,
                capabilities: caps,
            };
            Ok(AccountDiscovery {
                source,
                observations: vec![observation],
            })
        }
        UsageRead::Limits(limits) => {
            let identity = fresh_identity(launch_config, project, &source);
            let observation = AccountObservation {
                source: source.clone(),
                identity,
                auth: AccountAuthState::SignedIn,
                limits,
                complete_limits: true,
                limits_failed: false,
                observed_at: now,
                capabilities: caps,
            };
            Ok(AccountDiscovery {
                source,
                observations: vec![observation],
            })
        }
        UsageRead::Failed(error) => {
            let Some(identity) = fresh_identity(launch_config, project, &source) else {
                return Err(error);
            };
            let observation = AccountObservation {
                source: source.clone(),
                identity: Some(identity),
                auth: AccountAuthState::SignedIn,
                limits: Vec::new(),
                complete_limits: false,
                limits_failed: true,
                observed_at: now,
                capabilities: caps,
            };
            Ok(AccountDiscovery {
                source,
                observations: vec![observation],
            })
        }
    }
}

fn fresh_identity(
    launch_config: &AgentLaunchConfig,
    project: &Path,
    source: &crate::accounts::AccountSource,
) -> Option<AccountIdentity> {
    if let Ok((metadata, _)) = super::load_configuration_cleaned(launch_config, project)
        && let Some(identity) = metadata.account
    {
        super::cache_identity(source, &identity);
        return Some(identity);
    }
    super::cached_identity(source)
}

fn read_usage(mut command: Command, now: i64) -> UsageRead {
    command
        .args(["usage", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return UsageRead::Failed(format!("Start Antigravity usage check: {error}")),
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let read_out = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut out) = stdout {
            let _ = out.read_to_end(&mut buf);
        }
        buf
    });
    let read_err = thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut err) = stderr {
            let _ = err.read_to_end(&mut buf);
        }
        buf
    });

    let deadline = Instant::now() + USAGE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = read_out.join();
                let _ = read_err.join();
                return UsageRead::Failed("Antigravity usage check timed out".into());
            }
            Ok(None) => thread::sleep(Duration::from_millis(25)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = read_out.join();
                let _ = read_err.join();
                return UsageRead::Failed(format!("Wait for Antigravity usage check: {error}"));
            }
        }
    };
    let stdout = read_out.join().unwrap_or_default();
    let stderr = read_err.join().unwrap_or_default();
    if !status.success() {
        let err_text = String::from_utf8_lossy(&stderr);
        let out_text = String::from_utf8_lossy(&stdout);
        let combined = format!("{err_text}\n{out_text}");
        if is_signed_out_message(&combined) {
            return UsageRead::SignedOut;
        }
        let detail = err_text.trim();
        return UsageRead::Failed(if detail.is_empty() {
            format!("Antigravity usage check exited with {status}")
        } else {
            format!("Antigravity usage check failed: {detail}")
        });
    }
    let value: Value = match serde_json::from_slice(&stdout) {
        Ok(value) => value,
        Err(error) => {
            return UsageRead::Failed(format!("Decode Antigravity usage output: {error}"));
        }
    };
    match parse_usage_limits(&value, now) {
        Some(limits) => UsageRead::Limits(limits),
        None => UsageRead::Failed("Antigravity usage output omitted quota groups".into()),
    }
}

fn is_signed_out_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("please sign in")
        || lower.contains("not signed in")
        || lower.contains("not logged in")
        || lower.contains("login required")
}

pub(super) fn parse_usage_limits(value: &Value, now: i64) -> Option<Vec<AccountLimit>> {
    let groups = value.pointer("/command/data/groups")?.as_array()?;
    let mut limits = Vec::new();
    for group in groups {
        let group_name = group
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or_default();
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for bucket in buckets {
            let Some(fraction) = bucket
                .get("remaining_fraction")
                .and_then(Value::as_f64)
                .filter(|f| f.is_finite() && (0.0..=1.0).contains(f))
            else {
                continue;
            };
            let window = bucket
                .get("window")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            let duration_seconds = match window {
                "weekly" => Some(604_800),
                "5h" => Some(18_000),
                "daily" => Some(86_400),
                _ => None,
            };
            let key = bucket
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("{group_name}:{window}"));
            let label = bucket_label(
                group_name,
                window,
                bucket.get("name").and_then(Value::as_str),
            );
            let resets_at = bucket
                .get("reset_time")
                .and_then(Value::as_str)
                .and_then(|timestamp| {
                    time::OffsetDateTime::parse(
                        timestamp,
                        &time::format_description::well_known::Rfc3339,
                    )
                    .ok()
                })
                .map(time::OffsetDateTime::unix_timestamp)
                .filter(|timestamp| *timestamp > 0);
            limits.push(AccountLimit {
                key,
                label,
                pool_id: (!group_name.is_empty()).then(|| group_name.to_owned()),
                duration_seconds,
                remaining_percent: Some((fraction * 100.0).clamp(0.0, 100.0)),
                value: None,
                resets_at,
                observed_at: now,
            });
        }
    }
    Some(limits)
}

fn bucket_label(group_name: &str, window: &str, bucket_name: Option<&str>) -> String {
    if window == "weekly" {
        return if group_name.is_empty() {
            "Weekly".into()
        } else {
            group_name.to_owned()
        };
    }
    let window_label = match window {
        "5h" => "5 hours",
        "daily" => "Daily",
        _ => bucket_name.map(str::trim).unwrap_or(window),
    };
    match (group_name.is_empty(), window_label.is_empty()) {
        (false, false) => format!("{group_name} · {window_label}"),
        (false, true) => group_name.to_owned(),
        (true, false) => window_label.to_owned(),
        (true, true) => "Quota".into(),
    }
}

pub(super) fn request(
    mut command: Command,
    method: Option<&str>,
    cancelled: &AtomicBool,
) -> Result<(), String> {
    if !super::integrated_cli(&command) {
        return Err("Antigravity account controls require the agy CLI".into());
    }
    super::configure(&mut command, crate::HarnessAccessMode::Sandboxed)?;
    let (mut child, mut connection) = acp::catalog::spawn_catalog_child(&super::PROFILE, command)?;
    let result = (|| {
        let init = connection.initialize(&super::PROFILE)?;
        let id = if let Some(method) = method {
            if !init["authMethods"]
                .as_array()
                .is_some_and(|methods| methods.iter().any(|m| m["id"] == method))
            {
                return Err(
                    "The installed Antigravity CLI does not offer this sign-in method".into(),
                );
            }
            connection.send_request("authenticate", json!({"methodId":method}))?
        } else {
            if !init
                .pointer("/agentCapabilities/auth/logout")
                .is_some_and(|v| v.is_object())
            {
                return Err("This Antigravity version does not offer logout".into());
            }
            connection.send_request("logout", json!({}))?
        };
        let start = Instant::now();
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("Sign-in cancelled".into());
            }
            if start.elapsed() > Duration::from_secs(600) {
                return Err("Antigravity account request timed out".into());
            }
            if let Some(incoming) = connection.poll() {
                match incoming? {
                    acp::events::AcpInbound::Response { id: reply, .. } if reply == id => {
                        return Ok(());
                    }
                    acp::events::AcpInbound::Error {
                        id: reply,
                        rejection,
                    } if reply == id => return Err(rejection.to_string()),
                    _ => {}
                }
            } else if child.try_wait().map_err(|err| err.to_string())?.is_some() {
                return Err("Antigravity exited during authentication".into());
            }
            thread::sleep(Duration::from_millis(50));
        }
    })();
    drop(connection);
    let _ = child.kill();
    let _ = child.wait();
    result
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
