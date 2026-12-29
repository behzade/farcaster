use super::*;
use std::{fs, process::Command};

#[test]
fn checkout_reports_each_file_once_and_reads_the_selected_layer() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path();
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .current_dir(cwd)
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        )
    };
    git(&["init", "-b", "phone-test"]);
    let page = || {
        let Response::CheckoutFiles(page) = read(
            cwd,
            BackendPreference::Git,
            CheckoutQuery::Files { offset: 0 },
        )
        .unwrap() else {
            panic!("expected files")
        };
        page
    };
    let count = || {
        let Response::CheckoutCount(count) =
            read(cwd, BackendPreference::Git, CheckoutQuery::Count).unwrap()
        else {
            panic!("expected only the count")
        };
        count
    };
    assert_eq!(count(), 0);
    assert_eq!(page().file_count, 0);
    fs::write(cwd.join("tracked.txt"), "original\n").unwrap();
    git(&["add", "tracked.txt"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.org",
        "commit",
        "-m",
        "baseline",
    ]);
    fs::write(cwd.join("tracked.txt"), "in index\n").unwrap();
    git(&["add", "tracked.txt"]);
    fs::write(cwd.join("tracked.txt"), "on disk\n").unwrap();
    fs::write(cwd.join("new.txt"), "untracked text\n").unwrap();
    let page = page();
    assert_eq!(page.branch, "phone-test");
    assert_eq!(page.file_count, 2);
    assert_eq!(count(), page.file_count);
    assert_eq!(page.files.len(), 3);
    for file in page.files {
        let Response::CheckoutDiff { patch, .. } = read(
            cwd,
            BackendPreference::Git,
            CheckoutQuery::Diff { key: file.key },
        )
        .unwrap() else {
            panic!("expected diff")
        };
        let expected = match file.status.as_str() {
            "M · Staged" => "-original\n+in index",
            "M · Unstaged" => "-in index\n+on disk",
            "? · Untracked" => "+untracked text",
            other => panic!("unexpected status {other}"),
        };
        assert!(patch.contains(expected), "{patch}");
    }
    assert!(
        read(
            cwd,
            BackendPreference::Git,
            CheckoutQuery::Diff { key: [0; 32] }
        )
        .is_err()
    );
}
