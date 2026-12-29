use super::*;

impl StateStore {
    // Path-only helpers seed and mutate legacy fixtures. Production callers
    // must supply the confirmed family and record backend outcomes.
    pub(crate) fn relocate_session_paths(
        &mut self,
        paths: &[(PathBuf, PathBuf)],
        target_project: &Path,
    ) -> Result<(), String> {
        self.relocate_session_paths_with_ids(paths, &[], target_project)
    }

    pub(crate) fn relocate_session_paths_with_ids(
        &mut self,
        paths: &[(PathBuf, PathBuf)],
        ids: &[(String, String)],
        target_project: &Path,
    ) -> Result<(), String> {
        let tx = self.operation_transaction()?;
        let members = unambiguous_ids(&tx, paths.iter().map(|(p, _)| p))?;
        let paths = paths
            .iter()
            .map(|(s, t)| (sessions::normalize_session_path(s), t.clone()))
            .collect();
        let ids = ids.iter().cloned().collect();
        let project_id = ensure_project(&tx, target_project, u64_to_i64(now_ms()))?;
        for Snapshot { member, .. } in snapshots(&tx, &members)? {
            member
                .relocated(&paths, &ids)?
                .apply(&tx, member.id, project_id)?;
        }
        tx.commit().map_err(|e| format!("Commit session move: {e}"))
    }

    pub(crate) fn delete_session_state(&mut self, paths: &[PathBuf]) -> Result<(), String> {
        let tx = self.operation_transaction()?;
        let members = unambiguous_ids(&tx, paths.iter())?;
        let checkouts = delete_members(&tx, &members)?;
        tx.commit()
            .map_err(|e| format!("Commit session deletion: {e}"))?;
        self.release_checkouts(checkouts);
        Ok(())
    }
}

fn unambiguous_ids<'a>(
    tx: &Transaction<'_>,
    paths: impl Iterator<Item = &'a PathBuf>,
) -> Result<Vec<i64>, String> {
    let legacy = legacy_session_locator_index(tx)?;
    let mut ids = BTreeSet::new();
    for path in paths {
        let locator = sessions::normalize_session_path(path);
        if let Some(id) = legacy_session_id_from_index(&legacy, &locator, None, None)? {
            ids.insert(id);
        }
    }
    Ok(ids.into_iter().collect())
}
