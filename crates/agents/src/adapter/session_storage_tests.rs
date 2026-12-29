use super::*;
use crate::Backend;

const PI_HEADER: &str = "{\"type\":\"session\",\"id\":\"root\",\"cwd\":\"/project\"}\n";

fn summary(harness: Backend, path: PathBuf, id: &str) -> SessionSummary {
    SessionSummary::from_cached_for_harness(
        id.into(),
        harness,
        path,
        PathBuf::from("/project"),
        String::new(),
        String::new(),
        String::new(),
        None,
        std::time::SystemTime::now(),
        0,
        farcaster_sessions::UsageSummary::default(),
        true,
        false,
        String::new(),
    )
}

#[test]
fn unsupported_moves_never_touch_files_or_create_destination() {
    let temp = tempfile::tempdir().expect("test fixture");
    let source = temp.path().join("session.jsonl");
    let contents = r#"{"type":"session","id":"root","cwd":"/project"}"#;
    std::fs::write(&source, contents).expect("test fixture");
    let destination = temp.path().join("destination");
    for harness in [Backend::Cursor, Backend::Claude] {
        let session = summary(harness, source.clone(), "root");
        assert!(move_session_family(&[session], &destination).is_err());
        assert_eq!(
            std::fs::read_to_string(&source).expect("test fixture"),
            contents
        );
        assert!(!destination.exists());
    }
}

#[test]
fn mixed_harness_move_with_unsupported_member_fails_before_pi_mutation() {
    let temp = tempfile::tempdir().expect("test fixture");
    let root = temp.path().join("root.jsonl");
    std::fs::write(&root, PI_HEADER).expect("test fixture");
    let family = [
        summary(Backend::Pi, root.clone(), "root"),
        summary(
            Backend::Cursor,
            temp.path().join("cursor-cli/child"),
            "child",
        ),
    ];
    assert!(
        move_session_family(&family, &temp.path().join("destination"))
            .expect_err("mixed family with unsupported harness")
            .contains("not supported")
    );
    assert_eq!(
        std::fs::read_to_string(root).expect("test fixture"),
        PI_HEADER
    );
    assert!(!temp.path().join("destination").exists());
}

#[test]
fn mixed_harness_move_validates_all_profiles_before_pi_mutation() {
    let temp = tempfile::tempdir().expect("test fixture");
    let root = temp.path().join("root.jsonl");
    std::fs::write(&root, PI_HEADER).expect("test fixture");
    let missing_profile = uuid::Uuid::new_v4();
    let family = [
        summary(Backend::Pi, root.clone(), "root"),
        summary(
            Backend::Codex,
            temp.path()
                .join(format!("profiles/{missing_profile}/codex-cli/child")),
            "child",
        ),
    ];
    assert!(
        move_session_family(&family, &temp.path().join("destination"))
            .expect_err("mixed family with missing profile")
            .contains("unknown harness profile")
    );
    assert_eq!(
        std::fs::read_to_string(root).expect("test fixture"),
        PI_HEADER
    );
    assert!(!temp.path().join("destination").exists());
}

#[test]
fn mixed_supported_harness_family_passes_move_validation() {
    let family = [
        summary(
            Backend::Antigravity,
            PathBuf::from("/locators/antigravity-acp/root-1"),
            "root-1",
        ),
        summary(
            Backend::Codex,
            PathBuf::from("/locators/project-hash/codex-cli/child-1"),
            "child-1",
        ),
    ];
    validate_session_move(&family).expect("supported cross-harness family can move");
}

#[test]
fn deletion_validates_all_members_before_touching_any_file() {
    let temp = tempfile::tempdir().expect("test fixture");
    let root = temp.path().join("root.jsonl");
    std::fs::write(&root, PI_HEADER).expect("test fixture");
    for harness in [Backend::Codex, Backend::Cursor, Backend::OpenCode] {
        let targets = [
            summary(Backend::Pi, root.clone(), "root").target(),
            summary(harness, temp.path().join("unrecognized"), "child").target(),
        ];
        assert!(delete_session_family(&targets).is_err());
        assert_eq!(
            std::fs::read_to_string(&root).expect("test fixture"),
            PI_HEADER
        );
    }
}

