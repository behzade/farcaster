use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant, SystemTime},
};

use crate::{
    RepositoryBackend, RepositoryError, RepositoryKind, command_failed, core::repository_operation,
    require_complete_stdout,
};

const FETCH_INTERVAL: Duration = Duration::from_secs(60);
const RETRY_INTERVAL: Duration = Duration::from_secs(5 * 60);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitComparison {
    pub reference: String,
    pub ahead: u64,
    pub behind: u64,
    pub commit: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitSync {
    Push,
    FastForward,
    Rebase,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct FetchTarget {
    common_dir: PathBuf,
    remote: String,
    url: String,
    refspecs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Tracking {
    remote: String,
    reference: String,
    destination: String,
    oid: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitCheckout {
    pub branch: Option<String>,
    pub comparison: Option<GitComparison>,
    pub tracks_upstream: bool,
    pub dirty: bool,
    pub operation_in_progress: bool,
    pub checked_at: Option<SystemTime>,
    pub fetch_failed: bool,
    pub common_dir: PathBuf,
    pub linked_worktree: bool,
    pub remote: Option<String>,
    head: String,
    tracking: Option<Tracking>,
    fetch: Option<FetchTarget>,
}

impl GitCheckout {
    fn same_route(&self, other: &Self) -> bool {
        self.common_dir == other.common_dir
            && self.fetch == other.fetch
            && self
                .tracking
                .as_ref()
                .zip(other.tracking.as_ref())
                .is_some_and(|(left, right)| {
                    left.reference == right.reference && left.destination == right.destination
                })
    }

    pub fn sync_action(&self) -> Option<GitSync> {
        if self.operation_in_progress
            || self.branch.is_none()
            || self.tracking.is_none()
            || self.fetch.is_none()
        {
            return None;
        }
        let comparison = self.comparison.as_ref()?;
        match (comparison.ahead, comparison.behind) {
            (1.., 0) => Some(GitSync::Push),
            (0, 1..) if !self.dirty => Some(GitSync::FastForward),
            (1.., 1..) if !self.dirty => Some(GitSync::Rebase),
            _ => None,
        }
    }

    pub fn compare_to_base(
        &mut self,
        backend: &RepositoryBackend,
        base: &str,
    ) -> Result<(), RepositoryError> {
        if !self.tracks_upstream {
            self.comparison = Some(backend.git_comparison("Session start", base)?);
        }
        Ok(())
    }
}

#[derive(Default)]
struct FetchState {
    checked_at: Option<SystemTime>,
    attempted_at: Option<Instant>,
    failed: bool,
    running: bool,
}

fn fetch_states() -> &'static Mutex<HashMap<FetchTarget, FetchState>> {
    static FETCHES: OnceLock<Mutex<HashMap<FetchTarget, FetchState>>> = OnceLock::new();
    FETCHES.get_or_init(Mutex::default)
}

impl RepositoryBackend {
    pub fn git_checkout(&self) -> Result<GitCheckout, RepositoryError> {
        if self.location().kind != RepositoryKind::Git {
            return Err(RepositoryError::SyncUnavailable(
                "Git checkout required".into(),
            ));
        }
        let status = [
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--no-ahead-behind",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ];
        let status = self.git_text(&status)?;
        let head = status
            .split('\0')
            .find_map(|field| field.strip_prefix("# branch.oid "))
            .unwrap_or_default()
            .to_owned();
        let branch = status
            .split('\0')
            .find_map(|field| field.strip_prefix("# branch.head "))
            .filter(|branch| *branch != "(detached)")
            .map(str::to_owned);
        let dirty = status
            .split('\0')
            .any(|field| !field.is_empty() && !field.starts_with("# "));
        let common_dir = PathBuf::from(
            self.git_text(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?
                .trim_end_matches('\n'),
        );
        let git_dir = PathBuf::from(
            self.git_text(&["rev-parse", "--absolute-git-dir"])?
                .trim_end_matches('\n'),
        );
        let operation_in_progress = [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_START",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
        ]
        .iter()
        .any(|entry| git_dir.join(entry).exists());

        let mut tracks_upstream = false;
        let mut tracking = None;
        let mut remote = None;
        let mut comparison = None;
        if let Some(branch) = &branch {
            let branch_ref = format!("refs/heads/{branch}");
            let output = self.git_text(&[
                "for-each-ref", "--count=1",
                "--format=%(upstream)%00%(upstream:short)%00%(upstream:remotename)%00%(upstream:remoteref)",
                "--", &branch_ref,
            ])?;
            let fields: Vec<_> = output.trim_end_matches('\n').split('\0').collect();
            if let [reference, short, name, destination] = fields.as_slice()
                && !reference.is_empty()
            {
                tracks_upstream = true;
                remote = (!name.is_empty() && *name != ".").then(|| (*name).to_owned());
                if let Some(oid) =
                    self.git_optional(&["rev-parse", "--verify", "--quiet", reference])?
                {
                    comparison = Some(self.git_comparison(short, &oid)?);
                    if let Some(remote) = &remote
                        && destination.starts_with("refs/heads/")
                    {
                        tracking = Some(Tracking {
                            remote: remote.clone(),
                            reference: (*reference).into(),
                            destination: (*destination).into(),
                            oid,
                        });
                    }
                }
            }
        }
        let fetch = if let Some(name) = &remote {
            let namespace = format!("refs/remotes/{name}/");
            let refspecs =
                self.git_optional(&["config", "--get-all", &format!("remote.{name}.fetch")])?;
            let safe_specs = refspecs.filter(|specs| {
                specs.lines().any(|spec| !spec.starts_with('^'))
                    && specs.lines().all(|spec| {
                        spec.starts_with('^')
                            || spec
                                .split_once(':')
                                .is_some_and(|(_, destination)| destination.starts_with(&namespace))
                    })
            });
            if let Some(refspecs) = safe_specs {
                self.git_optional(&["remote", "get-url", "--", name])?
                    .map(|url| FetchTarget {
                        common_dir: common_dir.clone(),
                        remote: name.clone(),
                        url,
                        refspecs: refspecs.lines().map(str::to_owned).collect(),
                    })
            } else {
                None
            }
        } else {
            None
        };
        let (checked_at, fetch_failed) = fetch.as_ref().map_or((None, false), |target| {
            let states = fetch_states()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            states
                .get(target)
                .map_or((None, false), |state| (state.checked_at, state.failed))
        });
        Ok(GitCheckout {
            linked_worktree: git_dir != common_dir,
            branch,
            comparison,
            tracks_upstream,
            dirty,
            operation_in_progress,
            checked_at,
            fetch_failed,
            common_dir,
            remote,
            head,
            tracking,
            fetch,
        })
    }

    // Worktrees of the same clone share the common Git directory and fetched refs.
    pub fn refresh_git_upstream(&self, checkout: &GitCheckout) -> Result<(), RepositoryError> {
        self.fetch_git_upstream(checkout, false)
    }

    fn fetch_git_upstream(
        &self,
        checkout: &GitCheckout,
        required: bool,
    ) -> Result<(), RepositoryError> {
        let Some(target) = checkout.fetch.as_ref() else {
            return Ok(());
        };
        {
            let mut states = fetch_states()
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let state = states.entry(target.clone()).or_default();
            if state.running {
                return if required {
                    Err(RepositoryError::SyncUnavailable(
                        "Checking upstream. Try again shortly.".into(),
                    ))
                } else {
                    Ok(())
                };
            }
            if !required
                && state.attempted_at.is_some_and(|attempted| {
                    attempted.elapsed()
                        < if state.failed {
                            RETRY_INTERVAL
                        } else {
                            FETCH_INTERVAL
                        }
                })
            {
                return Ok(());
            }
            state.running = true;
        }

        // Do not hold the working copy lock while waiting for the network.
        let mut args = vec![
            "-c",
            "gc.auto=0",
            "fetch",
            "--no-auto-maintenance",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--prune",
            "--no-prune-tags",
            "--no-tags",
            "--refmap=",
            "--",
            &target.remote,
        ];
        args.extend(target.refspecs.iter().map(String::as_str));
        let result = self.git_sync_command_with_timeout(&args, required);
        let mut states = fetch_states()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let state = states.entry(target.clone()).or_default();
        state.running = false;
        state.attempted_at = Some(Instant::now());
        state.failed = result.is_err();
        if result.is_ok() {
            state.checked_at = Some(SystemTime::now());
        }
        result
    }

    pub fn sync_git_checkout(
        &self,
        expected: &GitCheckout,
        action: GitSync,
        allowed: impl Fn() -> bool,
    ) -> Result<(), RepositoryError> {
        let changed = || {
            RepositoryError::SyncUnavailable(
                "The checkout or upstream changed. Review the current status.".into(),
            )
        };
        if !allowed() {
            return Err(RepositoryError::SyncUnavailable(
                "Trust this checkout before syncing.".into(),
            ));
        }
        let observed = self.git_checkout()?;
        if expected.head != observed.head
            || expected.branch != observed.branch
            || !expected.same_route(&observed)
            || expected.sync_action() != Some(action)
            || observed.sync_action() != Some(action)
        {
            return Err(changed());
        }
        self.fetch_git_upstream(&observed, true)?;
        let _operation = repository_operation()?;
        if !allowed() {
            return Err(RepositoryError::SyncUnavailable(
                "Trust this checkout before syncing.".into(),
            ));
        }
        let current = self.git_checkout()?;
        if observed.head != current.head
            || observed.branch != current.branch
            || !observed.same_route(&current)
            || current.sync_action() != Some(action)
            || (action == GitSync::Rebase && expected.tracking != current.tracking)
        {
            return Err(changed());
        }
        let tracking = current.tracking.ok_or_else(changed)?;
        match action {
            GitSync::Push => self.git_sync_command(&[
                "-c",
                "push.followTags=false",
                "push",
                "--recurse-submodules=no",
                "--",
                &tracking.remote,
                &format!("{}:{}", current.head, tracking.destination),
            ]),
            GitSync::FastForward => self.git_sync_command(&["merge", "--ff-only", &tracking.oid]),
            GitSync::Rebase => self.git_sync_command(&[
                "-c",
                "rebase.updateRefs=false",
                "rebase",
                "--no-autostash",
                "--no-autosquash",
                "--rebase-merges",
                &tracking.oid,
            ]),
        }
    }

    fn git_comparison(
        &self,
        label: &str,
        reference: &str,
    ) -> Result<GitComparison, RepositoryError> {
        let output = self.git_text(&[
            "rev-list",
            "--left-right",
            "--count",
            &format!("HEAD...{reference}"),
            "--",
        ])?;
        let invalid = || RepositoryError::InvalidOutput {
            backend: RepositoryKind::Git,
            detail: "invalid ahead/behind counts".into(),
        };
        let (ahead, behind) = output.trim().split_once('\t').ok_or_else(invalid)?;
        Ok(GitComparison {
            reference: label.into(),
            ahead: ahead.parse().map_err(|_| invalid())?,
            behind: behind.parse().map_err(|_| invalid())?,
            commit: reference.chars().take(8).collect(),
        })
    }

    fn git_text(&self, args: &[&str]) -> Result<String, RepositoryError> {
        let args = args.iter().map(OsString::from).collect::<Vec<_>>();
        let output = self.run_success(&args)?;
        require_complete_stdout(self.executable(), &output)?;
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn git_optional(&self, args: &[&str]) -> Result<Option<String>, RepositoryError> {
        let args = args.iter().map(OsString::from).collect::<Vec<_>>();
        let output = self.run(&args)?;
        if !output.status.success() {
            return Ok(None);
        }
        require_complete_stdout(self.executable(), &output)?;
        Ok(Some(
            String::from_utf8_lossy(&output.stdout)
                .trim_end_matches('\n')
                .into(),
        ))
    }

    fn git_sync_command(&self, args: &[&str]) -> Result<(), RepositoryError> {
        self.git_sync_command_with_timeout(args, true)
    }

    fn git_sync_command_with_timeout(
        &self,
        args: &[&str],
        wait: bool,
    ) -> Result<(), RepositoryError> {
        let args = args
            .iter()
            .map(|arg| OsStr::new(arg).to_owned())
            .collect::<Vec<_>>();
        let output = if wait {
            self.run_sync(&args)?
        } else {
            self.run(&args)?
        };
        if output.status.success() {
            Ok(())
        } else {
            Err(command_failed(self.executable(), &output))
        }
    }
}

#[cfg(test)]
#[path = "git_sync_tests.rs"]
mod tests;
