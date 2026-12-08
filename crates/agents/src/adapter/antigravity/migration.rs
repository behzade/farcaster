use std::{
    collections::BTreeSet,
    fs,
    io::Read as _,
    path::{Path, PathBuf},
    time::Duration,
};

use rusqlite::{Connection, OpenFlags};

use crate::{
    Backend,
    adapter::session_storage::{SessionStoreMigrationPreview, SessionStoreMigrationReport},
};

pub(super) const MIGRATION_ID: &str = "antigravity-app-data-dir-v1";
pub(super) const LEGACY_APP_DATA_DIR: &str = "antigravity-acp";
pub(super) const DEFAULT_APP_DATA_DIR: &str = "antigravity-cli";

const SQLITE_BUSY_TIMEOUT: Duration = Duration::from_secs(5);

pub(super) fn inspect(
    command: &std::process::Command,
) -> Result<Option<SessionStoreMigrationPreview>, String> {
    if !super::integrated_cli(command) {
        return Ok(None);
    }
    let Some(home) = super::gemini_home(command) else {
        return Ok(None);
    };
    inspect_in(&home)
}

pub(super) fn copy_sessions(
    command: &std::process::Command,
) -> Result<SessionStoreMigrationReport, String> {
    if !super::integrated_cli(command) {
        return Err("Antigravity session migration requires the agy CLI".into());
    }
    let home = super::gemini_home(command)
        .ok_or_else(|| "Unable to locate the Antigravity home directory".to_owned())?;
    copy_sessions_in(&home)
}

pub(super) fn inspect_in(home: &Path) -> Result<Option<SessionStoreMigrationPreview>, String> {
    let source_dir = home.join(LEGACY_APP_DATA_DIR);
    let target_dir = home.join(DEFAULT_APP_DATA_DIR);
    let source_ids = session_ids_in(&source_dir)?;
    if source_ids.is_empty() {
        return Ok(None);
    }
    let target_ids = session_ids_in(&target_dir)?;
    let already_present_sessions = source_ids.intersection(&target_ids).count();
    let copyable_sessions = source_ids.len().saturating_sub(already_present_sessions);
    if copyable_sessions == 0 {
        return Ok(None);
    }
    Ok(Some(SessionStoreMigrationPreview {
        backend: Backend::Antigravity,
        migration_id: MIGRATION_ID,
        source_dir,
        target_dir,
        source_sessions: source_ids.len(),
        target_sessions_before: target_ids.len(),
        copyable_sessions,
        already_present_sessions,
    }))
}

pub(super) fn copy_sessions_in(home: &Path) -> Result<SessionStoreMigrationReport, String> {
    let source_dir = home.join(LEGACY_APP_DATA_DIR);
    let target_dir = home.join(DEFAULT_APP_DATA_DIR);
    let source_ids = session_ids_in(&source_dir)?;
    let target_ids = session_ids_in(&target_dir)?;
    let target_sessions_before = target_ids.len();
    let mut copied_sessions = 0;
    let mut skipped_existing_sessions = 0;
    let mut failed_sessions = Vec::new();

    let target_conversations = target_dir.join("conversations");
    if source_ids.iter().any(|id| !target_ids.contains(id)) {
        fs::create_dir_all(&target_conversations).map_err(|error| {
            format!(
                "create destination directory {}: {error}",
                target_conversations.display()
            )
        })?;
    }

    for id in &source_ids {
        if target_ids.contains(id) {
            skipped_existing_sessions += 1;
            continue;
        }
        match copy_single_session(&source_dir, &target_dir, id) {
            Ok(CopyOutcome::Copied) => copied_sessions += 1,
            Ok(CopyOutcome::AlreadyExists) => skipped_existing_sessions += 1,
            Err(error) => failed_sessions.push((id.clone(), error)),
        }
    }

    let target_sessions_after = session_ids_in(&target_dir)?.len();
    Ok(SessionStoreMigrationReport {
        backend: Backend::Antigravity,
        migration_id: MIGRATION_ID,
        source_dir,
        target_dir,
        source_sessions: source_ids.len(),
        target_sessions_before,
        target_sessions_after,
        copied_sessions,
        skipped_existing_sessions,
        failed_sessions,
    })
}

enum CopyOutcome {
    Copied,
    AlreadyExists,
}

fn copy_single_session(
    source_dir: &Path,
    target_dir: &Path,
    id: &str,
) -> Result<CopyOutcome, String> {
    let source_db = source_dir.join("conversations").join(format!("{id}.db"));
    let target_db = target_dir.join("conversations").join(format!("{id}.db"));
    if target_db.exists() {
        return Ok(CopyOutcome::AlreadyExists);
    }

    // Copy optional sidecars before committing the .db file so retries remain clean.
    let source_meta = source_dir.join("conversations").join(format!("{id}.meta"));
    let target_meta = target_dir.join("conversations").join(format!("{id}.meta"));
    copy_optional_file(&source_meta, &target_meta)?;

    let source_annotation = source_dir.join("annotations").join(format!("{id}.pbtxt"));
    let target_annotation = target_dir.join("annotations").join(format!("{id}.pbtxt"));
    copy_optional_file(&source_annotation, &target_annotation)?;

    let source_brain = source_dir.join("brain").join(id);
    let target_brain = target_dir.join("brain").join(id);
    copy_optional_dir(&source_brain, &target_brain)?;

    snapshot_sqlite_file(&source_db, &target_db)
}

