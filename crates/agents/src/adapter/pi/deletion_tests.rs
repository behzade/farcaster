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

    assert!(error.unconfirmed.is_empty());
    assert_eq!(fs::read_to_string(root)?, ROOT);
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    Ok(())
}

#[test]
fn rollback_never_overwrites_a_replacement() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let root = dir.path().join("root.jsonl");
    let child = dir.path().join("child.jsonl");
    fs::write(&root, ROOT)?;
    fs::write(&child, CHILD)?;
    let files = quarantine([(root.as_path(), "root"), (child.as_path(), "child")].into_iter())?;
    // Simulate a fallback that linked the first source but could not unlink it.
    #[cfg(unix)]
    fs::hard_link(&files[0].path, &root)?;
    let replacement = format!("{CHILD}\nreplacement\n");
    fs::write(&child, &replacement)?;
    let error = restore(&files, "interrupted".to_owned());
    assert_eq!(error.unconfirmed, [target(&child, "child")]);
    assert!(!files[0].path.exists());
    assert_eq!(fs::read_to_string(&child)?, replacement);
    assert_eq!(fs::read_to_string(&files[1].path)?, CHILD);
    assert_eq!(fs::read_to_string(&root)?, ROOT);
    Ok(())
}

#[test]
fn cleanup_continues_after_an_error() -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempdir()?;
    let root = dir.path().join("root.jsonl");
    let child = dir.path().join("child.jsonl");
    fs::write(&root, ROOT)?;
    fs::write(&child, CHILD)?;
    let files = quarantine([(root.as_path(), "root"), (child.as_path(), "child")].into_iter())?;
    let [first, second] = [&files[0].path, &files[1].path].map(Clone::clone);
    fs::remove_file(&first)?;
    fs::create_dir(&first)?;
    let remaining = discard(files);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].0, first);
    assert!(!second.exists());
    Ok(())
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
    assert!(error.message.contains("identity changed"));
    assert!(error.unconfirmed.is_empty());
    assert_eq!(fs::read_to_string(root)?, ROOT);
    assert_eq!(fs::read_to_string(child)?, CHILD);
    assert_eq!(fs::read_dir(temp.path())?.count(), 2);
    Ok(())
}
