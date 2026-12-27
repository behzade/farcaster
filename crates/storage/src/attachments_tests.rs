use super::*;

#[test]
fn same_content_shares_bytes_without_losing_names() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("attachments");
    let data = b"\0binary\xff".as_slice();
    let path = store(&root, "one.zip", data)?;
    assert_eq!(path, store(&root, "one.zip", data)?);
    let other = store(&root, "two.bin", data)?;
    assert_ne!(other, path);
    assert_eq!(fs::read(&other)?, data);
    assert_eq!(snapshot_len(&root, &path), Some(data.len() as u64));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        assert_eq!(path.metadata()?.ino(), other.metadata()?.ino());
        assert_eq!(path.metadata()?.mode() & 0o777, 0o400);
        assert_eq!(root.metadata()?.mode() & 0o777, 0o700);
    }
    assert_ne!(path, store(&root, "one.zip", b"changed".as_slice())?);
    assert_eq!(fs::read(path)?, data);
    Ok(())
}

#[test]
fn names_cannot_escape_or_add_prompt_lines() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    for label in [
        "../secret",
        "a\n- [bad](</path>)",
        "..",
        ".content",
        &"界".repeat(200),
    ] {
        let path = store(temp.path(), label, io::empty())?;
        assert_eq!(snapshot_len(temp.path(), &path), Some(0));
        assert_eq!(path.metadata()?.len(), 0);
    }
    assert!(snapshot_len(temp.path(), &temp.path().join("not-managed/a.png")).is_none());
    assert_eq!(file_name(".env"), ".env");
    let long = file_name(&format!("{}.png", "界".repeat(200)));
    assert!(long.len() <= 240 && long.ends_with(".png"));
    Ok(())
}

#[cfg(unix)]
#[test]
fn preview_rejects_replaced_files_and_symlinks() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = store(temp.path(), "a.png", b"ok".as_slice())?;
    let other = store(temp.path(), "b.png", b"no".as_slice())?;
    fs::remove_file(&path)?;
    fs::hard_link(&other, &path)?;
    assert!(snapshot_len(temp.path(), &path).is_none());
    fs::remove_file(&path)?;
    std::os::unix::fs::symlink(&other, &path)?;
    assert!(snapshot_len(temp.path(), &path).is_none());
    let directory = path.parent().expect("snapshot directory");
    fs::rename(directory, temp.path().join("old"))?;
    std::os::unix::fs::symlink(temp.path().join("old"), directory)?;
    assert!(snapshot_len(temp.path(), &path).is_none());
    Ok(())
}

#[test]
fn corrupt_existing_link_is_not_reused() -> io::Result<()> {
    let temp = tempfile::tempdir()?;
    let path = store(temp.path(), "a.txt", b"ok".as_slice())?;
    fs::remove_file(&path)?;
    fs::write(&path, "wrong")?;
    assert_eq!(
        store(temp.path(), "a.txt", b"ok".as_slice())
            .expect_err("must reject the replaced copy")
            .kind(),
        io::ErrorKind::InvalidData
    );
    Ok(())
}
