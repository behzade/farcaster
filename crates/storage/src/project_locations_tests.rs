use super::*;
use std::fs;

fn trust_fixture(root: &Path) {
    projects::apply(
        &root.join("project-trust.json"),
        root,
        projects::TrustChoice::TrustProject,
    )
    .unwrap();
}

fn repository(path: &Path) {
    fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q"]).unwrap();
    fs::write(path.join("tracked"), "committed").unwrap();
    fs::write(path.join(".gitignore"), "ignored\n").unwrap();
    git(path, &["add", "."]).unwrap();
    commit(path);
}

fn commit(path: &Path) {
    git(
        path,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.org",
            "-c",
            "commit.gpgSign=false",
            "commit",
            "-qm",
            "fixture",
            "--allow-empty",
        ],
    )
    .unwrap();
}

#[test]
fn separate_hosts_share_identity_and_keep_local_defaults() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    trust_fixture(&root);
    let mut uid = None;
    for (host, url) in [
        ("machine-one", "git@github.com:org/project.git"),
        ("machine-two", "https://github.com/org/project"),
    ] {
        let path = root.join(host);
        repository(&path);
        git(&path, &["remote", "add", "origin", url]).unwrap();
        let db = root.join(format!("{host}.sqlite"));
        let mut store = StateStore::open_at(&db).unwrap();
        let linked = root.join(format!("{host}-linked"));
        git(
            &path,
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        )
        .unwrap();
        let location = store.project_location(&linked).unwrap();
        assert_eq!(location.default_path, path);
        assert_eq!(location.name, "project");
        assert!(!location.new_directory);
        assert_eq!(location.uid, *uid.get_or_insert(location.uid));
        assert_eq!(store.project_location(&path).unwrap().uid, location.uid);
        let other = root.join(format!("{host}-independent"));
        repository(&other);
        assert_ne!(store.project_location(&other).unwrap().uid, location.uid);
        let clone = root.join(format!("{host}-clone"));
        repository(&clone);
        git(&clone, &["remote", "add", "origin", url]).unwrap();
        assert_eq!(store.project_location(&clone).unwrap().default_path, path);
        assert!(
            store
                .available_project_directories(&location)
                .unwrap()
                .contains(&clone)
        );
        store.set_default_directory(location.uid, &clone).unwrap();
        assert_eq!(store.project_location(&path).unwrap().default_path, clone);
        assert!(store.set_default_directory(location.uid, &other).is_err());
        store.set_project_mode(location.uid, true, 2).unwrap();
        store.set_project_mode(location.uid, false, 1).unwrap();
        drop(store);
        assert!(
            StateStore::open_at(&db)
                .unwrap()
                .project_location(&linked)
                .unwrap()
                .new_directory
        );
    }
}

#[test]
fn worktree_archive_preserves_files_commits_and_shared_sessions() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    trust_fixture(&root);
    let source = root.join("source");
    repository(&source);
    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    let parent = root.join("managed");
    fs::write(source.join("tracked"), "staged").unwrap();
    git(&source, &["add", "tracked"]).unwrap();
    fs::write(source.join("tracked"), "unstaged").unwrap();
    fs::write(source.join("local"), "untracked").unwrap();
    let identity = store.project_location(&source).unwrap().uid;
    for case in [
        "clean",
        "shared",
        "tracked",
        "untracked",
        "ignored",
        "commit",
        "manual",
        "nested",
        "hidden-index-edit",
    ] {
        let path = if case == "manual" {
            let path = root.join("manual");
            git(
                &source,
                &["worktree", "add", "--detach", path.to_str().unwrap()],
            )
            .unwrap();
            path
        } else {
            let path = store.session_worktree(&source, case, &parent).unwrap();
            assert_eq!(
                store.session_worktree(&source, case, &parent).unwrap(),
                path
            );
            path
        };
        assert_eq!(store.project_location(&path).unwrap().uid, identity);
        assert_eq!(
            fs::read_to_string(path.join("tracked")).unwrap(),
            "committed"
        );
        assert!(!path.join("local").exists());
        let draft = || sessions::DraftSession::fresh(Some(agents::Backend::Codex), path.clone());
        let id = store.save_draft_with_identity(draft()).unwrap();
        match case {
            "shared" => {
                store.save_draft_with_identity(draft()).unwrap();
            }
            "tracked" | "untracked" | "ignored" => fs::write(path.join(case), "keep").unwrap(),
            "nested" => {
                let child = path.join("nested");
                fs::create_dir(&child).unwrap();
                store
                    .save_draft_with_identity(sessions::DraftSession::fresh(
                        Some(agents::Backend::Codex),
                        child,
                    ))
                    .unwrap();
            }
            "hidden-index-edit" => {
                git(&path, &["update-index", "--assume-unchanged", "tracked"]).unwrap();
                fs::write(path.join("tracked"), "hidden").unwrap();
            }
            "commit" => commit(&path),
            _ => {}
        }
        store.set_app_session_archived(id, true).unwrap();
        assert_eq!(path.exists(), case != "clean", "{case}");
        store.set_app_session_archived(id, false).unwrap();
        assert!(path.exists(), "{case}");
        if case != "manual" {
            assert!(store.set_default_directory(identity, &path).is_err());
        }
        if case == "clean" {
            assert_eq!(
                git(&path, &["rev-parse", "HEAD"]).unwrap(),
                git(&source, &["rev-parse", "HEAD"]).unwrap()
            );
        }
    }
}