#[test]
fn custom_profile_actions_require_the_matching_saved_profile() {
    let id = uuid::Uuid::new_v4();
    let custom = summary(
        Backend::Codex,
        PathBuf::from(format!("/locators/profiles/{id}/codex-cli/same")),
        "same",
    );
    let config = crate::AgentLaunchConfig::default();
    assert!(
        delete_session_family_with_config(&config, &[custom.target()])
            .expect_err("profile is missing")
            .contains("unknown harness profile")
    );
    assert!(
        move_session_family_with_config(&config, &[custom], Path::new("/project"))
            .expect_err("profile is missing")
            .contains("unknown harness profile")
    );
}

#[test]
fn pi_identity_does_not_depend_on_its_parent_directory_name() {
    let temp = tempfile::tempdir().expect("temporary directory");
    let directory = temp.path().join("codex-cli");
    std::fs::create_dir(&directory).expect("session directory");
    let path = directory.join("root.jsonl");
    std::fs::write(&path, "{\"type\":\"session\",\"id\":\"root\"}\n").expect("Pi header");
    assert!(load_session_history(Backend::Pi, &path, temp.path()).is_ok());
    assert!(delete_session_family(&[summary(Backend::Pi, path.clone(), "root").target()]).is_ok());
    assert!(!path.exists());
}

#[test]
fn history_requires_explicit_matching_harness_without_pi_fallback() {
    let temp = tempfile::tempdir().expect("test fixture");
    let path = temp.path().join("session.jsonl");
    std::fs::write(
        &path,
        "{\"type\":\"session\",\"id\":\"root\",\"cwd\":\"/project\"}\n",
    )
    .expect("test fixture");
    assert!(load_session_history(Backend::Pi, &path, temp.path()).is_ok());
    for harness in [Backend::Codex, Backend::Cursor, Backend::OpenCode] {
        assert!(
            load_session_history(harness, &path, temp.path()).is_err(),
            "{harness}"
        );
    }
}

#[test]
fn external_identity_must_match_both_harness_and_id() {
    let path = PathBuf::from("/locators/codex-cli/thread");
    assert!(
        validate_session_target(&summary(Backend::Codex, path.clone(), "thread").target()).is_ok()
    );
    assert!(
        validate_session_target(&summary(Backend::Codex, path.clone(), "other").target()).is_err()
    );
    assert!(validate_session_target(&summary(Backend::Cursor, path, "thread").target()).is_err());
}

#[test]
fn warmed_pi_history_still_requires_matching_backend() {
    let temp = tempfile::tempdir().expect("fixture");
    let path = temp.path().join("session.jsonl");
    std::fs::write(&path, PI_HEADER).expect("Pi history");
    let config = crate::AgentLaunchConfig::default();
    assert!(warm_session_history_for_profile(&config, Backend::Pi, &path, temp.path()).unwrap());
    load_session_history_for_profile(&config, Backend::Pi, &path, temp.path())
        .expect("select warmed Pi history");
    for backend in [
        Backend::Codex,
        Backend::Claude,
        Backend::Cursor,
        Backend::OpenCode,
    ] {
        assert!(
            load_session_history_for_profile(&config, backend, &path, temp.path()).is_err(),
            "cached Pi history must not satisfy {backend}"
        );
    }
}

