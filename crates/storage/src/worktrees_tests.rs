#[cfg(unix)]
#[test]
fn registered_worktree_can_be_listed_through_a_symlink() {
    use super::*;

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let source = root.join("source");
    std::fs::create_dir(&source).unwrap();
    git(&source, &["init", "-q"]).unwrap();
    git(
        &source,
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
    let parent = root.join("managed");
    std::fs::create_dir(&parent).unwrap();
    let alias = root.join("alias");
    std::os::unix::fs::symlink(&parent, &alias).unwrap();
    let path = parent.join("checkout");
    let branch = "farcaster/test";
    git(
        &source,
        &["worktree", "add", "-b", branch, path.to_str().unwrap()],
    )
    .unwrap();
    let through_alias = alias.join("checkout");
    let git_dir = PathBuf::from(git(&path, &["rev-parse", "--absolute-git-dir"]).unwrap());
    std::fs::write(
        git_dir.join("gitdir"),
        format!("{}\n", through_alias.join(".git").display()),
    )
    .unwrap();
    let listing = git(&source, &["worktree", "list", "--porcelain", "-z"]).unwrap();
    assert!(listing.contains(&format!("worktree {}\0", through_alias.display())));

    let tree = Worktree {
        owner_database: String::new(),
        base: git(&source, &["rev-parse", "HEAD"]).unwrap(),
        source,
        path,
        branch: branch.into(),
        removed: false,
    };
    assert!(tree.registered().unwrap());
    tree.verify().unwrap();
}
