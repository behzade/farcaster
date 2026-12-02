use std::{path::Path, process::Command};

use super::*;

struct Repositories {
    _temp: tempfile::TempDir,
    publisher: PathBuf,
    client: PathBuf,
    backend: RepositoryBackend,
}

impl Repositories {
    fn new() -> Self {
        let temp = tempfile::tempdir().expect("test directory");
        let remote = temp.path().join("remote.git");
        let publisher = temp.path().join("publisher");
        let client = temp.path().join("client");
        git(
            temp.path(),
            &["init", "-q", "--bare", "-b", "main", &path(&remote)],
        );
        git(
            temp.path(),
            &["clone", "-q", &path(&remote), &path(&publisher)],
        );
        commit(&publisher, "base");
        git(&publisher, &["push", "-q", "origin", "main"]);
        git(
            temp.path(),
            &["clone", "-q", &path(&remote), &path(&client)],
        );
        let backend = backend(&client);
        Self {
            _temp: temp,
            publisher,
            client,
            backend,
        }
    }

    fn publish(&self, message: &str) {
        commit(&self.publisher, message);
        git(&self.publisher, &["push", "-q", "origin", "main"]);
    }

    fn observe(&self) -> GitCheckout {
        self.backend.git_checkout().expect("checkout status")
    }

    fn refresh(&self) -> GitCheckout {
        self.backend
            .refresh_git_upstream(&self.observe())
            .expect("fetch");
        self.observe()
    }
}

fn backend(repo: &Path) -> RepositoryBackend {
    RepositoryBackend::discover(repo, crate::BackendPreference::Git)
        .expect("discovery")
        .expect("Git")
}

fn path(path: &Path) -> String {
    path.to_str().expect("UTF-8 path").into()
}

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "git@example.test")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "git@example.test")
        .args(args)
        .output()
        .expect("Git command");
    assert!(
        output.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("UTF-8 output")
        .trim()
        .into()
}

fn commit(repo: &Path, message: &str) {
    std::fs::write(repo.join(message), message).expect("write fixture");
    git(repo, &["add", "--", message]);
    git(repo, &["commit", "-qm", message]);
}

#[test]
fn refresh_is_shared_by_linked_worktrees_but_reads_each_branch() {
    let fixture = Repositories::new();
    let worktree = fixture._temp.path().join("worktree");
    git(
        &fixture.client,
        &[
            "worktree",
            "add",
            "-qb",
            "feature",
            &path(&worktree),
            "main",
        ],
    );
    git(&worktree, &["branch", "--set-upstream-to", "origin/main"]);
    fixture.publish("published");
    let status = fixture.refresh();
    assert_eq!(status.sync_action(), Some(GitSync::FastForward));
    assert!(status.checked_at.is_some());
    let feature = backend(&worktree).git_checkout().expect("worktree status");
    assert_eq!(status.common_dir, feature.common_dir);
    assert_eq!(status.checked_at, feature.checked_at);

    fixture.publish("second");
    backend(&worktree)
        .refresh_git_upstream(&feature)
        .expect("cooldown");
    assert_eq!(fixture.observe().comparison.expect("comparison").behind, 1);
    assert_eq!(
        git(&fixture.client, &["log", "-1", "--format=%s", "HEAD"]),
        "base"
    );
}

#[test]
fn update_fast_forwards_or_rebases_and_push_remains_separate() {
    let fixture = Repositories::new();
    git(&fixture.client, &["config", "user.name", "Test"]);
    git(
        &fixture.client,
        &["config", "user.email", "git@example.test"],
    );
    fixture.publish("first");
    let behind = fixture.refresh();
    fixture
        .backend
        .sync_git_checkout(&behind, GitSync::FastForward, || true)
        .expect("fast-forward");
    assert_eq!(git(&fixture.client, &["log", "-1", "--format=%s"]), "first");

    commit(&fixture.client, "local");
    let ahead = fixture.observe();
    assert_eq!(ahead.sync_action(), Some(GitSync::Push));
    fixture.publish("second");
    assert!(
        fixture
            .backend
            .sync_git_checkout(&ahead, GitSync::Push, || true)
            .is_err()
    );
    let diverged = fixture.observe();
    assert_eq!(diverged.sync_action(), Some(GitSync::Rebase));
    fixture
        .backend
        .sync_git_checkout(&diverged, GitSync::Rebase, || true)
        .expect("rebase");
    assert_eq!(
        git(&fixture.client, &["log", "-2", "--format=%s"]),
        "local\nsecond"
    );
    assert_eq!(
        git(
            &fixture.publisher,
            &["log", "-1", "--format=%s", "origin/main"]
        ),
        "second"
    );

    let rebased = fixture.observe();
    assert_eq!(rebased.sync_action(), Some(GitSync::Push));
    fixture
        .backend
        .sync_git_checkout(&rebased, GitSync::Push, || true)
        .expect("push");
    assert_eq!(fixture.observe().sync_action(), None);
}

#[test]
fn dirty_checkout_and_changed_rebase_target_are_never_updated_implicitly() {
    let fixture = Repositories::new();
    fixture.publish("remote-one");
    let behind = fixture.refresh();
    std::fs::write(fixture.client.join("untracked"), "").expect("file");
    let dirty = fixture.observe();
    assert!(dirty.dirty);
    assert_eq!(dirty.sync_action(), None);
    assert!(
        fixture
            .backend
            .sync_git_checkout(&behind, GitSync::FastForward, || true)
            .is_err()
    );
    std::fs::remove_file(fixture.client.join("untracked")).expect("remove fixture");

    commit(&fixture.client, "local");
    let diverged = fixture.observe();
    fixture.publish("remote-two");
    assert!(
        fixture
            .backend
            .sync_git_checkout(&diverged, GitSync::Rebase, || true)
            .is_err()
    );
    assert_eq!(
        git(&fixture.client, &["log", "-2", "--format=%s"]),
        "local\nbase"
    );
}