#[test]
fn warmed_pi_history_still_validates_changed_or_deleted_profile() {
    let temp = tempfile::tempdir().expect("fixture");
    let profile = crate::HarnessProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name: "History fixture".into(),
        backend: Backend::Pi,
        executable: PathBuf::from("pi"),
        data_directory: None,
    };
    let config = crate::AgentLaunchConfig {
        profile_id: Some(profile.id.clone()),
        ..Default::default()
    };
    config
        .profiles
        .replace(vec![profile.clone()])
        .expect("profile");
    let directory = temp.path().join("profiles").join(&profile.id).join("pi");
    std::fs::create_dir_all(&directory).expect("profile directory");
    let path = directory.join("session.jsonl");
    std::fs::write(&path, PI_HEADER).expect("Pi history");
    assert!(warm_session_history_for_profile(&config, Backend::Pi, &path, temp.path()).unwrap());
    load_session_history_for_profile(&config, Backend::Pi, &path, temp.path())
        .expect("select warmed profile history");
    config
        .profiles
        .replace(vec![crate::HarnessProfile {
            backend: Backend::Claude,
            ..profile
        }])
        .expect("changed profile");
    let error = load_session_history_for_profile(&config, Backend::Pi, &path, temp.path())
        .expect_err("changed backend must fail despite cached history");
    assert!(error.contains("uses"), "{error}");
    config.profiles.replace(vec![]).expect("delete profile");
    let error = load_session_history_for_profile(&config, Backend::Pi, &path, temp.path())
        .expect_err("deleted profile must fail despite cached history");
    assert!(error.contains("unknown harness profile"), "{error}");
}

#[test]
fn profile_history_uses_current_claude_data_directory() {
    let temp = tempfile::tempdir().expect("fixture");
    let session_id = uuid::Uuid::new_v4().to_string();
    let mut profile = crate::HarnessProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name: "Custom Claude".into(),
        backend: Backend::Claude,
        executable: PathBuf::from("claude"),
        data_directory: None,
    };
    let config = crate::AgentLaunchConfig {
        profile_id: Some(profile.id.clone()),
        ..Default::default()
    };
    let locator = temp
        .path()
        .join("profiles")
        .join(&profile.id)
        .join("claude")
        .join(&session_id);
    for text in ["first profile directory", "changed profile directory"] {
        let root = temp.path().join(text);
        let project = root.join("projects/fixture");
        std::fs::create_dir_all(&project).expect("Claude project directory");
        let row = serde_json::json!({
            "type": "user", "uuid": "u", "parentUuid": null,
            "message": {"role": "user", "content": text}
        });
        std::fs::write(
            project.join(format!("{session_id}.jsonl")),
            format!("{row}\n"),
        )
        .expect("Claude history");
        profile.data_directory = Some(root);
        config
            .profiles
            .replace(vec![profile.clone()])
            .expect("profile");
        assert!(
            warm_session_history_for_profile(&config, Backend::Claude, &locator, temp.path())
                .unwrap()
        );
        for _ in 0..2 {
            let history =
                load_session_history_for_profile(&config, Backend::Claude, &locator, temp.path())
                    .expect("custom profile history");
            assert_eq!(history.messages.len(), 1);
            assert_eq!(history.messages[0]["content"][0]["text"], text);
        }
    }
}

#[test]
fn active_protocol_adapters_skip_warming_without_launching_a_process() {
    let temp = tempfile::tempdir().unwrap();
    for backend in [
        Backend::Codex,
        Backend::Cursor,
        Backend::Antigravity,
        Backend::OpenCode,
    ] {
        let profile = crate::HarnessProfile {
            id: uuid::Uuid::new_v4().to_string(),
            name: "No process for warming".into(),
            backend,
            executable: temp.path().join("missing-executable"),
            data_directory: Some(temp.path().join("missing-data")),
        };
        let config = crate::AgentLaunchConfig {
            profile_id: Some(profile.id.clone()),
            session_locator_root: Some(temp.path().to_path_buf()),
            ..Default::default()
        };
        config.profiles.replace(vec![profile]).unwrap();
        let locator = super::super::main_session::external_session_path(
            config.locator_root().as_deref().unwrap(),
            backend,
            "thread",
        );
        assert_eq!(
            warm_session_history_for_profile(&config, backend, &locator, temp.path()),
            Ok(false),
            "{backend}"
        );
        config.profiles.replace(vec![]).unwrap();
        assert!(
            warm_session_history_for_profile(&config, backend, &locator, temp.path()).is_err(),
            "skipping must still validate the profile"
        );
    }
}

