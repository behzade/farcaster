use std::{ffi::OsString, path::PathBuf, sync::Arc, time::SystemTime};

use super::super::{
    ChangeKind, ChangeLayer, DiffResult, DiffTarget, GitIdentity, RepositoryBackend,
    RepositoryError, RepositoryKind, RepositorySyncAction, SnapshotIdentity, SnapshotToken,
    WorkingCopySnapshot, change, command_failed,
    core::port::{CommandOutput, RepositoryOperations},
    diff_result, require_complete_stdout,
};

pub(super) struct GitOperations;

#[derive(Clone, Debug)]
pub enum GitPreview {
    Staged,
    Commit(String),
}

impl RepositoryBackend {
    pub fn git_preview(&self, preview: &GitPreview) -> Result<String, RepositoryError> {
        if self.location.kind != RepositoryKind::Git {
            return Err(RepositoryError::TargetMismatch(
                "Expected a Git repository".into(),
            ));
        }
        let _operation = crate::core::repository_operation()?;
        let read = |mut args: Vec<OsString>| {
            args.insert(0, "--no-replace-objects".into());
            let output = self.run_success(&args)?;
            require_complete_stdout(self.executable(), &output)?;
            Ok::<_, RepositoryError>(String::from_utf8_lossy(&output.stdout).into_owned())
        };
        let mut args = match preview {
            GitPreview::Staged => query_arguments(&["diff", "--cached"]),
            GitPreview::Commit(id) => {
                // A branch named like a short hash must never redirect a historical link.
                let invalid = || {
                    RepositoryError::TargetMismatch(
                        "The commit ID is missing, ambiguous, or not a commit in this repository."
                            .into(),
                    )
                };
                if !matches!(id.len(), 7..=40 | 64) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(invalid());
                }
                let objects = read(query_arguments(&[
                    "rev-parse",
                    &format!("--disambiguate={id}"),
                ]))?;
                let oid = objects.trim();
                if !matches!(oid.len(), 40 | 64)
                    || !oid.bytes().all(|b| b.is_ascii_hexdigit())
                    || !oid.starts_with(&id.to_ascii_lowercase())
                    || read(query_arguments(&["cat-file", "-t", oid]))?.trim() != "commit"
                {
                    return Err(invalid());
                }
                query_arguments(&[
                    "show",
                    "--format=medium",
                    "--no-notes",
                    "--no-show-signature",
                    "--patch",
                    oid,
                ])
            }
        };
        args.extend(PATCH_OPTIONS.map(OsString::from));
        args.push("--".into());
        args.push(self.project_pathspec().into_os_string());
        read(args)
    }
}

impl RepositoryOperations for GitOperations {
    fn working_copy_totals(
        &self,
        backend: &RepositoryBackend,
        snapshot: &mut WorkingCopySnapshot,
    ) -> Result<(Option<u64>, Option<u64>), RepositoryError> {
        if !matches!(snapshot.identity, SnapshotIdentity::Git(_)) {
            return Err(RepositoryError::TargetMismatch(
                "Jujutsu snapshot used with Git".into(),
            ));
        }
        let mut file_counts = std::collections::BTreeMap::new();
        let mut patches = [Vec::new(), Vec::new()];
        for (patch, staged) in patches.iter_mut().zip([true, false]) {
            let mut arguments = diff_arguments(staged, &["--src-prefix=a/", "--dst-prefix=b/"]);
            arguments.push(backend.project_pathspec().into_os_string());
            let output = backend.run_success(&arguments)?;
            require_complete_stdout(backend.executable(), &output)?;
            let layer = if staged {
                ChangeLayer::GitIndex
            } else {
                ChangeLayer::GitWorkingTree
            };
            file_counts.extend(
                crate::core::parse_file_counts(&String::from_utf8_lossy(&output.stdout))
                    .into_iter()
                    .map(|(path, counts)| ((layer, path), counts)),
            );
            *patch = output.stdout;
        }
        let mut untracked = crate::core::UntrackedTotals::default();
        for change in snapshot
            .changes
            .iter()
            .filter(|change| change.layer == ChangeLayer::GitUntracked)
        {
            let path = change.target.absolute_path();
            let counts = std::fs::symlink_metadata(&path)
                .ok()
                .filter(|metadata| metadata.is_file())
                .and_then(|_| std::fs::File::open(&path).ok())
                .and_then(|file| crate::core::untracked_file_counts(file).ok());
            let counts = match counts {
                Some(counts) => {
                    match counts {
                        Some((additions, _)) => {
                            untracked.additions =
                                untracked.additions.saturating_add(additions as u64);
                        }
                        None => untracked.binary = true,
                    }
                    counts
                }
                None => {
                    let diff = self.load_diff(backend, change.target.clone())?;
                    match diff.additions.zip(diff.deletions) {
                        Some((additions, deletions)) => {
                            untracked.additions = untracked.additions.saturating_add(additions);
                            Some((additions as usize, deletions as usize))
                        }
                        None => {
                            untracked.binary = true;
                            None
                        }
                    }
                }
            };
            file_counts.insert((change.layer, change.relative_path.clone()), counts);
        }
        Ok(crate::core::finish_working_copy_totals(
            snapshot,
            &file_counts,
            &[&patches[0], &patches[1]],
            untracked,
        ))
    }

