use super::*;
use tempfile::tempdir;

type TestResult = Result<(), Box<dyn std::error::Error>>;

#[test]
fn moving_an_ordinary_fork_keeps_its_origin_without_worker_ownership() -> TestResult {
    let temp = tempdir()?;
    let source = temp.path().join("source.jsonl");
    let fork = temp.path().join("fork.jsonl");
    let destination = temp.path().join("destination");
    session(&source, "source", temp.path(), None, "history\n")?;
    session(&fork, "fork", temp.path(), Some(&source), "history\n")?;
    let moved = move_family(
        &[TransferMember {
            id: "fork".into(),
            path: fork,
            parent_id: None,
        }],
        "fork",
        temp.path(),
        &destination,
    )?;
    assert!(source.exists());
    assert_eq!(
        super::super::session_files::fork_source(&moved.root).as_deref(),
        Some("source")
    );
    Ok(())
}

fn session(path: &Path, id: &str, cwd: &Path, parent: Option<&Path>, body: &str) -> TestResult {
    let mut file = File::create(path)?;
    writeln!(
        file,
        "{}",
        serde_json::json!({"type":"session","version":3,"id":id,"cwd":cwd,"parentSession":parent,"unknown":"kept"})
    )?;
    write!(file, "{body}")?;
    Ok(())
}

#[test]
fn moves_family_and_preserves_ids_history_and_relationships() -> TestResult {
    let temp = tempdir()?;
    let source_project = temp.path().join("source-project");
    let target_project = temp.path().join("target-project");
    let source_dir = temp.path().join("source-sessions");
    let target_dir = temp.path().join("target-sessions");
    fs::create_dir_all(&source_project)?;
    fs::create_dir_all(&target_project)?;
    fs::create_dir_all(&source_dir)?;
    let root = source_dir.join("root.jsonl");
    let child = source_dir.join("child.jsonl");
    let grandchild = source_dir.join("grandchild.jsonl");
    session(&root, "root", &source_project, None, "root body\n")?;
    session(
        &child,
        "child",
        &source_project,
        Some(&root),
        "child body\n",
    )?;
    session(
        &grandchild,
        "grandchild",
        &source_project,
        Some(&child),
        "grandchild body\n",
    )?;
    let members = vec![
        TransferMember {
            path: root.clone(),
            id: "root".into(),
            parent_id: None,
        },
        TransferMember {
            path: child.clone(),
            id: "child".into(),
            parent_id: Some("root".into()),
        },
        TransferMember {
            path: grandchild.clone(),
            id: "grandchild".into(),
            parent_id: Some("child".into()),
        },
    ];

    let moved = move_family(&members, "root", &target_project, &target_dir)?;

    assert_eq!(moved.root, target_dir.join("root.jsonl"));
    assert!(!root.exists() && !child.exists() && !grandchild.exists());
    let root_text = fs::read_to_string(target_dir.join("root.jsonl"))?;
    let child_text = fs::read_to_string(target_dir.join("child.jsonl"))?;
    let grandchild_text = fs::read_to_string(target_dir.join("grandchild.jsonl"))?;
    assert!(root_text.contains("\"id\":\"root\""));
    assert!(root_text.contains("\"unknown\":\"kept\""));
    assert!(
        !root_text
            .lines()
            .next()
            .unwrap_or_default()
            .contains("parentSession")
    );
    assert!(root_text.ends_with("root body\n"));
    assert!(child_text.contains(&target_dir.join("root.jsonl").to_string_lossy().into_owned()));
    assert!(
        grandchild_text.contains(
            &target_dir
                .join("child.jsonl")
                .to_string_lossy()
                .into_owned()
        )
    );
    Ok(())
}

#[test]
fn in_place_move_rewrites_header_without_creating_a_duplicate() -> TestResult {
    let temp = tempdir()?;
    let source_project = temp.path().join("source-project");
    let target_project = temp.path().join("target-project");
    fs::create_dir(&source_project)?;
    fs::create_dir(&target_project)?;
    let root = temp.path().join("root.jsonl");
    session(&root, "root", &source_project, None, "body\n")?;
    let members = [TransferMember {
        path: root.clone(),
        id: "root".into(),
        parent_id: None,
    }];

    let moved = move_family(&members, "root", &target_project, temp.path())?;

    assert_eq!(moved.root, root);
    let text = fs::read_to_string(&root)?;
    assert!(text.contains(&target_project.to_string_lossy().into_owned()));
    assert!(text.ends_with("body\n"));
    assert_eq!(
        fs::read_dir(temp.path())?
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
            .count(),
        1
    );
    Ok(())
}