#[test]
fn local_revision_tracks_the_same_file_as_pi_import() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("example.jsonl");
    std::fs::write(&path, PI_HEADER).unwrap();
    let config = crate::AgentLaunchConfig::default();
    let stamp = || local_history_revision(&config, Backend::Pi, &path, dir.path());
    let first = stamp().unwrap();
    let (_, imported) =
        load_session_history_for_import(&config, Backend::Pi, &path, dir.path(), None).unwrap();
    assert_eq!(imported.as_ref(), Some(&first));
    std::fs::write(&path, format!("{PI_HEADER}\n")).unwrap();
    assert_ne!(stamp().unwrap(), first);
    std::fs::remove_file(&path).unwrap();
    assert!(stamp().is_none());
}

#[test]
fn pi_replacement_and_missing_file_block_all_native_writes_and_restore() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared.jsonl");
    let original = summary(Backend::Pi, path.clone(), "pi_original");
    let target = original.target();
    let config = AgentLaunchConfig::default();
    let family = std::slice::from_ref(&original);
    let targets = std::slice::from_ref(&target);
    std::fs::write(&path, r#"{"type":"session","id":"pi_original"}"#).unwrap();
    validate_session_move_with_config(&config, family, dir.path()).unwrap();
    validate_session_delete_with_config(&config, family).unwrap();
    assert!(can_restore_session(&target));

    let replacement = r#"{"type":"session","id":"pi_replacement"}"#;
    std::fs::write(&path, replacement).unwrap();
    for missing in [false, true] {
        if missing {
            std::fs::remove_file(&path).unwrap();
        }
        assert!(!can_restore_session(&target));
        let destination = dir.path().join("destination");
        assert!(move_session_family(family, &destination).is_err());
        assert!(!destination.exists());
        assert!(
            crate::rename_session(&config, Backend::Pi, dir.path(), &path, &target.id, "new")
                .is_err()
        );
        assert!(delete_session_family(targets).is_err());
        if !missing {
            assert_eq!(std::fs::read_to_string(&path).unwrap(), replacement);
        }
    }
}

#[test]
fn pi_locator_only_records_resolve_native_parent_and_child_ids() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root.jsonl");
    let child = dir.path().join("child.jsonl");
    std::fs::write(&root, PI_HEADER).unwrap();
    std::fs::write(&child, r#"{"type":"session","id":"child"}"#).unwrap();
    let parent = summary(Backend::Pi, root.clone(), root.to_str().unwrap());
    let mut worker = summary(Backend::Pi, child.clone(), child.to_str().unwrap());
    worker.parent_session = Some(parent.id.clone());
    let targets = [parent.target(), worker.target()];
    let family = [parent, worker];
    let plan = plan_move(&AgentLaunchConfig::default(), &family, dir.path()).unwrap();
    let groups = &plan.groups;
    assert_eq!(groups[0].members[0].id, "root");
    assert_eq!(groups[0].members[1].id, "child");
    assert_eq!(groups[0].members[1].parent_session.as_deref(), Some("root"));
    assert!(can_restore_session(&targets[0]));
    assert!(
        validate_session_target(&summary(Backend::Pi, root.clone(), "root.jsonl").target())
            .is_err()
    );
    assert!(delete_session_family(&targets).unwrap().is_empty());
    assert!(!root.exists() && !child.exists());
}

#[test]
fn family_preflight_checks_capabilities_profiles_and_native_ids_before_execution() {
    let config = AgentLaunchConfig::default();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("root.jsonl");
    std::fs::write(&path, PI_HEADER).unwrap();
    let root = summary(Backend::Pi, path.clone(), "root");
    let profile = uuid::Uuid::new_v4();
    for invalid in [
        summary(Backend::Claude, dir.path().join("claude/thread"), "thread"),
        summary(
            Backend::Codex,
            dir.path()
                .join(format!("profiles/{profile}/codex-cli/thread")),
            "thread",
        ),
        summary(
            Backend::Antigravity,
            dir.path().join("antigravity-acp/-thread"),
            "-thread",
        ),
        summary(Backend::Codex, dir.path().join("codex-cli/thread"), "other"),
    ] {
        let family = [invalid, root.clone()];
        assert!(validate_session_delete_with_config(&config, &family).is_err());
        assert!(
            delete_session_family_with_progress(&config, &family, |_, _| panic!(
                "unexpected deletion"
            ))
            .is_err()
        );
        assert!(validate_session_move_with_config(&config, &family, dir.path()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), PI_HEADER);
    }
    let duplicate = summary(Backend::Codex, dir.path().join("codex-cli/root"), "root");
    assert!(validate_session_move_with_config(&config, &[root, duplicate], dir.path()).is_err());
}

