use super::*;

#[test]
fn launch_requires_the_matching_helper_next_to_the_server() {
    let directory = tempfile::tempdir().expect("test operation should succeed");
    let mut command = std::process::Command::new(directory.path().join("agy_acp_server.par"));
    assert!(
        configure(&mut command, crate::HarnessAccessMode::Sandboxed)
            .expect_err("invalid test input must fail")
            .contains("matching helper")
    );
    let helper = directory.path().join(if cfg!(windows) {
        "localharness_external.exe"
    } else {
        "localharness_external"
    });
    std::fs::write(&helper, "fixture").expect("test operation should succeed");
    configure(&mut command, crate::HarnessAccessMode::Sandboxed)
        .expect("test operation should succeed");
    assert!(
        command
            .get_envs()
            .any(|(key, value)| key == "ANTIGRAVITY_HARNESS_PATH"
                && value == Some(helper.as_os_str()))
    );
}

#[test]
fn history_uses_the_conversation_working_directory_from_the_stored_meta() {
    let home = tempfile::tempdir().expect("test operation should succeed");
    let conversations = home.path().join("antigravity-cli").join("conversations");
    std::fs::create_dir_all(&conversations).expect("test operation should succeed");
    std::fs::write(
        conversations.join("saved-session.meta"),
        serde_json::json!({"cwd": "/saved/project"}).to_string(),
    )
    .expect("test operation should succeed");
    assert_eq!(
        conversation_project_in(home.path(), "antigravity-cli", "saved-session"),
        Some(std::path::PathBuf::from("/saved/project"))
    );
    assert_eq!(
        conversation_project_in(home.path(), "antigravity-cli", "missing"),
        None
    );
    std::fs::write(conversations.join("broken.meta"), b"not json".to_vec())
        .expect("test operation should succeed");
    assert_eq!(
        conversation_project_in(home.path(), "antigravity-cli", "broken"),
        None
    );
}

#[test]
fn integrated_cli_uses_the_default_store_and_requested_access_mode() {
    for (mode, policy) in [
        (crate::HarnessAccessMode::Sandboxed, "--sandbox"),
        (
            crate::HarnessAccessMode::Full,
            "--dangerously-skip-permissions",
        ),
    ] {
        let mut command = std::process::Command::new(PROFILE.command);
        configure(&mut command, mode).expect("configure integrated CLI");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["acp", policy]);
        assert!(
            !command
                .get_envs()
                .any(|(key, _)| key == "ANTIGRAVITY_HARNESS_PATH")
        );
    }
}

#[test]
fn only_a_reported_account_tier_creates_an_account_observation() {
    let response = serde_json::json!({"_meta":{"antigravity":{"tier":{"id":"g1-pro-tier","name":"Google AI Pro"}}}});
    let identity = account_identity(&response).expect("reported tier");
    assert_eq!(identity.plan.as_deref(), Some("Google AI Pro"));
    assert!(identity.principal_id.is_none());
    assert!(identity.email.is_none());
    assert!(account_identity(&serde_json::json!({"_meta":{"antigravity":{"tier":{}}}})).is_none());
}

#[test]
fn tier_metadata_retains_the_id_and_only_an_https_upgrade_link() {
    let identity = |uri| {
        account_identity(&serde_json::json!({"_meta":{"antigravity":{"tier":{
            "name":"Pro","id":"pro-1","upgradeUri":uri
        }}}}))
        .expect("tier")
    };
    assert_eq!(
        identity("https://example.test/plans").plan_id.as_deref(),
        Some("pro-1")
    );
    assert_eq!(
        identity("https://example.test/plans")
            .upgrade_url
            .as_deref(),
        Some("https://example.test/plans")
    );
    assert!(identity("file:///tmp/plan").upgrade_url.is_none());
}

#[cfg(unix)]
#[test]
fn account_actions_use_the_negotiated_method_and_same_store() {
    use std::os::unix::fs::PermissionsExt as _;
    let directory = tempfile::tempdir().expect("private test store");
    let agy = directory.path().join("agy");
    std::fs::write(&agy,r#"#!/bin/sh
test "$1" = "acp" || exit 1
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([^,}]*\).*/\1/p')
    case "$line" in
        *'"method":"initialize"'*) result='{"protocolVersion":1,"agentCapabilities":{"auth":{"logout":{}}},"authMethods":[{"id":"gemini-api-key","name":"API key"}]}' ;;
        *'"method":"authenticate"'*'"methodId":"gemini-api-key"'* | *'"method":"logout"'*) result='{}' ;;
        *) exit 2 ;;
    esac
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#).expect("fixture");
    std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o700)).expect("executable");
    for method in [Some("gemini-api-key"), None] {
        super::auth::request(std::process::Command::new(&agy), method, &false.into())
            .expect("account action");
    }
    assert!(
        super::auth::request(
            std::process::Command::new(agy),
            Some("unavailable"),
            &false.into()
        )
        .is_err()
    );
}