    fn sync_arguments(
        &self,
        identity: &SnapshotIdentity,
        action: RepositorySyncAction,
    ) -> Result<Vec<OsString>, RepositoryError> {
        let SnapshotIdentity::Git(identity) = identity else {
            return Err(RepositoryError::TargetMismatch(
                "Jujutsu snapshot used with Git".into(),
            ));
        };
        sync_arguments(identity, action)
    }

    fn edit(
        &self,
        backend: &RepositoryBackend,
        review: &crate::RepositoryEditReview,
        action: crate::RepositoryEdit,
        message: &str,
    ) -> Result<(), RepositoryError> {
        super::git_edit::apply(backend, review, action, message)
    }

    fn snapshot(
        &self,
        backend: &RepositoryBackend,
    ) -> Result<WorkingCopySnapshot, RepositoryError> {
        snapshot(backend)
    }

    fn load_diff(
        &self,
        backend: &RepositoryBackend,
        target: DiffTarget,
    ) -> Result<DiffResult, RepositoryError> {
        load_diff(backend, target)
    }

    fn list_project_files(
        &self,
        backend: &RepositoryBackend,
    ) -> Result<Vec<String>, RepositoryError> {
        list_project_files(backend)
    }
}

pub(crate) fn sync_arguments(
    identity: &GitIdentity,
    action: RepositorySyncAction,
) -> Result<Vec<OsString>, RepositoryError> {
    let branch = identity
        .branch
        .as_deref()
        .ok_or_else(|| RepositoryError::SyncUnavailable("Git HEAD is detached".to_owned()))?;
    let upstream = identity.upstream.as_deref().ok_or_else(|| {
        RepositoryError::SyncUnavailable(format!("Git branch {branch} has no upstream"))
    })?;
    let (remote, remote_branch) = upstream
        .split_once('/')
        .filter(|(remote, branch)| !remote.is_empty() && !branch.is_empty())
        .ok_or_else(|| RepositoryError::InvalidOutput {
            backend: RepositoryKind::Git,
            detail: format!("invalid upstream name: {upstream}"),
        })?;
    match action {
        RepositorySyncAction::PullOrFetch => Ok(["pull", "--ff-only", "--", remote, remote_branch]
            .map(OsString::from)
            .to_vec()),
        RepositorySyncAction::Push => Ok(vec![
            "push".into(),
            "--".into(),
            remote.into(),
            format!("{branch}:{remote_branch}").into(),
        ]),
    }
}