#[test]
fn deletion_reports_completed_batch_before_later_group_fails() {
    let dir = tempfile::tempdir().unwrap();
    let profile = crate::HarnessProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name: "Separate files".into(),
        backend: Backend::Pi,
        executable: "pi".into(),
        data_directory: None,
    };
    let config = AgentLaunchConfig::default();
    let child = dir.path().join("child.jsonl");
    let mut child_row = summary(Backend::Pi, child.clone(), "child");
    child_row.profile_id = Some(profile.id.clone());
    config.profiles.replace(vec![profile]).unwrap();
    let root = dir.path().join("root.jsonl");
    std::fs::write(&root, PI_HEADER).unwrap();
    std::fs::write(&child, r#"{"type":"session","id":"child"}"#).unwrap();
    let family = [summary(Backend::Pi, root.clone(), "root"), child_row];
    validate_session_delete_with_config(&config, &family).unwrap();
    let replacement = r#"{"type":"session","id":"replacement"}"#;
    let mut completed = Vec::new();
    let error = delete_session_family_with_progress(&config, &family, |batch, leftovers| {
        assert!(leftovers.is_empty());
        completed.extend_from_slice(batch);
        assert!(!child.exists());
        std::fs::write(&root, replacement).unwrap();
        Ok(())
    })
    .unwrap_err();
    assert!(error.message.contains("identity changed"));
    assert_eq!(completed, [family[1].target()]);
    assert_eq!(std::fs::read_to_string(root).unwrap(), replacement);
}

#[test]
fn deletion_rejects_missing_wrong_backend_and_conflicting_saved_profiles_before_any_batch() {
    let dir = tempfile::tempdir().unwrap();
    let config = AgentLaunchConfig::default();
    let profile = |backend| crate::HarnessProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name: "Saved profile".into(),
        backend,
        executable: "fixture".into(),
        data_directory: None,
    };
    let saved = profile(Backend::Pi);
    let other = profile(Backend::Pi);
    let wrong = profile(Backend::Codex);
    let plain = dir.path().join("plain.jsonl");
    let profiled = dir
        .path()
        .join("profiles")
        .join(&other.id)
        .join("pi/profiled.jsonl");
    let root = dir.path().join("root.jsonl");
    std::fs::create_dir_all(profiled.parent().unwrap()).unwrap();
    for path in [&plain, &profiled, &root] {
        std::fs::write(path, PI_HEADER).unwrap();
    }
    config
        .profiles
        .replace(vec![saved.clone(), other, wrong.clone()])
        .unwrap();
    let mut unaffected = summary(Backend::Pi, root.clone(), "root");
    unaffected.profile_id = Some(saved.id.clone());
    for (path, profile, expected) in [
        (
            &plain,
            uuid::Uuid::new_v4().to_string(),
            "unknown harness profile",
        ),
        (&plain, wrong.id, "uses codex-cli"),
        (&profiled, saved.id, "does not match"),
    ] {
        let mut row = summary(Backend::Pi, path.clone(), "root");
        row.profile_id = Some(profile);
        let family = [row, unaffected.clone()];
        let preflight = validate_session_delete_with_config(&config, &family).unwrap_err();
        assert!(preflight.contains(expected), "{preflight}");
        assert_eq!(
            validate_session_move_with_config(&config, &family, dir.path()).unwrap_err(),
            preflight
        );
        let execution = delete_session_family_with_progress(&config, &family, |_, _| {
            panic!("unexpected deletion")
        })
        .unwrap_err();
        assert_eq!(execution.message, preflight);
        assert!(root.exists() && path.exists());
    }
    delete_session_family_with_config(&config, &[unaffected.target()]).unwrap();
    assert!(!root.exists());
}
