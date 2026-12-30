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
    assert!(!provisional.supports_worktrees);
    store.set_project_mode(provisional.uid, true, 123).unwrap();
    let plain = store.project_location(&path).unwrap();
    assert_eq!(plain.default_path, path);
    assert_eq!(plain.mode_revision, 123);
    assert!(plain.is_default);
    assert!(!plain.supports_worktrees);
    assert!(!plain.new_directory);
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
    assert!(promoted.supports_worktrees);
    assert!(promoted.new_directory);
    assert_eq!(
        store.known_project_location(&linked).unwrap().unwrap().uid,
        uid
    );
}

#[test]
fn nested_default_worktree_keeps_its_directory_across_retry_and_archive() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let source = root.join("source");
    repository(&source);
    let relative = Path::new("services/api");
    let project = source.join(relative);
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("AGENTS.md"), "API instructions").unwrap();
    git(&source, &["add", "services"]).unwrap();
    commit(&source);
    let trust = root.join("project-trust.json");
    projects::apply(&trust, &project, projects::TrustChoice::TrustProject).unwrap();
    let db = root.join("state.sqlite");
    let mut store = StateStore::open_at(&db).unwrap();
    let registered = store.project_location(&project).unwrap();
    assert_eq!(registered.default_path, source);
    assert!(!registered.is_default && registered.supports_worktrees);
    let uid = registered.uid;
    store.set_default_directory(uid, &project).unwrap();
    store.set_project_mode(uid, true, 1).unwrap();
    let launch = store.project_location(&project).unwrap();
    assert_eq!(launch.default_path, project);
    assert!(launch.is_default && launch.new_directory);
    let parent = root.join("managed");
    let draft_id = "draft";
    let key = "desktop:draft:source";
    let path = store
        .reserve_session_worktree(&launch.default_path, draft_id, key, &parent)
        .unwrap();
    let checkout = path.parent().unwrap().parent().unwrap();
    assert_eq!(path, checkout.join(relative));
    assert_eq!(checkout.parent(), Some(parent.as_path()));
    assert_eq!(
        fs::read_to_string(path.join("AGENTS.md")).unwrap(),
        "API instructions"
    );
    let base = git(&source, &["rev-parse", "HEAD"]).unwrap();
    assert_eq!(
        store.session_worktree_base(&path).unwrap().as_deref(),
        Some(base.as_str())
    );
    assert_eq!(
        store.session_worktree_base(checkout).unwrap().as_deref(),
        Some(base.as_str())
    );
    assert_eq!(
        store
            .session_worktree_base(&checkout.with_extension("other"))
            .unwrap(),
        None
    );
    let backend = farcaster_repository::RepositoryBackend::discover(&path, Default::default())
        .unwrap()
        .unwrap();
    assert_eq!(backend.location().workspace_root, checkout);
    let mut status = backend.git_checkout().unwrap();
    assert!(status.linked_worktree);
    let recorded_base = store.session_worktree_base(&path).unwrap().unwrap();
    status.compare_to_base(&backend, &recorded_base).unwrap();
    let comparison = status.comparison.unwrap();
    assert_eq!(
        git(checkout, &["rev-parse", &comparison.commit]).unwrap(),
        base
    );
    projects::apply(&trust, &path, projects::TrustChoice::TrustProject).unwrap();
    assert!(!repository_allowed(&store.connection, &source));
    assert!(!repository_allowed(&store.connection, checkout));
    assert_eq!(store.project_location(&path).unwrap().uid, uid);
    let directories = store.available_project_directories(&launch).unwrap();
    assert!(directories.contains(&path));
    assert!(!directories.iter().any(|directory| directory == checkout));
    store.release_unused_worktree(&path).unwrap();
    assert!(!checkout.exists());
    assert_eq!(store.session_worktree_base(&path).unwrap(), None);
    drop(store);
    let mut store = StateStore::open_at(&db).unwrap();
    assert_eq!(
        store
            .reserve_session_worktree(&project, draft_id, key, &parent)
            .unwrap(),
        path
    );
    let mut draft = sessions::DraftSession::fresh(Some(agents::Backend::Codex), path.clone());
    draft.id = draft_id.into();
    let id = store.save_draft_with_identity(draft).unwrap();
    store.release_unused_worktree(&path).unwrap();
    assert!(path.exists());
    store.with_connection(|c|c.execute_batch("CREATE TRIGGER reject_archive BEFORE INSERT ON session_events BEGIN SELECT RAISE(FAIL,'archive failed'); END;")).unwrap();
    assert!(store.set_app_session_archived(id, true).is_err());
    assert!(path.exists());
    store
        .with_connection(|c| c.execute_batch("DROP TRIGGER reject_archive"))
        .unwrap();
    store.set_app_session_archived(id, true).unwrap();
    assert!(!checkout.exists());
    assert!(
        store
            .reserve_session_worktree(&project, draft_id, "desktop:another-key", &parent)
            .is_err()
    );
    store.restore_archived_directory(&path).unwrap();
    assert!(path.is_dir());
    assert!(
        store
            .load_drafts()
            .unwrap()
            .iter()
            .any(|d| d.app_session_id == id.get() && d.project == path && d.archived)
    );
    store.set_app_session_archived(id, true).unwrap();
    assert!(!checkout.exists());
    store.set_app_session_archived(id, false).unwrap();
    assert!(path.join("AGENTS.md").is_file());
}

