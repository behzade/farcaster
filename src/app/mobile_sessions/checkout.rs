use std::{collections::HashSet, path::Path};

use farcaster_pairing::sessions::{
    CHECKOUT_PAGE_SIZE, CheckoutFile, CheckoutPage, CheckoutQuery, Response,
};
use farcaster_repository::{
    BackendPreference, ChangeLayer, RepositoryBackend, SnapshotIdentity, WorkingCopyChange,
};
use sha2::{Digest, Sha256};

fn layer_name(layer: ChangeLayer) -> &'static str {
    match layer {
        ChangeLayer::GitIndex => "Staged",
        ChangeLayer::GitWorkingTree => "Unstaged",
        ChangeLayer::GitConflict => "Conflict",
        ChangeLayer::GitUntracked => "Untracked",
        ChangeLayer::JujutsuWorkingCopy => "Working copy",
    }
}

fn file_key(change: &WorkingCopyChange) -> [u8; 32] {
    let mut key = Sha256::new();
    for part in [
        change.target.workspace_root.as_os_str().as_encoded_bytes(),
        layer_name(change.layer).as_bytes(),
        change.relative_path.as_os_str().as_encoded_bytes(),
    ] {
        key.update(part);
        key.update([0]);
    }
    key.finalize().into()
}

pub(super) fn read(
    project: &Path,
    preference: BackendPreference,
    query: CheckoutQuery,
) -> Result<Response, String> {
    let backend = RepositoryBackend::discover(project, preference)
        .map_err(|e| e.to_string())?
        .ok_or("This project has no repository.")?;
    let mut snapshot = backend.snapshot().map_err(|e| e.to_string())?;
    match query {
        CheckoutQuery::Count | CheckoutQuery::Files { .. } => {
            let file_count = snapshot
                .changes
                .iter()
                .map(|change| &change.relative_path)
                .collect::<HashSet<_>>()
                .len();
            let CheckoutQuery::Files { offset } = query else {
                return Ok(Response::CheckoutCount(file_count));
            };
            snapshot
                .changes
                .sort_by(|a, b| (&a.relative_path, a.layer).cmp(&(&b.relative_path, b.layer)));
            let offset = offset.min(
                snapshot.changes.len().saturating_sub(1) / CHECKOUT_PAGE_SIZE * CHECKOUT_PAGE_SIZE,
            );
            let more = snapshot.changes.len() - offset > CHECKOUT_PAGE_SIZE;
            let files = snapshot
                .changes
                .iter()
                .skip(offset)
                .take(CHECKOUT_PAGE_SIZE)
                .map(|change| CheckoutFile {
                    key: file_key(change),
                    path: change.relative_path.to_string_lossy().into_owned(),
                    status: format!(
                        "{} · {}",
                        change.kind.status_label(),
                        layer_name(change.layer)
                    ),
                })
                .collect();
            let branch = match snapshot.identity {
                SnapshotIdentity::Git(id) => id
                    .branch
                    .or_else(|| {
                        id.head_oid
                            .map(|oid| format!("HEAD {}", oid.chars().take(8).collect::<String>()))
                    })
                    .unwrap_or_else(|| "Git".into()),
                SnapshotIdentity::Jujutsu(id) => {
                    id.bookmarks.first().cloned().unwrap_or_else(|| {
                        format!("@ {}", id.change_id.chars().take(8).collect::<String>())
                    })
                }
            };
            Ok(Response::CheckoutFiles(CheckoutPage {
                branch,
                file_count,
                files,
                offset,
                more,
            }))
        }
        CheckoutQuery::Diff { key } => {
            let change = snapshot
                .changes
                .into_iter()
                .find(|change| file_key(change) == key)
                .ok_or("This change is no longer in the checkout.")?;
            let mut patch = backend
                .load_diff(change.target)
                .map_err(|e| e.to_string())?
                .patch;
            let end = patch.floor_char_boundary(256 * 1024);
            let truncated = patch.len() > end;
            patch.truncate(end);
            Ok(Response::CheckoutDiff { patch, truncated })
        }
    }
}

#[cfg(test)]
#[path = "checkout_tests.rs"]
mod tests;
