use super::*;

#[test]
fn parse_usage_limits_maps_groups_windows_and_skips_epoch_reset_times() {
    let payload = json!({
        "status": "SUCCESS",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {
                        "name": "Gemini Models",
                        "buckets": [
                            {
                                "id": "gemini-weekly",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 0.701,
                                "reset_time": "2026-12-13T07:24:03Z"
                            },
                            {
                                "id": "gemini-5h",
                                "name": "Five Hour Limit Remaining",
                                "window": "5h",
                                "remaining_fraction": 0.795,
                                "reset_time": "2026-12-08T15:34:48Z"
                            }
                        ]
                    },
                    {
                        "name": "Claude and GPT models",
                        "buckets": [
                            {
                                "id": "3p-weekly",
                                "name": "Weekly Limit Remaining",
                                "window": "weekly",
                                "remaining_fraction": 1.0,
                                "reset_time": "1970-01-01T00:00:00Z"
                            },
                            {
                                "id": "3p-5h",
                                "name": "Five Hour Limit Remaining",
                                "window": "5h",
                                "remaining_fraction": 1.0,
                                "reset_time": "1970-01-01T00:00:00Z"
                            }
                        ]
                    }
                ]
            }
        }
    });

    let limits = parse_usage_limits(&payload, 1_700_000_000).expect("parsed limits");
    assert_eq!(limits.len(), 4);

    assert_eq!(limits[0].key, "gemini-weekly");
    assert_eq!(limits[0].label, "Gemini Models");
    assert_eq!(limits[0].duration_seconds, Some(604_800));
    assert!((limits[0].remaining_percent.expect("percent") - 70.1).abs() < 0.01);
    assert!(limits[0].resets_at.is_some());

    assert_eq!(limits[1].key, "gemini-5h");
    assert_eq!(limits[1].label, "Gemini Models · 5 hours");
    assert_eq!(limits[1].duration_seconds, Some(18_000));
    assert!((limits[1].remaining_percent.expect("percent") - 79.5).abs() < 0.01);
    assert!(limits[1].resets_at.is_some());

    assert_eq!(limits[2].key, "3p-weekly");
    assert_eq!(limits[2].label, "Claude and GPT models");
    assert_eq!(limits[2].duration_seconds, Some(604_800));
    assert_eq!(limits[2].remaining_percent, Some(100.0));
    assert_eq!(limits[2].resets_at, None);

    assert_eq!(limits[3].key, "3p-5h");
    assert_eq!(limits[3].label, "Claude and GPT models · 5 hours");
    assert_eq!(limits[3].duration_seconds, Some(18_000));
    assert_eq!(limits[3].remaining_percent, Some(100.0));
    assert_eq!(limits[3].resets_at, None);

    assert!(parse_usage_limits(&json!({"status": "SUCCESS"}), 0).is_none());
}

#[cfg(unix)]
#[test]
fn read_accounts_combines_usage_limits_and_tier_and_detects_signed_out() {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = tempfile::tempdir().expect("tempdir");
    let home = directory.path().join("home");
    let project = directory.path().join("project");
    std::fs::create_dir_all(&home).expect("home");
    std::fs::create_dir_all(&project).expect("project");

    let agy = directory.path().join("agy");
    let signed_out_flag = directory.path().join("signed-out");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "usage" ] && [ "$2" = "--json" ]; then
    if [ -f "{flag}" ]; then
        printf '%s\n' 'Error: Please sign in to view account usage.' >&2
        exit 1
    fi
    printf '%s\n' '{{"status":"SUCCESS","command":{{"name":"usage","data":{{"groups":[{{"name":"Gemini Models","buckets":[{{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.66,"reset_time":"2026-12-13T07:24:03Z"}}]}}],"description":""}}}}}}'
    exit 0
fi
if [ "$1" = "acp" ]; then
    while IFS= read -r line; do
        id=$(printf '%s' "$line" | sed -n 's/.*"id":\([^,}}]*\).*/\1/p')
        case "$line" in
            *'"method":"initialize"'*) result='{{"protocolVersion":1,"agentCapabilities":{{}}}}' ;;
            *'"method":"session/new"'*)
                mkdir -p "{home}/.gemini/antigravity-cli/conversations"
                printf 'probe' > "{home}/.gemini/antigravity-cli/conversations/probe-1.db"
                result='{{"sessionId":"probe-1","models":{{"availableModels":[]}},"_meta":{{"antigravity":{{"tier":{{"id":"g1-pro-tier","name":"Google AI Pro"}}}}}}}}'
                ;;
            *'"method":"session/close"'*) result='{{}}' ;;
            *) exit 2 ;;
        esac
        printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$result"
    done
    exit 0
fi
exit 3
"#,
        flag = signed_out_flag.display(),
        home = home.display(),
    );
    std::fs::write(&agy, script).expect("write fixture");
    std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o700)).expect("chmod");

    let profile = crate::HarnessProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name: "Test Antigravity".into(),
        backend: crate::Backend::Antigravity,
        executable: agy.clone(),
        data_directory: None,
    };
    let config = AgentLaunchConfig {
        program: agy,
        profile_id: Some(profile.id.clone()),
        ..AgentLaunchConfig::default()
    };
    config.profiles.replace(vec![profile]).expect("profile");

    // Note: command environment uses the process's HOME; verify signed-in discovery
    let discovery = read_accounts(&config, &config, &project).expect("signed-in discovery");
    assert_eq!(discovery.observations.len(), 1);
    let obs = &discovery.observations[0];
    assert_eq!(obs.auth, AccountAuthState::SignedIn);
    assert!(obs.complete_limits);
    assert!(!obs.limits_failed);
    assert_eq!(
        obs.identity.as_ref().and_then(|id| id.plan.as_deref()),
        Some("Google AI Pro")
    );
    assert_eq!(obs.limits.len(), 1);
    assert_eq!(obs.limits[0].key, "gemini-weekly");
    assert_eq!(obs.limits[0].label, "Gemini Models");
    assert!((obs.limits[0].remaining_percent.expect("percent") - 66.0).abs() < 0.01);

    // Signed-out discovery
    std::fs::write(&signed_out_flag, "1").expect("flag");
    let signed_out = read_accounts(&config, &config, &project).expect("signed-out discovery");
    assert_eq!(signed_out.observations.len(), 1);
    assert_eq!(signed_out.observations[0].auth, AccountAuthState::SignedOut);
    assert!(signed_out.observations[0].identity.is_none());
    assert!(signed_out.observations[0].limits.is_empty());
}