#[cfg(unix)]
#[test]
fn antigravity_session_fork_calls_acp_fork_and_loads_inherited_history() {
    use crate::adapter::backend::BackendAdapter as _;
    use std::os::unix::fs::PermissionsExt as _;

    let directory = tempfile::tempdir().expect("tempdir");
    let project = directory.path().join("project");
    let locators = directory.path().join("locators");
    std::fs::create_dir_all(&project).expect("project");
    std::fs::create_dir_all(&locators).expect("locators");

    let agy = directory.path().join("agy");
    let no_fork_flag = directory.path().join("no-fork");
    let script = format!(
        r#"#!/bin/sh
while IFS= read -r line; do
    id=$(printf '%s' "$line" | sed -n 's/.*"id":\([^,}}]*\).*/\1/p')
    case "$line" in
        *'"method":"initialize"'*)
            if [ -f "{no_fork}" ]; then
                result='{{"protocolVersion":1,"agentCapabilities":{{"sessionCapabilities":{{"resume":{{}},"load":{{}}}}}}}}'
            else
                result='{{"protocolVersion":1,"agentCapabilities":{{"sessionCapabilities":{{"resume":{{}},"load":{{}},"fork":{{}}}}}}}}'
            fi
            ;;
        *'"method":"session/load"'*)
            printf '{{"jsonrpc":"2.0","method":"session/update","params":{{"sessionId":"src-1","update":{{"sessionUpdate":"user_message_chunk","content":{{"type":"text","text":"inherited prompt"}}}}}}}}\n'
            result='{{"models":{{"availableModels":[]}}}}'
            ;;
        *'"method":"session/fork"'*'"sessionId":"src-1"'*)
            result='{{"sessionId":"fork-2","models":{{"availableModels":[]}}}}'
            ;;
        *'"method":"session/close"'*)
            result='{{}}'
            ;;
        *) exit 2 ;;
    esac
    printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$result"
done
"#,
        no_fork = no_fork_flag.display()
    );
    std::fs::write(&agy, script).expect("write fixture");
    std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o700)).expect("chmod");

    let profile = crate::HarnessProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name: "Fork test".into(),
        backend: Backend::Antigravity,
        executable: agy.clone(),
        data_directory: None,
    };
    let config = crate::AgentLaunchConfig {
        program: agy,
        profile_id: Some(profile.id.clone()),
        session_locator_root: Some(locators.clone()),
        ..crate::AgentLaunchConfig::default()
    };
    config.profiles.replace(vec![profile]).expect("profile");

    let source_path = super::super::main_session::external_session_path(
        &config.locator_root().expect("locator root"),
        Backend::Antigravity,
        "src-1",
    );
    let mut transport = AntigravityAdapter
        .spawn(
            &config,
            crate::SessionLaunch {
                harness: Backend::Antigravity,
                session_id: Some("src-1".into()),
                project: project.clone(),
                start: crate::SessionStart::Fork(source_path.clone()),
                wake: None,
                service_tier: None,
            },
        )
        .expect("fork should succeed");

    // Verify forked session emits a new session id and replays inherited history
    let expected_fork_path = super::super::main_session::external_session_path(
        &config.locator_root().expect("locator root"),
        Backend::Antigravity,
        "fork-2",
    );
    let mut saw_state = false;
    let mut saw_history = false;
    transport
        .send(crate::SessionCommand::LoadState)
        .expect("load state");
    transport
        .send(crate::SessionCommand::LoadHistory)
        .expect("load history");
    for _ in 0..50 {
        while let Some(event) = transport.poll() {
            if let crate::SessionEvent::Response(response) = event {
                match response.result {
                    Ok(crate::SessionResponsePayload::LoadState(state)) => {
                        assert_eq!(state.session_id, "fork-2");
                        assert_eq!(
                            state.session_file.as_deref(),
                            expected_fork_path.to_str()
                        );
                        saw_state = true;
                    }
                    Ok(crate::SessionResponsePayload::LoadHistory(
                        crate::SessionHistory::Replace { messages, .. },
                    )) => {
                        assert_eq!(messages.len(), 1);
                        assert_eq!(messages[0]["content"][0]["text"], "inherited prompt");
                        saw_history = true;
                    }
                    _ => {}
                }
            }
        }
        if saw_state && saw_history {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(saw_state, "expected forked session state");
    assert!(saw_history, "expected inherited fork history");

    // Older agy without sessionCapabilities.fork must fail with a clear error
    std::fs::write(&no_fork_flag, "1").expect("flag");
    let error = AntigravityAdapter
        .spawn(
            &config,
            crate::SessionLaunch {
                harness: Backend::Antigravity,
                session_id: Some("src-1".into()),
                project,
                start: crate::SessionStart::Fork(source_path),
                wake: None,
                service_tier: None,
            },
        )
        .err()
        .expect("fork without capability must fail");
    assert!(error.contains("session fork"), "{error}");
}