pub fn snapshot(backend: &RepositoryBackend) -> Result<WorkingCopySnapshot, RepositoryError> {
    let output = status_output(backend)?;
    let (identity, parsed) = parse_status(&output.stdout)?;
    let token = SnapshotToken::Git(Arc::from(output.stdout));
    let changes = parsed
        .into_iter()
        .map(|parsed| {
            change(
                &backend.location,
                token.clone(),
                parsed.relative_path,
                parsed.original_relative_path,
                parsed.layer,
                parsed.kind,
            )
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(WorkingCopySnapshot {
        location: backend.location.clone(),
        identity: SnapshotIdentity::Git(identity),
        changes,
        captured_at: SystemTime::now(),
    })
}

pub fn list_project_files(backend: &RepositoryBackend) -> Result<Vec<String>, RepositoryError> {
    let mut arguments = [
        "--no-pager",
        "--literal-pathspecs",
        "ls-files",
        "--cached",
        "--others",
        "--exclude-standard",
        "-z",
        "--",
    ]
    .map(OsString::from)
    .to_vec();
    arguments.push(backend.project_pathspec().into_os_string());
    let output = backend.run_success(&arguments)?;
    require_complete_stdout(backend.executable(), &output)?;
    let mut files = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(path_from_bytes)
        .filter_map(|path| backend.project_relative_path(&path))
        .filter_map(|path| path.into_os_string().into_string().ok())
        .collect::<Vec<_>>();
    files.sort_unstable();
    files.dedup();
    Ok(files)
}

pub fn load_diff(
    backend: &RepositoryBackend,
    target: DiffTarget,
) -> Result<DiffResult, RepositoryError> {
    let SnapshotToken::Git(expected_status) = &target.token else {
        return Err(RepositoryError::TargetMismatch(
            "Jujutsu snapshot token used with Git".to_owned(),
        ));
    };
    let current = status_output(backend)?;
    if current.stdout.as_slice() != expected_status.as_ref() {
        return Err(RepositoryError::StaleSnapshot);
    }

    let mut arguments = match target.layer {
        ChangeLayer::GitIndex => diff_arguments(true, &[]),
        ChangeLayer::GitWorkingTree | ChangeLayer::GitConflict => diff_arguments(false, &[]),
        ChangeLayer::GitUntracked => untracked_diff_arguments(),
        ChangeLayer::JujutsuWorkingCopy => {
            return Err(RepositoryError::TargetMismatch(
                "Jujutsu target used with Git".to_owned(),
            ));
        }
    };
    if let Some(original) = &target.original_relative_path {
        arguments.push(original.as_os_str().to_os_string());
    }
    arguments.push(target.relative_path.as_os_str().to_os_string());
    let output = backend.run(&arguments)?;
    let success = output.status.success()
        || (target.layer == ChangeLayer::GitUntracked && output.status.code() == Some(1));
    if !success {
        return Err(command_failed(backend.executable(), &output));
    }
    require_complete_stdout(backend.executable(), &output)?;
    if status_output(backend)?.stdout.as_slice() != expected_status.as_ref() {
        return Err(RepositoryError::StaleSnapshot);
    }
    Ok(diff_result(
        target,
        String::from_utf8_lossy(&output.stdout).into_owned(),
    ))
}

fn status_output(backend: &RepositoryBackend) -> Result<CommandOutput, RepositoryError> {
    let mut arguments = query_arguments(&[
        "status",
        "--porcelain=v2",
        "-z",
        "--branch",
        "--ahead-behind",
        "--untracked-files=all",
        "--",
    ]);
    arguments.push(backend.project_pathspec().into_os_string());
    let output = backend.run_success(&arguments)?;
    require_complete_stdout(backend.executable(), &output)?;
    Ok(output)
}

fn query_arguments(command: &[&str]) -> Vec<OsString> {
    [
        "--no-pager",
        "--no-optional-locks",
        "--literal-pathspecs",
        "-c",
        "core.fsmonitor=false",
    ]
    .into_iter()
    .chain(command.iter().copied())
    .map(OsString::from)
    .collect()
}

const PATCH_OPTIONS: [&str; 3] = ["--no-color", "--no-ext-diff", "--no-textconv"];

fn diff_arguments(staged: bool, options: &[&str]) -> Vec<OsString> {
    let mut arguments = query_arguments(&["diff"]);
    arguments.extend(PATCH_OPTIONS.map(OsString::from));
    arguments.push("--find-renames".into());
    arguments.extend(options.iter().map(OsString::from));
    if staged {
        arguments.push("--cached".into());
    }
    arguments.push("--".into());
    arguments
}

fn untracked_diff_arguments() -> Vec<OsString> {
    let mut arguments = vec!["--no-pager".into(), "diff".into(), "--no-index".into()];
    arguments.extend(PATCH_OPTIONS.map(OsString::from));
    arguments.extend(["--", null_device()].map(OsString::from));
    arguments
}

#[cfg(unix)]
fn null_device() -> &'static str {
    "/dev/null"
}

#[cfg(windows)]
fn null_device() -> &'static str {
    "NUL"
}

#[derive(Debug, Eq, PartialEq)]
struct ParsedChange {
    relative_path: PathBuf,
    original_relative_path: Option<PathBuf>,
    layer: ChangeLayer,
    kind: ChangeKind,
}