#[cfg(unix)]
#[test]
fn linked_checkout_list_deduplicates_a_symlinked_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    trust_fixture(&root);
    let source = root.join("source");
    repository(&source);
    let parent = root.join("checkouts");
    fs::create_dir(&parent).unwrap();
    let alias = root.join("symlink");
    std::os::unix::fs::symlink(&parent, &alias).unwrap();
    let linked = parent.join("linked worktree");
    git(
        &source,
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    )
    .unwrap();
    let through_alias = alias.join("linked worktree");
    let git_dir = PathBuf::from(git(&linked, &["rev-parse", "--absolute-git-dir"]).unwrap());
    fs::write(
        git_dir.join("gitdir"),
        format!("{}\n", through_alias.join(".git").display()),
    )
    .unwrap();
    let listing = git(&source, &["worktree", "list", "--porcelain", "-z"]).unwrap();
    assert!(listing.contains(&format!("worktree {}\0", through_alias.display())));

    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    let checkout = store.project_location(&through_alias).unwrap();
    assert_eq!(checkout.default_path, source);
    assert!(checkout.supports_worktrees);
    assert_eq!(
        store.available_project_directories(&checkout).unwrap(),
        [linked.clone(), source],
    );

    // Older databases may have stored a default as printed by Git.
    store
        .connection
        .execute(
            "UPDATE project_identities SET default_path=?1 WHERE uid=?2",
            params![through_alias.to_str().unwrap(), checkout.uid],
        )
        .unwrap();
    let saved = store.known_project_location(&linked).unwrap().unwrap();
    assert_eq!(saved.default_path, linked);
    assert!(saved.is_default);

    fs::write(linked.join(".git"), "gitdir: /missing-git-directory").unwrap();
    assert!(store.project_location(&linked).is_err());
    assert!(
        store
            .project_location(&checkout.default_path)
            .unwrap()
            .is_default
    );
    assert_eq!(
        store.available_project_directories(&checkout).unwrap(),
        [checkout.default_path]
    );
}

#[test]
fn deleting_a_chat_releases_its_checkout_with_only_nested_trust() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let source = root.join("source");
    repository(&source);
    let project = source.join("api");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("tracked"), "api").unwrap();
    git(&source, &["add", "api"]).unwrap();
    commit(&source);
    let trust = root.join("project-trust.json");
    projects::apply(&trust, &project, projects::TrustChoice::TrustProject).unwrap();
    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    let path = store
        .session_worktree(&project, "attempt", &root.join("managed"))
        .unwrap();
    let checkout = path.parent().unwrap();
    projects::apply(&trust, &path, projects::TrustChoice::TrustProject).unwrap();
    assert!(!repository_allowed(&store.connection, checkout));
    let draft = sessions::DraftSession::fresh(Some(agents::Backend::Codex), path.clone());
    let id = store.save_draft_with_identity(draft).unwrap();
    let locator = root.join("chat.jsonl");
    store
        .with_connection(|c| {
            c.execute(
                "UPDATE sessions SET locator=?1 WHERE id=?2",
                params![locator.to_str().unwrap(), id.get()],
            )
        })
        .unwrap();
    store.delete_session_state(&[locator]).unwrap();
    assert!(!checkout.exists());
}