#[test]
fn concurrent_sends_reuse_the_checkout_and_a_database_copy_cannot_retire_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    trust_fixture(&root);
    let source = root.join("source");
    repository(&source);
    let db = root.join("state.sqlite");
    let parent = root.join("managed");
    let mut store = StateStore::open_at(&db).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let path = std::thread::scope(|scope| {
        let run = || {
            let mut store = StateStore::open_at(&db).unwrap();
            barrier.wait();
            store.session_worktree(&source, "retry", &parent).unwrap()
        };
        let other = scope.spawn(run);
        let path = run();
        assert_eq!(other.join().unwrap(), path);
        path
    });
    let draft = sessions::DraftSession::fresh(Some(agents::Backend::Codex), path.clone());
    let session = store.save_draft_with_identity(draft).unwrap();
    let copy = root.join("copy.sqlite");
    crate::snapshot_database(&db, &copy).unwrap();
    let mut copied = StateStore::open_at(&copy).unwrap();
    copied.set_app_session_archived(session, true).unwrap();
    assert!(path.exists());
    store.set_app_session_archived(session, true).unwrap();
    assert!(!path.exists());
    store.set_app_session_archived(session, false).unwrap();
    assert!(path.exists());
}

#[test]
fn upgrade_preserves_existing_session_ids_and_working_directories() {
    let root = tempfile::tempdir().unwrap();
    trust_fixture(root.path());
    let db = root.path().join("state.sqlite");
    let source = root.path().join("checkout");
    repository(&source);
    let sibling = root.path().join("linked");
    git(
        &source,
        &["worktree", "add", "--detach", sibling.to_str().unwrap()],
    )
    .unwrap();
    let mut store = StateStore::open_at(&db).unwrap();
    let draft = sessions::DraftSession::fresh(
        Some(agents::Backend::Codex),
        sibling.canonicalize().unwrap(),
    );
    let id = store.save_draft_with_identity(draft.clone()).unwrap();
    store.with_connection(|c|c.execute_batch("DROP TABLE managed_worktrees; DROP TABLE project_locations; DROP TABLE project_roots; DROP TABLE project_identities; UPDATE meta SET value='30' WHERE key='schema_version'")).unwrap();
    drop(store);
    let mut migrated = StateStore::open_at(&db).unwrap();
    let session = migrated.load_drafts().unwrap().pop().unwrap();
    assert_eq!(session.id, draft.id);
    assert_eq!(session.app_session_id, id.get());
    assert_eq!(session.project, sibling.canonicalize().unwrap());
    assert_eq!(
        migrated.project_location(&session.project).unwrap().uid,
        migrated.project_location(&source).unwrap().uid
    );
}

