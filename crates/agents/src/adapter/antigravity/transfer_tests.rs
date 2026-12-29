use super::*;
use crate::adapter::main_session;

#[cfg(unix)]
fn fixture_agy(
    directory: &Path,
    advertise_acp_delete: bool,
    fail_second_fork: bool,
) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt as _;

    let log = directory.join("agy.log");
    let agy = directory.join("agy");
    let delete_cap = if advertise_acp_delete {
        r#","delete":{}"#
    } else {
        ""
    };
    let fail_branch = if fail_second_fork {
        r#"
            *'"method":"session/fork"'*'"sessionId":"child-1"'*)
                printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"fork boom"}}\n' "$id"
                continue
                ;;
        "#
    } else {
        ""
    };
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "conversations" ] && [ "$2" = "clean" ] && [ "$3" = "--yes" ]; then
    printf 'cli-clean %s\n' "$4" >> "{log}"
    if [ "$4" = root-1 ] && [ -f "{log}.fail" ]; then exit 1; fi
    exit 0
fi
if [ "$1" = "acp" ]; then
    while IFS= read -r line; do
        id=$(printf '%s' "$line" | sed -n 's/.*"id":\([^,}}]*\).*/\1/p')
        case "$line" in
            *'"method":"initialize"'*)
                result='{{"protocolVersion":1,"agentCapabilities":{{"sessionCapabilities":{{"resume":{{}},"load":{{}},"fork":{{}}{delete_cap}}}}}}}'
                ;;
            {fail_branch}
            *'"method":"session/fork"'*'"sessionId":"root-1"'*)
                printf 'acp-fork root-1\n' >> "{log}"
                result='{{"sessionId":"root-moved","models":{{"availableModels":[]}}}}'
                ;;
            *'"method":"session/fork"'*'"sessionId":"child-1"'*)
                printf 'acp-fork child-1\n' >> "{log}"
                result='{{"sessionId":"child-moved","models":{{"availableModels":[]}}}}'
                ;;
            *'"method":"session/delete"'*)
                sid=$(printf '%s' "$line" | sed -n 's/.*"sessionId":"\([^"]*\)".*/\1/p')
                printf 'acp-delete %s\n' "$sid" >> "{log}"
                result='{{}}'
                ;;
            *'"method":"session/close"'*)
                result='{{}}'
                ;;
            *) exit 2 ;;
        esac
        printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$result"
    done
    exit 0
fi
exit 3
"#,
        log = log.display(),
        delete_cap = delete_cap,
        fail_branch = fail_branch,
    );
    std::fs::write(&agy, script).expect("write fixture");
    std::fs::set_permissions(&agy, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    (agy, log)
}

fn summary(path: PathBuf, id: &str, project: &Path, parent: Option<&str>) -> SessionSummary {
    SessionSummary::from_cached_for_harness(
        id.into(),
        Backend::Antigravity,
        path,
        project.to_path_buf(),
        String::new(),
        String::new(),
        String::new(),
        parent.map(str::to_owned),
        std::time::SystemTime::now(),
        0,
        farcaster_sessions::UsageSummary::default(),
        false,
        false,
        String::new(),
    )
}

fn config_for(agy: PathBuf, locators: PathBuf) -> AgentLaunchConfig {
    let profile = crate::HarnessProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name: "Antigravity transfer fixture".into(),
        backend: Backend::Antigravity,
        executable: agy.clone(),
        data_directory: None,
    };
    let config = AgentLaunchConfig {
        program: agy,
        profile_id: Some(profile.id.clone()),
        session_locator_root: Some(locators),
        ..AgentLaunchConfig::default()
    };
    config.profiles.replace(vec![profile]).expect("profile");
    config
}

#[cfg(unix)]
#[test]
fn delete_uses_acp_when_advertised_and_falls_back_to_cli_clean_otherwise() {
    for (advertise_acp, expected_line) in [
        (true, "acp-delete root-1"),
        (false, "cli-clean root-1"),
    ] {
        let dir = tempfile::tempdir().expect("tempdir");
        let (agy, log) = fixture_agy(dir.path(), advertise_acp, false);
        let config = config_for(agy, dir.path().join("locators"));
        delete_session(&config, "root-1").expect("delete succeeds");
        let recorded = std::fs::read_to_string(&log).expect("log");
        assert_eq!(recorded.trim(), expected_line);
    }
}

