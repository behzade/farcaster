use std::{
    collections::HashMap,
    time::{Duration, Instant, SystemTime},
};

use farcaster_pairing::{
    DeviceId, Error, Peer, load_or_create_identity,
    sessions::{
        CheckoutComparison, CheckoutGitStatus, Client, ProjectCheckouts, ProjectGitStatus,
        ProjectId, RemoteRequest, RemoteResponse,
    },
};

use crate::repository::{
    BackendPreference, GitCheckout, GitSync, RepositoryBackend, RepositoryKind,
};

use super::{FarcasterApp, locations, trust};
use gpui::{AppContext as _, Context, Task, Window};

const STATUS_INTERVAL: Duration = Duration::from_secs(20);
const PEER_INTERVAL: Duration = Duration::from_secs(60);
const SELECTION_DELAY: Duration = Duration::from_millis(300);

type MachineProject = (ProjectId, Option<DeviceId>);

#[derive(Default)]
pub(in crate::app) struct ProjectGitState {
    pub(in crate::app) reports: HashMap<MachineProject, ProjectGitStatus>,
    pub(in crate::app) unavailable: HashMap<MachineProject, String>,
    pub(in crate::app) actions: HashMap<ProjectId, GitSync>,
    pub(in crate::app) action_errors: HashMap<ProjectId, String>,
    local: HashMap<ProjectId, (String, GitCheckout)>,
    pending: HashMap<MachineProject, Task<()>>,
    attempted: HashMap<MachineProject, Instant>,
    timer: Option<Task<()>>,
}

impl ProjectGitState {
    pub(in crate::app) fn action(&self, project: ProjectId, path: &str) -> Option<GitSync> {
        let (stored_path, checkout) = self.local.get(&project)?;
        (stored_path == path)
            .then(|| checkout.sync_action())
            .flatten()
    }

    pub(super) fn invalidate_local(&mut self, project: ProjectId) {
        self.pending.remove(&(project, None));
        self.attempted.remove(&(project, None));
        self.local.remove(&project);
    }

    pub(super) fn remove_machine(&mut self, device: DeviceId) {
        self.reports.retain(|(_, id), _| *id != Some(device));
        self.unavailable.retain(|(_, id), _| *id != Some(device));
        self.pending.retain(|(_, id), _| *id != Some(device));
        self.attempted.retain(|(_, id), _| *id != Some(device));
    }
}

fn now() -> u64 {
    timestamp(SystemTime::now())
}