#[test]
fn learns_git_identity_after_init_and_adding_origin() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    trust_fixture(&root);
    let path = root.join("original");
    fs::create_dir(&path).unwrap();
    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    let provisional = store.project_location(&path).unwrap();
    store.set_project_mode(provisional.uid, true, 123).unwrap();
    repository(&path);
    let linked = root.join("linked");
    git(
        &path,
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    )
    .unwrap();
    assert_eq!(
        store.project_location(&linked).unwrap().uid,
        provisional.uid
    );
    let url = "https://example.org/shared.git";
    git(&path, &["remote", "add", "origin", url]).unwrap();
    let other = root.join("other");
    repository(&other);
    git(&other, &["remote", "add", "origin", url]).unwrap();
    let uid = store.project_location(&other).unwrap().uid;
    let promoted = store.project_location(&path).unwrap();
    assert_eq!(promoted.uid, uid);
    assert!(
        store
            .previous_project_ids(uid)
            .unwrap()
            .contains(&provisional.uid)
    );
    assert_eq!(promoted.mode_revision, 123);
    assert!(promoted.new_directory);
    assert_eq!(
        store.known_project_location(&linked).unwrap().unwrap().uid,
        uid
    );
}

#[test]
fn canceled_worktree_can_retry_and_archive_failure_preserves_working_directory() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    trust_fixture(&root);
    let source = root.join("source");
    repository(&source);
    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    let parent = root.join("managed");
    let path = store.session_worktree(&source, "attempt", &parent).unwrap();
    store.release_unused_worktree(&path).unwrap();
    assert!(!path.exists());
    assert_eq!(
        store.session_worktree(&source, "attempt", &parent).unwrap(),
        path
    );
    let draft = sessions::DraftSession::fresh(Some(agents::Backend::Codex), path.clone());
    let id = store.save_draft_with_identity(draft.clone()).unwrap();
    store.release_unused_worktree(&path).unwrap();
    assert!(path.exists());
    store.with_connection(|c|c.execute_batch("CREATE TRIGGER reject_archive BEFORE INSERT ON session_events BEGIN SELECT RAISE(FAIL,'archive failed'); END;")).unwrap();
    assert!(store.set_app_session_archived(id, true).is_err());
    assert!(path.exists());
    store
        .with_connection(|c| c.execute_batch("DROP TRIGGER reject_archive"))
        .unwrap();
    store.set_app_session_archived(id, true).unwrap();
    assert!(!path.exists());
    assert!(
        store
            .reserve_session_worktree(&source, &draft.id, "desktop:another-key", &parent)
            .is_err()
    );
    store.restore_archived_directory(&path).unwrap();
    assert!(path.is_dir());
    assert!(
        store
            .load_drafts()
            .unwrap()
            .iter()
            .any(|d| d.app_session_id == id.get() && d.archived)
    );
}

#[test]
fn revoked_trust_retains_the_tree_and_a_replaced_checkout_cannot_resume() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    trust_fixture(&root);
    let source = root.join("source");
    repository(&source);
    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    let path = store
        .session_worktree(&source, "reserved", &root.join("managed"))
        .unwrap();
    let id = store
        .save_draft_with_identity(sessions::DraftSession::fresh(
            Some(agents::Backend::Codex),
            path.clone(),
        ))
        .unwrap();
    let trust = root.join("project-trust.json");
    projects::apply(&trust, &source, projects::TrustChoice::DistrustProject).unwrap();
    store.set_app_session_archived(id, true).unwrap();
    assert!(path.exists());
    assert!(store.restore_archived_directory(&path).is_err());
    projects::apply(&trust, &source, projects::TrustChoice::TrustProject).unwrap();
    git(
        &source,
        &[
            "worktree",
            "move",
            path.to_str().unwrap(),
            root.join("moved").to_str().unwrap(),
        ],
    )
    .unwrap();
    repository(&path);
    assert!(store.restore_archived_directory(&path).is_err());
    assert!(store.set_app_session_archived(id, false).is_err());
    assert!(
        store
            .load_drafts()
            .unwrap()
            .iter()
            .any(|d| d.app_session_id == id.get() && d.archived)
    );
}

#[test]
fn changing_one_clones_remote_keeps_each_default_in_its_own_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    trust_fixture(&root);
    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    let a = root.join("a");
    let b = root.join("b");
    for p in [&a, &b] {
        repository(p);
        git(
            p,
            &["remote", "add", "origin", "https://example.org/shared.git"],
        )
        .unwrap();
        assert_eq!(store.project_location(p).unwrap().default_path, a);
    }
    git(
        &a,
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.org/different.git",
        ],
    )
    .unwrap();
    let first = store.project_location(&a).unwrap();
    let second = store.project_location(&b).unwrap();
    assert_ne!(first.uid, second.uid);
    assert_eq!(first.default_path, a);
    assert_eq!(second.default_path, b);
    // B is now the last local member of the shared remote. Another host may
    // still have it, so changing B must never publish an alias for that remote.
    store.set_project_mode(second.uid, true, 15).unwrap();
    git(
        &b,
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.org/third.git",
        ],
    )
    .unwrap();
    let third = store.project_location(&b).unwrap();
    assert!(
        !store
            .previous_project_ids(third.uid)
            .unwrap()
            .contains(&second.uid)
    );
    assert!(!third.new_directory);
}