#[test]
fn a_project_directory_missing_from_git_can_retry_after_commit() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    trust_fixture(&root);
    let source = root.join("source");
    repository(&source);
    let project = source.join("services/api");
    fs::create_dir_all(&project).unwrap();
    fs::write(project.join("untracked"), "api").unwrap();
    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    let parent = root.join("managed");
    let error = store
        .session_worktree(&project, "attempt", &parent)
        .unwrap_err();
    assert!(error.contains("services/api"), "{error}");
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 1);
    git(&source, &["add", "services"]).unwrap();
    commit(&source);
    let path = store
        .session_worktree(&project, "attempt", &parent)
        .unwrap();
    assert!(path.join("untracked").is_file());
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
fn failed_git_inspection_preserves_checkout_identity_and_mode()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    trust_fixture(&root);
    let mut store = StateStore::open_at(&root.join("state.sqlite"))?;
    let checkout = root.join("repo");
    repository(&checkout);
    git(
        &checkout,
        &["remote", "add", "origin", "https://example.org/shared.git"],
    )?;
    let original = store.project_location(&checkout)?;
    store.set_project_mode(original.uid, true, 12)?;
    let config = checkout.join(".git/config");
    let saved = fs::read(&config)?;
    fs::write(&config, "[broken")?;
    assert!(store.project_location(&checkout).is_err());
    let other = root.join("other");
    fs::create_dir(&other)?;
    let catalog = store.catalog_project_locations([&checkout, &other])?;
    assert!(!catalog.contains_key(&checkout));
    assert!(catalog.contains_key(&other));
    assert_eq!(
        store.known_project_location(&checkout)?.unwrap().uid,
        original.uid
    );
    fs::write(config, saved)?;
    let restored = store.project_location(&checkout)?;
    assert_eq!(restored.uid, original.uid);
    assert!(restored.new_directory);
    assert_eq!(restored.mode_revision, 12);
    Ok(())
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
    let catalog = store.catalog_project_locations([&a, &b]).unwrap();
    let (first, second) = (&catalog[&a], &catalog[&b]);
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
    let broken = root.join("broken");
    repository(&broken);
    git(&broken, &["remote", "add", "origin", origin]).unwrap();
    store.project_location(&broken).unwrap();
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
        [&broken, &other, &primary].map(PathBuf::from)
    );
    fs::rename(&primary, root.join("moved")).unwrap();
    fs::write(broken.join(".git/config"), "[broken").unwrap();
    let recovered = &store.catalog_project_locations([&other]).unwrap()[&other];
    assert_eq!(recovered.default_path, other);
    assert_eq!(record.uid, recovered.uid);
    assert!(recovered.new_directory);
    assert_eq!(
        store.available_default_directories(recovered).unwrap(),
        std::slice::from_ref(&other)
    );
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
        let resolved = &store.catalog_project_locations([&linked]).unwrap()[&linked];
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

#[test]
fn catalog_reads_known_locations_during_wal_write_and_discovers_missing_paths()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    let db = root.join("state.sqlite");
    let known = root.join("known");
    let second = root.join("second");
    let missing = root.join("missing");
    trust_fixture(&root);
    repository(&known);
    git(
        &known,
        &["remote", "add", "origin", "https://example.org/repo.git"],
    )?;
    fs::create_dir(&second)?;
    let mut store = StateStore::open_at(&db)?;
    let location = store.project_location(&known)?;
    store.project_location(&second)?;
    let tx = store
        .connection
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute("UPDATE project_identities SET name='uncommitted'", [])?;
    // The writer cannot release until the project reader has finished.
    let mut reader = StateStore::open_at(&db)?;
    let alias = known.join("..").join("known");
    let file = root.join("former-checkout");
    fs::write(&file, "no longer a directory")?;
    let rows =
        reader.history_project_locations([&known, &second, &known, &alias, &missing, &file])?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[&known].name, location.name);
    assert_eq!(rows[&alias].uid, location.uid);
    assert_ne!(rows[&second].uid, location.uid);
    assert_eq!(reader.project_location(&known)?.uid, location.uid);
    assert_eq!(reader.project_location(&second)?.uid, rows[&second].uid);
    assert_eq!(reader.connection.total_changes(), 0);
    tx.rollback()?;

    fs::create_dir(&missing)?;
    let rows = reader.history_project_locations([&known, &missing])?;
    assert_eq!(rows[&known].uid, location.uid);
    assert_eq!(
        rows[&missing].uid,
        store
            .known_project_location(&missing)?
            .ok_or("missing location")?
            .uid
    );
    reader
        .connection
        .execute_batch("DROP TABLE project_locations")?;
    assert!(reader.history_project_locations([&known]).is_err());
    Ok(())
}

#[test]
fn reattached_worktree_follows_the_current_clone_identity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    trust_fixture(&root);
    let primary = root.join("first");
    let other = root.join("second");
    let linked = root.join("branch");
    let path = linked.to_str().unwrap();
    let mut store = StateStore::open_at(&root.join("state.sqlite")).unwrap();
    for repo in [&primary, &other] {
        repository(repo);
        git(
            repo,
            &["remote", "add", "origin", "https://example.org/shared.git"],
        )
        .unwrap();
        store.project_location(repo).unwrap();
    }
    git(&primary, &["worktree", "add", "--detach", path]).unwrap();
    let record = store.project_location(&linked).unwrap();
    git(&primary, &["worktree", "remove", path]).unwrap();
    git(&other, &["worktree", "add", "--detach", path]).unwrap();
    assert!(
        store
            .available_project_directories(&record)
            .unwrap()
            .contains(&linked)
    );
    // Change the main checkout alone without refreshing the saved roots.
    git(&other, &["remote", "remove", "origin"]).unwrap();
    git(&other, &["config", "extensions.worktreeConfig", "true"]).unwrap();
    let set_origin = |url| {
        git(&other, &["config", "--worktree", "remote.origin.url", url]).unwrap();
    };
    set_origin("https://example.org/shared.git");
    assert!(remote_identity(&linked).unwrap().is_none());
    assert!(
        store
            .available_project_directories(&record)
            .unwrap()
            .contains(&linked)
    );
    set_origin("https://example.org/different.git");
    let remaining = store.available_project_directories(&record).unwrap();
    assert_eq!(remaining, vec![primary]);
}