#[cfg(unix)]
#[test]
fn move_family_forks_to_destination_deletes_sources_and_reports_new_ids() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source_project = dir.path().join("proj-a");
    let target_project = dir.path().join("proj-b");
    std::fs::create_dir_all(&source_project).expect("proj-a");
    std::fs::create_dir_all(&target_project).expect("proj-b");

    let (agy, log) = fixture_agy(dir.path(), false, false);
    let config = config_for(agy, dir.path().join("locators"));
    let root_dir = config.locator_root().expect("locator root");
    let root_path =
        main_session::external_session_path(&root_dir, Backend::Antigravity, "root-1");
    let child_path = main_session::external_session_path(
        &root_dir,
        Backend::Antigravity,
        "child-1",
    );
    let family = [
        summary(root_path.clone(), "root-1", &source_project, None),
        summary(child_path.clone(), "child-1", &source_project, Some("root-1")),
    ];

    let transfer = move_family(&config, &family, &target_project).expect("move succeeds");
    let expected_root = main_session::external_session_path(
        &root_dir,
        Backend::Antigravity,
        "root-moved",
    );
    let expected_child = main_session::external_session_path(
        &root_dir,
        Backend::Antigravity,
        "child-moved",
    );
    assert_eq!(transfer.root, expected_root);
    assert_eq!(transfer.paths.get(&root_path), Some(&expected_root));
    assert_eq!(transfer.paths.get(&child_path), Some(&expected_child));
    assert_eq!(transfer.ids.get("root-1").map(String::as_str), Some("root-moved"));
    assert_eq!(
        transfer.ids.get("child-1").map(String::as_str),
        Some("child-moved")
    );

    let recorded = std::fs::read_to_string(&log).expect("log");
    assert_eq!(
        recorded.lines().collect::<Vec<_>>(),
        [
            "acp-fork root-1",
            "acp-fork child-1",
            "cli-clean root-1",
            "cli-clean child-1",
        ]
    );
}

#[cfg(unix)]
#[test]
fn uncertain_source_deletion_keeps_the_only_known_copy() {
    let dir = tempfile::tempdir().unwrap();
    let (agy, log) = fixture_agy(dir.path(), false, false);
    std::fs::write(dir.path().join("agy.log.fail"), "").unwrap();
    let config = config_for(agy, dir.path().join("locators"));
    let destination = dir.path().join("destination");
    std::fs::create_dir(&destination).unwrap();
    let family = [
        summary("root".into(), "root-1", dir.path(), None),
        summary("child".into(), "child-1", dir.path(), Some("root-1")),
    ];
    let error = move_family(&config, &family, &destination).unwrap_err();
    assert_eq!(error.unconfirmed, [family[0].target()]);
    assert!(error.message.contains("root-moved"));
    assert_eq!(
        std::fs::read_to_string(log).unwrap(),
        "acp-fork root-1\nacp-fork child-1\ncli-clean root-1\ncli-clean child-moved\n"
    );
}

#[cfg(unix)]
#[test]
fn move_family_rolls_back_created_forks_when_a_later_fork_fails() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source_project = dir.path().join("proj-a");
    let target_project = dir.path().join("proj-b");
    std::fs::create_dir_all(&source_project).expect("proj-a");
    std::fs::create_dir_all(&target_project).expect("proj-b");

    let (agy, log) = fixture_agy(dir.path(), false, true);
    let config = config_for(agy, dir.path().join("locators"));
    let root_dir = config.locator_root().expect("locator root");
    let root_path =
        main_session::external_session_path(&root_dir, Backend::Antigravity, "root-1");
    let child_path = main_session::external_session_path(
        &root_dir,
        Backend::Antigravity,
        "child-1",
    );
    let family = [
        summary(root_path, "root-1", &source_project, None),
        summary(child_path, "child-1", &source_project, Some("root-1")),
    ];

    let error = move_family(&config, &family, &target_project).expect_err("second fork fails");
    assert!(error.unconfirmed.is_empty());
    assert!(error.message.contains("fork boom"), "{error}");

    let recorded = std::fs::read_to_string(&log).expect("log");
    // Only the newly created fork (root-moved) is deleted; originals are untouched
    assert_eq!(
        recorded.lines().collect::<Vec<_>>(),
        ["acp-fork root-1", "cli-clean root-moved"]
    );
}

#[cfg(unix)]
#[test]
fn move_reports_the_first_profile_before_the_second_profile_fails() {
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("destination");
    std::fs::create_dir(&destination).unwrap();
    let (agy, log) = fixture_agy(dir.path(), false, true);
    let alias = dir.path().join("agy-work");
    std::os::unix::fs::symlink(&agy, &alias).unwrap();
    let config = config_for(alias, dir.path().join("locators"));
    let other = config_for(agy, dir.path().join("locators"));
    let first = config.selected_profile().unwrap().unwrap();
    let second = other.selected_profile().unwrap().unwrap();
    config.profiles.replace(vec![first, second]).unwrap();
    let external = |profile: &AgentLaunchConfig, id: &str| {
        main_session::external_session_path(
            &profile.locator_root().unwrap(),
            Backend::Antigravity,
            id,
        )
    };
    let family = [
        summary(external(&config, "root-1"), "root-1", dir.path(), None),
        summary(
            external(&other, "child-1"),
            "child-1",
            dir.path(),
            Some("root-1"),
        ),
    ];
    let mut completed = Vec::new();
    let result = crate::move_session_family_with_progress(
        &config,
        &family,
        &destination,
        |members, transfer| {
            assert_eq!(members, &family[..1]);
            assert_eq!(transfer.root, external(&config, "root-moved"));
            completed.push(transfer.ids["root-1"].clone());
            Ok(())
        },
    );
    assert!(result.unwrap_err().message.contains("fork boom"));
    assert_eq!(completed, ["root-moved"]);
    assert_eq!(
        std::fs::read_to_string(log).unwrap(),
        "acp-fork root-1\ncli-clean root-1\n"
    );
}