#[test]
fn missing_default_recovers_to_a_registered_clone_and_skips_managed_worktrees() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    trust_fixture(&root);
    let primary = root.join("primary");
    let other = root.join("other");
    let db = root.join("state.sqlite");
    let mut store = StateStore::open_at(&db).unwrap();
    repository(&primary);
    let origin = "https://example.org/shared.git";
    git(&primary, &["remote", "add", "origin", origin]).unwrap();
    let record = store.project_location(&primary).unwrap();
    store.set_project_mode(record.uid, true, 1).unwrap();
    let managed = store
        .session_worktree(&primary, "existing", &root.join("managed"))
        .unwrap();
    store.project_location(&managed).unwrap();
    repository(&other);
    git(&other, &["remote", "add", "origin", origin]).unwrap();
    store.project_location(&other).unwrap();
    assert!(
        store
            .available_project_directories(&record)
            .unwrap()
            .contains(&managed)
    );
    assert_eq!(
        store.available_default_directories(&record).unwrap(),
        [&other, &primary].map(PathBuf::from)
    );
    fs::rename(&primary, root.join("moved")).unwrap();
    let recovered = store.project_location(&primary).unwrap();
    assert_eq!(recovered.default_path, other);
    assert_eq!(record.uid, recovered.uid);
    assert!(recovered.new_directory);
    assert!(
        StateStore::open_at(&db)
            .unwrap()
            .project_location(&other)
            .unwrap()
            .is_default
    );
}

#[test]
fn private_ssh_users_and_home_relative_paths_are_distinct_projects() {
    let key = |s| remote_key(s).unwrap();
    assert_ne!(key("alice@host:repo.git"), key("bob@host:repo.git"));
    assert_ne!(key("alice@host:repo.git"), key("ssh://alice@host/repo.git"));
    assert_eq!(
        key("alice@host:/repo.git"),
        key("ssh://alice@host/repo.git")
    );
    assert_eq!(
        key("git@github.com:team/repo.git"),
        key("https://github.com/team/repo")
    );
}

#[test]
fn trusting_a_known_linked_checkout_promotes_its_provisional_id() {
    for index_primary in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let source = root.join("primary");
        repository(&source);
        git(
            &source,
            &["remote", "add", "origin", "https://example.org/shared.git"],
        )
        .unwrap();
        let linked = root.join("linked");
        git(
            &source,
            &["worktree", "add", "--detach", linked.to_str().unwrap()],
        )
        .unwrap();
        let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
        let local = store.project_location(&linked).unwrap();
        store.set_project_mode(local.uid, true, 9).unwrap();
        trust_fixture(&root);
        if index_primary {
            store.project_location(&source).unwrap();
        }
        let resolved = store.project_location(&linked).unwrap();
        assert_ne!(resolved.uid, local.uid);
        assert_eq!(resolved.default_path, source);
        assert!(
            store
                .previous_project_ids(resolved.uid)
                .unwrap()
                .contains(&local.uid)
        );
        assert!(resolved.new_directory);
        assert_eq!(store.project_location(&source).unwrap().uid, resolved.uid);
    }
}

#[test]
fn a_repurposed_default_is_replaced_before_the_next_launch() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    trust_fixture(&root);
    let primary = root.join("first");
    let other = root.join("second");
    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    for path in [&primary, &other] {
        repository(path);
        git(
            path,
            &["remote", "add", "origin", "https://example.org/shared.git"],
        )
        .unwrap();
        assert_eq!(store.project_location(path).unwrap().default_path, primary);
    }
    git(
        &primary,
        &[
            "remote",
            "set-url",
            "origin",
            "https://example.org/other.git",
        ],
    )
    .unwrap();
    let retained = store.project_location(&other).unwrap();
    assert_eq!(retained.default_path, other);
    assert_ne!(store.project_location(&primary).unwrap().uid, retained.uid);
}