fn session_ids_in(app_dir: &Path) -> Result<BTreeSet<String>, String> {
    let conversations = app_dir.join("conversations");
    let entries = match fs::read_dir(&conversations) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => {
            return Err(format!(
                "read Antigravity sessions in {}: {error}",
                conversations.display()
            ));
        }
    };
    let mut ids = BTreeSet::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            format!(
                "read Antigravity session entry in {}: {error}",
                conversations.display()
            )
        })?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(id) = name.strip_suffix(".db") else {
            continue;
        };
        if !valid_session_id(id) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() && meta.len() > 0 {
            ids.insert(id.to_owned());
        }
    }
    Ok(ids)
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn snapshot_sqlite_file(source: &Path, destination: &Path) -> Result<CopyOutcome, String> {
    let mut file = fs::File::open(source)
        .map_err(|error| format!("open {}: {error}", source.display()))?;
    if !file
        .metadata()
        .map_err(|error| format!("inspect {}: {error}", source.display()))?
        .is_file()
    {
        return Err(format!("{} is not a regular file", source.display()));
    }
    let mut header = [0_u8; 16];
    file.read_exact(&mut header)
        .map_err(|error| format!("read header of {}: {error}", source.display()))?;
    if &header != b"SQLite format 3\0" {
        return Err(format!("{} is not a SQLite database", source.display()));
    }
    let source =
        std::path::absolute(source).map_err(|error| format!("resolve source path: {error}"))?;
    let mut uri = url::Url::from_file_path(&source)
        .map_err(|()| format!("cannot convert {} to file URL", source.display()))?;
    uri.set_query(Some("mode=ro"));
    let connection = Connection::open_with_flags(
        uri.as_str(),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| format!("open SQLite session {}: {error}", source.display()))?;
    connection
        .busy_timeout(SQLITE_BUSY_TIMEOUT)
        .map_err(|error| format!("configure SQLite lock timeout: {error}"))?;

    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let output = tempfile::Builder::new()
        .prefix(".farcaster-migrate-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|error| format!("create temporary session file: {error}"))?;
    let output_path = output
        .path()
        .to_str()
        .ok_or_else(|| "destination directory must be valid UTF-8".to_owned())?;
    connection
        .execute("VACUUM main INTO ?1", [output_path])
        .map_err(|error| format!("copy SQLite session {}: {error}", source.display()))?;
    output
        .as_file()
        .sync_all()
        .map_err(|error| format!("sync copied session: {error}"))?;
    match output.persist_noclobber(destination) {
        Ok(_) => Ok(CopyOutcome::Copied),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(CopyOutcome::AlreadyExists)
        }
        Err(error) => Err(format!(
            "publish copied session {}: {}",
            destination.display(),
            error.error
        )),
    }
}

fn copy_optional_file(source: &Path, destination: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(source) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("inspect {}: {error}", source.display())),
    };
    if !meta.is_file() || destination.exists() {
        return Ok(());
    }
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|error| format!("create {}: {error}", parent.display()))?;
    let mut temp = tempfile::Builder::new()
        .prefix(".farcaster-migrate-")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|error| format!("stage {}: {error}", destination.display()))?;
    let mut input =
        fs::File::open(source).map_err(|error| format!("open {}: {error}", source.display()))?;
    std::io::copy(&mut input, temp.as_file_mut())
        .map_err(|error| format!("copy {}: {error}", source.display()))?;
    temp.as_file()
        .sync_all()
        .map_err(|error| format!("sync {}: {error}", destination.display()))?;
    match temp.persist_noclobber(destination) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(format!(
            "publish {}: {}",
            destination.display(),
            error.error
        )),
    }
}

fn copy_optional_dir(source: &Path, destination: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(source) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(format!("inspect {}: {error}", source.display())),
    };
    if !meta.is_dir() || destination.exists() {
        return Ok(());
    }
    let parent = destination
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|error| format!("create {}: {error}", parent.display()))?;
    let stage = tempfile::Builder::new()
        .prefix(".farcaster-migrate-")
        .tempdir_in(parent)
        .map_err(|error| format!("stage {}: {error}", destination.display()))?;
    copy_dir_contents(source, stage.path())?;
    let staged_path: PathBuf = stage.keep();
    if let Err(error) = fs::rename(&staged_path, destination) {
        let _ = fs::remove_dir_all(&staged_path);
        if destination.exists() {
            return Ok(());
        }
        return Err(format!("publish {}: {error}", destination.display()));
    }
    Ok(())
}

fn copy_dir_contents(source: &Path, destination: &Path) -> Result<(), String> {
    for entry in
        fs::read_dir(source).map_err(|error| format!("read {}: {error}", source.display()))?
    {
        let entry = entry.map_err(|error| format!("read {}: {error}", source.display()))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|error| format!("inspect {}: {error}", path.display()))?;
        let target = destination.join(entry.file_name());
        if meta.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|error| format!("create {}: {error}", target.display()))?;
            copy_dir_contents(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target)
                .map_err(|error| format!("copy {}: {error}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "migration_tests.rs"]
mod tests;
