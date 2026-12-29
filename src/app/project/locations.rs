use super::trust;
use std::path::{Path, PathBuf};

pub(in crate::app) fn open_store() -> Result<crate::storage::StateStore, String> {
    crate::storage::StateStore::open_at(&crate::app::persistence::state_path()?)
}

pub(in crate::app) fn worktree(source: &Path, draft: &str, key: &str) -> Result<PathBuf, String> {
    if !trust::repository_execution_allowed(source)? {
        return Err("Trust this project before creating a worktree.".into());
    }
    let mut store = open_store()?;
    let path = store.reserve_session_worktree(
        source,
        draft,
        key,
        &crate::app::paths::data_dir()?.join("worktrees"),
    )?;
    if trust::saved_decision(&path)?.is_none() {
        trust::apply(&path, crate::projects::TrustChoice::TrustProject)?;
    }
    store.project_location(&path)?;
    Ok(path)
}

pub(in crate::app) fn revision(previous: i64) -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    now.max(previous.saturating_add(1))
}

pub(in crate::app) fn load(
    path: &Path,
) -> Result<(crate::storage::ProjectLocation, Vec<PathBuf>), String> {
    load_checked(path, None)
}

pub(in crate::app) fn load_checked(
    path: &Path,
    expected: Option<[u8; 16]>,
) -> Result<(crate::storage::ProjectLocation, Vec<PathBuf>), String> {
    let mut store = open_store()?;
    let location = store.project_location(path)?;
    if expected.is_some_and(|uid| uid != location.uid) {
        return Err("The repository at this directory changed. Select the project again.".into());
    }
    let directories = store.available_project_directories(&location)?;
    Ok((location, directories))
}