#[test]
fn destination_collision_leaves_source_untouched() -> TestResult {
    let temp = tempdir()?;
    let source_project = temp.path().join("source-project");
    let target_project = temp.path().join("target-project");
    let target_dir = temp.path().join("target-sessions");
    fs::create_dir(&source_project)?;
    fs::create_dir(&target_project)?;
    fs::create_dir(&target_dir)?;
    let root = temp.path().join("root.jsonl");
    session(&root, "root", &source_project, None, "source\n")?;
    fs::write(target_dir.join("root.jsonl"), "existing\n")?;
    let members = [TransferMember {
        path: root.clone(),
        id: "root".into(),
        parent_id: None,
    }];

    assert!(move_family(&members, "root", &target_project, &target_dir).is_err());
    assert!(root.exists());
    assert_eq!(
        fs::read_to_string(target_dir.join("root.jsonl"))?,
        "existing\n"
    );
    Ok(())
}

#[test]
fn malformed_member_leaves_every_source_untouched() -> TestResult {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    let target = temp.path().join("target");
    fs::create_dir(&project)?;
    let root = temp.path().join("root.jsonl");
    let child = temp.path().join("child.jsonl");
    session(&root, "root", &project, None, "root\n")?;
    fs::write(&child, "not json\n")?;
    let members = vec![
        TransferMember {
            path: root.clone(),
            id: "root".into(),
            parent_id: None,
        },
        TransferMember {
            path: child.clone(),
            id: "child".into(),
            parent_id: Some("root".into()),
        },
    ];

    assert!(move_family(&members, "root", &project, &target).is_err());
    assert!(root.exists() && child.exists());
    assert_eq!(fs::read_dir(&target)?.count(), 0);
    Ok(())
}

#[test]
fn move_rejects_a_header_that_would_be_too_large_to_reopen() -> TestResult {
    let dir = tempdir()?;
    let member = TransferMember {
        id: "root".into(),
        path: dir.path().join("root.jsonl"),
        parent_id: None,
    };
    let mut header = serde_json::json!({"type":"session","id":"root","cwd":"/","data":""});
    header["data"] =
        Value::String("x".repeat(session_files::MAX_HEADER_BYTES - header.to_string().len() - 1));
    let original = format!("{header}\nhistory\n");
    fs::write(&member.path, &original)?;
    session_files::check_session_id(&member.path, "root")?;
    let moved = move_family(
        std::slice::from_ref(&member),
        "root",
        dir.path(),
        &dir.path().join("moved"),
    );
    assert!(moved.is_err());
    assert_eq!(fs::read_to_string(&member.path)?, original);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_dangling_target_rolls_back_already_published_members() -> TestResult {
    let dir = tempdir()?;
    let destination = dir.path().join("moved");
    fs::create_dir(&destination)?;
    let members = ["root", "child"].map(|id| TransferMember {
        id: id.into(),
        path: dir.path().join(format!("{id}.jsonl")),
        parent_id: (id == "child").then(|| "root".into()),
    });
    for member in &members {
        session(&member.path, &member.id, dir.path(), None, "history\n")?;
    }
    let collision = destination.join("child.jsonl");
    std::os::unix::fs::symlink("missing", &collision)?;
    let error = move_family(&members, "root", dir.path(), &destination).unwrap_err();
    assert!(error.unconfirmed.is_empty());
    assert_eq!(fs::read_link(collision)?, Path::new("missing"));
    assert_eq!(fs::read_dir(&destination)?.count(), 1);
    for member in members {
        assert!(fs::read_to_string(member.path)?.ends_with("history\n"));
    }
    Ok(())
}

#[test]
fn separate_pi_subtrees_share_one_move_and_reject_a_replaced_source() -> TestResult {
    let dir = tempdir()?;
    let destination = dir.path().join("moved");
    let members = ["first", "second"].map(|id| TransferMember {
        id: id.into(),
        path: dir.path().join(format!("{id}.jsonl")),
        parent_id: None,
    });
    let first = &members[0].path;
    let second = &members[1].path;
    session(first, "first", dir.path(), None, "first body\n")?;
    session(second, "replacement", dir.path(), None, "other body\n")?;
    assert!(move_family(&members, "first", dir.path(), &destination).is_err());
    assert!(first.exists() && second.exists());
    assert!(fs::read_to_string(second)?.contains("other body"));
    assert_eq!(fs::read_dir(&destination)?.count(), 0);

    session(second, "second", dir.path(), None, "second body\n")?;
    let moved = move_family(&members, "first", dir.path(), &destination)?;
    assert_eq!(moved.paths.len(), 2);
    assert!(!first.exists() && !second.exists());
    assert_eq!(fs::read_dir(&destination)?.count(), 2);
    Ok(())
}