fn parse_status(input: &[u8]) -> Result<(GitIdentity, Vec<ParsedChange>), RepositoryError> {
    let records = input.split(|byte| *byte == 0).collect::<Vec<_>>();
    let mut identity = GitIdentity::default();
    let mut changes = Vec::new();
    let mut index = 0;
    while index < records.len() {
        let record = records[index];
        index += 1;
        if record.is_empty() {
            continue;
        }
        match record.first().copied() {
            Some(b'#') => parse_header(record, &mut identity)?,
            Some(b'1') => {
                let fields = split_fields(record, 9, "ordinary entry")?;
                push_xy_changes(
                    &mut changes,
                    parse_xy(fields[1])?,
                    path_from_bytes(fields[8]),
                    None,
                );
            }
            Some(b'2') => {
                let fields = split_fields(record, 10, "rename/copy entry")?;
                let original = records
                    .get(index)
                    .copied()
                    .ok_or_else(|| invalid("rename/copy entry has no original path"))?;
                index += 1;
                push_xy_changes(
                    &mut changes,
                    parse_xy(fields[1])?,
                    path_from_bytes(fields[9]),
                    Some(path_from_bytes(original)),
                );
            }
            Some(b'u') => {
                let fields = split_fields(record, 11, "unmerged entry")?;
                changes.push(ParsedChange {
                    relative_path: path_from_bytes(fields[10]),
                    original_relative_path: None,
                    layer: ChangeLayer::GitConflict,
                    kind: ChangeKind::Conflict,
                });
            }
            Some(b'?') if record.get(1) == Some(&b' ') => changes.push(ParsedChange {
                relative_path: path_from_bytes(&record[2..]),
                original_relative_path: None,
                layer: ChangeLayer::GitUntracked,
                kind: ChangeKind::Untracked,
            }),
            Some(b'!') => {}
            _ => return Err(invalid("unknown porcelain-v2 record type")),
        }
    }
    Ok((identity, changes))
}

fn parse_header(record: &[u8], identity: &mut GitIdentity) -> Result<(), RepositoryError> {
    let Some(header) = record.strip_prefix(b"# ") else {
        return Err(invalid("malformed branch header"));
    };
    let mut fields = header.splitn(2, |byte| *byte == b' ');
    let key = fields.next().unwrap_or_default();
    let value = fields.next().unwrap_or_default();
    match key {
        b"branch.oid" if value != b"(initial)" => {
            identity.head_oid = Some(String::from_utf8_lossy(value).into_owned());
        }
        b"branch.head" if value != b"(detached)" => {
            identity.branch = Some(String::from_utf8_lossy(value).into_owned());
        }
        b"branch.upstream" => {
            identity.upstream = Some(String::from_utf8_lossy(value).into_owned());
        }
        b"branch.ab" => {
            let value = String::from_utf8_lossy(value);
            for count in value.split_ascii_whitespace() {
                if let Some(ahead) = count.strip_prefix('+') {
                    identity.ahead = ahead.parse().map_err(|_| invalid("invalid ahead count"))?;
                } else if let Some(behind) = count.strip_prefix('-') {
                    identity.behind = behind
                        .parse()
                        .map_err(|_| invalid("invalid behind count"))?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn split_fields<'a>(
    record: &'a [u8],
    count: usize,
    kind: &str,
) -> Result<Vec<&'a [u8]>, RepositoryError> {
    let fields = record
        .splitn(count, |byte| *byte == b' ')
        .collect::<Vec<_>>();
    if fields.len() == count {
        Ok(fields)
    } else {
        Err(invalid(format!("malformed {kind}")))
    }
}

fn parse_xy(value: &[u8]) -> Result<(u8, u8), RepositoryError> {
    if value.len() == 2 {
        Ok((value[0], value[1]))
    } else {
        Err(invalid("invalid XY status"))
    }
}

fn push_xy_changes(
    changes: &mut Vec<ParsedChange>,
    (index_status, worktree_status): (u8, u8),
    path: PathBuf,
    original: Option<PathBuf>,
) {
    if index_status != b'.' {
        let kind = git_kind(index_status);
        changes.push(ParsedChange {
            relative_path: path.clone(),
            original_relative_path: rename_source(&kind, &original),
            layer: ChangeLayer::GitIndex,
            kind,
        });
    }
    if worktree_status != b'.' {
        let kind = git_kind(worktree_status);
        changes.push(ParsedChange {
            relative_path: path,
            original_relative_path: rename_source(&kind, &original),
            layer: ChangeLayer::GitWorkingTree,
            kind,
        });
    }
}

fn rename_source(kind: &ChangeKind, original: &Option<PathBuf>) -> Option<PathBuf> {
    matches!(kind, ChangeKind::Renamed | ChangeKind::Copied)
        .then(|| original.clone())
        .flatten()
}

fn git_kind(status: u8) -> ChangeKind {
    match status {
        b'A' => ChangeKind::Added,
        b'M' => ChangeKind::Modified,
        b'D' => ChangeKind::Deleted,
        b'R' => ChangeKind::Renamed,
        b'C' => ChangeKind::Copied,
        b'T' => ChangeKind::TypeChanged,
        b'U' => ChangeKind::Conflict,
        other => ChangeKind::Unknown(char::from(other).to_string()),
    }
}

#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt as _;
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

fn invalid(detail: impl Into<String>) -> RepositoryError {
    RepositoryError::InvalidOutput {
        backend: RepositoryKind::Git,
        detail: detail.into(),
    }
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
