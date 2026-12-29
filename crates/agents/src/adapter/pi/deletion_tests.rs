use super::*;
use tempfile::tempdir;

fn target(path: &Path, id: &str) -> SessionTarget {
    SessionTarget {
        harness: crate::Backend::Pi,
        id: id.into(),
        path: path.into(),
    }
}

const ROOT: &str = r#"{"type":"session","id":"root"}"#;
const CHILD: &str = r#"{"type":"session","id":"child"}"#;

#[test]
fn deletes_every_session_file_in_a_family() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let root = temp.path().join("root.jsonl");
    let child = temp.path().join("child.jsonl");
    fs::write(&root, ROOT)?;
    fs::write(&child, CHILD)?;

    assert!(delete_family(&[target(&root, "root"), target(&child, "child")])?.is_empty());

    assert!(!root.exists());
    assert!(!child.exists());
    assert!(fs::read_dir(temp.path())?.next().is_none());
    Ok(())
}

#[test]
fn restores_renamed_files_when_preparing_one_member_fails() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = tempdir()?;
    let root = temp.path().join("root.jsonl");
    let missing = temp.path().join("missing.jsonl");
    fs::write(&root, ROOT)?;

    let error = delete_family(&[target(&root, "root"), target(&missing, "missing")])
        .expect_err("missing family member should prevent deletion");

    assert!(error.contains("prepare session deletion"));
    assert_eq!(fs::read_to_string(root)?, ROOT);
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    Ok(())
}

#[test]
fn attempts_every_quarantine_cleanup_and_reports_leftovers() {
    let quarantines = vec![
        (
            PathBuf::from("root.jsonl"),
            PathBuf::from("root.quarantine"),
        ),
        (
            PathBuf::from("child.jsonl"),
            PathBuf::from("child.quarantine"),
        ),
    ];
    let mut attempted = Vec::new();

    let leftovers = remove_quarantines(&quarantines, |path| {
        attempted.push(path.to_path_buf());
        if path == Path::new("root.quarantine") {
            Err(std::io::Error::other("busy"))
        } else {
            Ok(())
        }
    });

    assert_eq!(
        attempted,
        vec![
            PathBuf::from("root.quarantine"),
            PathBuf::from("child.quarantine")
        ]
    );
    assert_eq!(
        leftovers,
        vec![(PathBuf::from("root.quarantine"), "busy".to_owned())]
    );
}

#[test]
fn restores_the_whole_batch_if_a_quarantined_file_has_changed()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let root = temp.path().join("root.jsonl");
    let child = temp.path().join("child.jsonl");
    fs::write(&root, ROOT)?;
    fs::write(&child, CHILD)?;
    let error = delete_family(&[target(&root, "root"), target(&child, "original")]).unwrap_err();
    assert!(error.contains("identity changed"));
    assert_eq!(fs::read_to_string(root)?, ROOT);
    assert_eq!(fs::read_to_string(child)?, CHILD);
    assert_eq!(fs::read_dir(temp.path())?.count(), 2);
    Ok(())
}