fn timestamp(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn git_backend(
    path: &std::path::Path,
    preference: BackendPreference,
) -> Result<RepositoryBackend, String> {
    if !trust::repository_execution_allowed(path)? {
        return Err("Trust this checkout to view Git status.".into());
    }
    let backend = RepositoryBackend::discover(path, preference)
        .map_err(|error| error.to_string())?
        .ok_or("No Git repository")?;
    if backend.location().kind != RepositoryKind::Git {
        return Err("Jujutsu workspace".into());
    }
    Ok(backend)
}

struct LocalStatus {
    report: ProjectGitStatus,
    default: Option<(String, GitCheckout)>,
}

fn read_status(project: &ProjectCheckouts, refresh: bool) -> LocalStatus {
    let mut store = locations::open_store().ok();
    let mut paths = project.paths.clone();
    if let Some(store) = &mut store
        && let Ok(Some(location)) =
            store.known_project_location(std::path::Path::new(&project.default_path))
        && let Ok(directories) = store.available_project_directories(&location)
    {
        paths.extend(
            directories
                .into_iter()
                .map(|path| path.to_string_lossy().into_owned()),
        );
        paths.sort_unstable();
        paths.dedup();
    }
    let preferences = crate::app::persistence::open()
        .and_then(|store| crate::repository::load_preferences(&*store))
        .unwrap_or_default();
    let mut checkouts = paths
        .iter()
        .map(|path| {
            let path = std::path::Path::new(path);
            let preference = preferences.get(path).copied().unwrap_or_default();
            let backend = git_backend(path, preference)?;
            let mut checkout = backend
                .git_checkout()
                .map_err(|_| "Could not read Git status".to_owned())?;
            if !checkout.tracks_upstream
                && let Some(base) = store
                    .as_ref()
                    .and_then(|store| store.session_worktree_base(path).ok().flatten())
            {
                let _ = checkout.compare_to_base(&backend, &base);
            }
            Ok::<_, String>((backend, checkout))
        })
        .collect::<Vec<_>>();

    if refresh {
        for (backend, checkout) in checkouts.iter().filter_map(|entry| entry.as_ref().ok()) {
            if trust::repository_execution_allowed(&backend.location().project_root)
                .unwrap_or(false)
            {
                let _ = backend.refresh_git_upstream(checkout);
            }
        }
        for (backend, checkout) in checkouts.iter_mut().filter_map(|entry| entry.as_mut().ok()) {
            // Recompute the comparison after Git updates the remote-tracking refs.
            if checkout.remote.is_some()
                && let Ok(updated) = backend.git_checkout()
            {
                *checkout = updated;
            }
        }
    }

    let mut anchors = HashMap::new();
    for (path, result) in paths.iter().zip(&checkouts) {
        let Ok((_, checkout)) = result else {
            continue;
        };
        if !checkout.linked_worktree {
            let anchor = anchors.entry(&checkout.common_dir).or_insert(path);
            if path == &project.default_path {
                *anchor = path;
            }
        }
    }
    let mut default = None;
    let checkouts = checkouts
        .iter()
        .zip(&paths)
        .map(|(result, path)| {
            let mut status = CheckoutGitStatus {
                path: path.clone(),
                branch: None,
                comparison: None,
                tracks_upstream: false,
                dirty: false,
                operation_in_progress: false,
                checked_at: None,
                fetch_failed: false,
                worktree_of: None,
                linked_worktree: false,
                managed_worktree: !project.paths.contains(path),
                unavailable: None,
            };
            match result {
                Ok((_, checkout)) => {
                    if path == &project.default_path {
                        default = Some((path.clone(), checkout.clone()));
                    }
                    status.branch = checkout.branch.clone();
                    status.comparison =
                        checkout
                            .comparison
                            .as_ref()
                            .map(|comparison| CheckoutComparison {
                                reference: comparison.reference.clone(),
                                commit: comparison.commit.clone(),
                                ahead: comparison.ahead,
                                behind: comparison.behind,
                            });
                    status.tracks_upstream = checkout.tracks_upstream;
                    status.dirty = checkout.dirty;
                    status.operation_in_progress = checkout.operation_in_progress;
                    status.checked_at = checkout.checked_at.map(timestamp);
                    status.fetch_failed = checkout.fetch_failed;
                    status.linked_worktree = checkout.linked_worktree;
                    if checkout.linked_worktree && path != &project.default_path {
                        status.worktree_of =
                            anchors.get(&checkout.common_dir).map(|&path| path.clone());
                    }
                }
                Err(error) => status.unavailable = Some(error.clone()),
            }
            status
        })
        .collect();
    LocalStatus {
        report: ProjectGitStatus {
            observed_at: now(),
            checkouts,
        },
        default,
    }
}

pub(in crate::app) fn paired_status(
    paths: Vec<std::path::PathBuf>,
    project: ProjectId,
) -> Result<ProjectGitStatus, String> {
    let catalog = super::checkout_catalog(paths)?;
    let checkout = catalog
        .projects
        .iter()
        .find(|row| row.uid == project)
        .ok_or("Project unavailable on this machine")?;
    Ok(read_status(checkout, true).report)
}

fn peer_cache_path(device: DeviceId, project: ProjectId) -> std::io::Result<std::path::PathBuf> {
    Ok(crate::app::mobile_sessions::directory()?.join(format!(
        "git-status-{device}-{:032x}.json",
        u128::from_be_bytes(project.0)
    )))
}

fn cached_peer_status(device: DeviceId, project: ProjectId) -> Option<ProjectGitStatus> {
    let path = peer_cache_path(device, project).ok()?;
    let data = std::fs::read(path).ok()?;
    serde_json::from_slice(&data).ok()
}

fn cache_peer_status(device: DeviceId, project: ProjectId, report: &ProjectGitStatus) {
    let result = (|| {
        let path = peer_cache_path(device, project)?;
        let directory = crate::app::mobile_sessions::directory()?;
        if !directory.join(format!("machine-{device}")).is_file() {
            return Ok::<(), std::io::Error>(());
        }
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        serde_json::to_writer(&mut file, report)?;
        file.persist(path)?;
        Ok(())
    })();
    if let Err(error) = result {
        zlog::warn!("Could not cache paired Git status: {error}");
    }
}

async fn peer_status(peer: Peer, project: ProjectId) -> Result<ProjectGitStatus, Error> {
    let key =
        load_or_create_identity(&crate::app::mobile_sessions::directory()?.join("device.key"))?;
    let client = Client::connect(key, &peer).await?;
    match client
        .request(RemoteRequest::ProjectGitStatus { project })
        .await?
    {
        RemoteResponse::ProjectGitStatus(status) => Ok(status),
        _ => Err(Error::Protocol),
    }
}

impl FarcasterApp {
    pub(in crate::app) fn start_project_panel_refresh(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_project_panel(window, cx);
        if self.project.panel.git.timer.is_some() {
            return;
        }
        self.project.panel.git.timer = Some(cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor().timer(STATUS_INTERVAL).await;
                let visible = weak.update_in(cx, |app, window, cx| {
                    if !app.overlays.view.projects {
                        app.project.panel.git.timer = None;
                        return false;
                    }
                    if app.project_panel_active(window, cx) {
                        app.refresh_project_panel(window, cx);
                    }
                    true
                });
                if !matches!(visible, Ok(true)) {
                    break;
                }
            }
        }));
    }

    pub(in crate::app) fn project_panel_active(&self, window: &Window, cx: &gpui::App) -> bool {
        let active = window.is_window_active()
            || self
                .overlays
                .modal
                .window
                .is_some_and(|panel| cx.active_window() == Some(panel.into()));
        self.overlays.view.projects && active
    }

    pub(in crate::app) fn refresh_project_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.route_overlay_action(window, cx, move |app, window, cx| {
            app.refresh_project_panel(window, cx);
        }) {
            return;
        }
        if !self.overlays.view.projects {
            return;
        }
        self.select_visible_project(cx);
        let Some(uid) = self.project.panel.selected else {
            return;
        };
        let Some(row) = self.project.catalog.rows.iter().find(|row| row.uid == uid) else {
            return;
        };
        let machines = row.machines.clone();
        let active = self.project_panel_active(window, cx);
        let git = &mut self.project.panel.git;
        for machine in machines {
            let key = (uid, machine.machine);
            let interval = if machine.machine.is_some() {
                PEER_INTERVAL
            } else {
                STATUS_INTERVAL
            };
            if git.pending.contains_key(&key)
                || (machine.machine.is_none() && git.actions.contains_key(&uid))
                || machine.machine.is_some_and(|device| {
                    !active
                        || (!machine.is_online() && self.project.catalog.refreshing_machine(device))
                })
                || git
                    .attempted
                    .get(&key)
                    .is_some_and(|last| last.elapsed() < interval)
            {
                continue;
            }
            git.attempted.insert(key, Instant::now());
            let task = if let Some(device) = machine.machine {
                let Some(peer) = self.project.catalog.peer(device) else {
                    continue;
                };
                let load_cache = !git.reports.contains_key(&key);
                cx.spawn_in(window, async move |weak, cx| {
                    if load_cache
                        && let Some(report) = cx
                            .background_spawn(async move { cached_peer_status(device, uid) })
                            .await
                    {
                        let _ = weak.update_in(cx, |app, _, cx| {
                            app.project.panel.git.reports.entry(key).or_insert(report);
                            cx.notify();
                        });
                    }
                    cx.background_executor().timer(SELECTION_DELAY).await;
                    let fetch = weak.update_in(cx, |app, window, cx| {
                        app.project_panel_active(window, cx)
                            && app.project.panel.selected == Some(uid)
                    });
                    if !matches!(fetch, Ok(true)) {
                        let _ = weak.update_in(cx, |app, _, _| {
                            app.project.panel.git.pending.remove(&key);
                            app.project.panel.git.attempted.remove(&key);
                        });
                        return;
                    }
                    let result = farcaster_pairing::run(peer_status(peer, uid)).await;
                    if let Ok(report) = &result {
                        let report = report.clone();
                        cx.background_spawn(async move { cache_peer_status(device, uid, &report) })
                            .detach();
                    }
                    let _ = weak.update_in(cx, |app, _, cx| {
                        let git = &mut app.project.panel.git;
                        git.pending.remove(&key);
                        match result {
                            Ok(report) => {
                                git.reports.insert(key, report);
                                git.unavailable.remove(&key);
                            }
                            Err(_) => {
                                git.unavailable
                                    .insert(key, "Git status unavailable on this machine".into());
                            }
                        }
                        cx.notify();
                    });
                })
            } else {
                let checkout = machine.checkouts;
                cx.spawn_in(window, async move |weak, cx| {
                    let local = checkout.clone();
                    let cached = cx
                        .background_spawn(async move { read_status(&local, false) })
                        .await;
                    let _ = weak.update_in(cx, |app, _, cx| {
                        app.publish_project_git(uid, cached);
                        cx.notify();
                    });
                    cx.background_executor().timer(SELECTION_DELAY).await;
                    let should_fetch = weak.update_in(cx, |app, window, cx| {
                        app.project_panel_active(window, cx)
                            && app.project.panel.selected == Some(uid)
                            && !app.project.panel.git.actions.contains_key(&uid)
                    });
                    let refreshed = if matches!(should_fetch, Ok(true)) {
                        Some(
                            cx.background_spawn(async move { read_status(&checkout, true) })
                                .await,
                        )
                    } else {
                        None
                    };
                    let _ = weak.update_in(cx, |app, _, cx| {
                        app.project.panel.git.pending.remove(&key);
                        if !matches!(should_fetch, Ok(true)) {
                            app.project.panel.git.attempted.remove(&key);
                        }
                        if let Some(refreshed) = refreshed {
                            app.publish_project_git(uid, refreshed);
                        }
                        cx.notify();
                    });
                })
            };
            git.pending.insert(key, task);
        }
    }

    fn publish_project_git(&mut self, uid: ProjectId, result: LocalStatus) {
        let git = &mut self.project.panel.git;
        git.reports.insert((uid, None), result.report);
        git.local.remove(&uid);
        if let Some(default) = result.default {
            git.local.insert(uid, default);
        }
    }

    pub(in crate::app) fn sync_project_checkout(
        &mut self,
        uid: ProjectId,
        action: GitSync,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.route_overlay_action(window, cx, move |app, window, cx| {
            app.sync_project_checkout(uid, action, window, cx);
        }) {
            return;
        }
        let Some(current) = self.project.catalog.local_checkout(uid) else {
            return;
        };
        let git = &mut self.project.panel.git;
        let Some((path, expected)) = git.local.get(&uid).cloned() else {
            return;
        };
        if path != current.default_path
            || git.actions.contains_key(&uid)
            || self.project.catalog.saving_defaults.contains_key(&uid)
            || expected.sync_action() != Some(action)
        {
            return;
        }
        let project = current.clone();
        let refresh = git.pending.remove(&(uid, None));
        git.actions.insert(uid, action);
        git.action_errors.remove(&uid);
        cx.spawn_in(window, async move |weak, cx| {
            // A fetch already in progress owns the upstream update. Let it finish
            // before sync checks the branch against the latest refs.
            if let Some(refresh) = refresh {
                refresh.await;
            }
            let (result, report) = cx
                .background_spawn(async move {
                    let path = std::path::Path::new(&path);
                    let result = (|| {
                        let location = locations::open_store()?
                            .known_project_location(path)?
                            .ok_or("Checkout no longer available")?;
                        if location.uid != uid.0 || location.default_path != path {
                            return Err(
                                "The default checkout changed. Review the current status.".into()
                            );
                        }
                        let preference = crate::app::persistence::open()
                            .and_then(|store| crate::repository::load_preferences(&*store))?
                            .get(path)
                            .copied()
                            .unwrap_or_default();
                        let backend = git_backend(path, preference)?;
                        backend
                            .sync_git_checkout(&expected, action, || {
                                trust::repository_execution_allowed(path).unwrap_or(false)
                            })
                            .map_err(|error| error.to_string())
                    })();
                    (result, read_status(&project, false))
                })
                .await;
            let _ = weak.update_in(cx, |app, _, cx| {
                app.project.panel.git.actions.remove(&uid);
                if let Err(error) = result {
                    app.project.panel.git.action_errors.insert(uid, error);
                }
                app.publish_project_git(uid, report);
                app.request_repository_refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
