mod edits;
mod observations;
mod prefetch;
mod watching;

use observations::{ObservationCache, RepositoryObservation, observe_project};

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use gpui::{AppContext as _, Context, FocusHandle, Window};

use super::FarcasterApp;
use crate::repository::{
    BackendPreference, DiffTargetKey, RepositoryBackend, RepositoryLocation, RepositorySyncAction,
    RepositoryWatcher, WorkingCopySnapshot,
};

#[derive(Default)]
struct RefreshGate {
    desired: u64,
    in_flight: Option<u64>,
    pending: bool,
}

struct RefreshCompletion {
    publish: bool,
    next: Option<u64>,
}

pub(in crate::app) struct PendingJjInit {
    pub(in crate::app) focus: FocusHandle,
    pub(in crate::app) repository: PathBuf,
    project: PathBuf,
    return_focus: Option<FocusHandle>,
}

#[derive(Default)]
pub(in crate::app) struct RepositorySyncState {
    pub(in crate::app) action: Option<RepositorySyncAction>,
    pub(in crate::app) error: Option<String>,
    generation: u64,
}

impl RepositorySyncState {
    fn clear(&mut self) {
        self.action = None;
        self.error = None;
        self.generation = self.generation.saturating_add(1);
    }
}

impl RefreshGate {
    fn request(&mut self) -> Option<u64> {
        if self.in_flight.is_some() {
            self.pending = true;
            None
        } else {
            Some(self.start())
        }
    }

    fn invalidate(&mut self) {
        self.desired = self.desired.saturating_add(1);
        self.pending = false;
    }

    fn start(&mut self) -> u64 {
        self.desired = self.desired.saturating_add(1);
        let generation = self.desired;
        self.in_flight = Some(generation);
        generation
    }

    fn finish(&mut self, generation: u64) -> Option<RefreshCompletion> {
        if self.in_flight != Some(generation) {
            return None;
        }
        self.in_flight = None;
        let publish = generation == self.desired;
        let rerun = std::mem::take(&mut self.pending);
        let next = rerun.then(|| self.start());
        Some(RefreshCompletion { publish, next })
    }
}

pub(in crate::app) struct RepositoryState {
    pub(in crate::app) project: PathBuf,
    pub(in crate::app) execution_allowed: bool,
    pub(in crate::app) preference: BackendPreference,
    pub(in crate::app) backend: Option<RepositoryBackend>,
    pub(in crate::app) snapshot: Option<WorkingCopySnapshot>,
    pub(in crate::app) loading: bool,
    pub(in crate::app) initialized: bool,
    snapshot_validated: bool,
    pub(in crate::app) error: Option<String>,
    pub(in crate::app) preference_error: Option<String>,
    pub(in crate::app) watcher_error: Option<String>,
    pub(in crate::app) pending_jj_init: Option<PendingJjInit>,
    jj_init_in_flight: bool,
    pub(in crate::app) sync: RepositorySyncState,
    pub(in crate::app) edits: edits::RepositoryEditState,
    pub(in crate::app) additions: Option<u64>,
    pub(in crate::app) deletions: Option<u64>,
    pub(in crate::app) row_focus: std::collections::HashMap<DiffTargetKey, FocusHandle>,
    preferences: BTreeMap<PathBuf, BackendPreference>,
    refresh: RefreshGate,
    preference_save_in_flight: bool,
    preference_save_pending: bool,
    watcher: Option<RepositoryWatcher>,
    watcher_binding: Option<watching::WatchBinding>,
    watcher_generation: u64,
    observations: ObservationCache,
    warmed: BTreeSet<PathBuf>,
    trust_check: Option<(bool, gpui::Task<()>)>,
    center_restore: Option<futures::channel::oneshot::Sender<()>>,
    refresh_after_trust: bool,
    pass_task: Option<gpui::Task<()>>,
    pass_cursor: usize,
}

impl RepositoryState {
    pub(in crate::app) fn allows_execution_in(&self, project: &std::path::Path) -> bool {
        self.execution_allowed && self.project == project
    }

    pub(in crate::app) fn load(project: PathBuf, execution_allowed: bool) -> Self {
        let (preferences, preference_error) = crate::app::persistence::open()
            .and_then(|store| crate::repository::load_preferences(&*store))
            .map_or_else(
                |error| (BTreeMap::new(), Some(error)),
                |preferences| (preferences, None),
            );
        let preference = preference_for(&preferences, &project);
        Self {
            project,
            execution_allowed,
            preference,
            backend: None,
            snapshot: None,
            loading: false,
            initialized: false,
            snapshot_validated: false,
            error: None,
            preference_error,
            watcher_error: None,
            pending_jj_init: None,
            jj_init_in_flight: false,
            sync: RepositorySyncState::default(),
            edits: Default::default(),
            additions: None,
            deletions: None,
            row_focus: std::collections::HashMap::new(),
            preferences,
            refresh: RefreshGate::default(),
            preference_save_in_flight: false,
            preference_save_pending: false,
            watcher: None,
            watcher_binding: None,
            watcher_generation: 0,
            observations: ObservationCache::default(),
            warmed: BTreeSet::new(),
            trust_check: None,
            center_restore: None,
            refresh_after_trust: false,
            pass_task: None,
            pass_cursor: 0,
        }
    }

    fn select_project(&mut self, project: PathBuf, execution_allowed: bool) -> bool {
        if self.project == project && self.execution_allowed == execution_allowed {
            return false;
        }
        let project_changed = self.project != project;
        self.observations.invalidate(&self.project);
        self.observations.invalidate(&project);
        if project_changed {
            if let Some(observation) = self.observe() {
                self.observations
                    .remember(self.project.clone(), observation);
            }
            self.project = project;
            self.preference = preference_for(&self.preferences, &self.project);
            self.pending_jj_init = None;
            self.jj_init_in_flight = false;
        }
        self.execution_allowed = execution_allowed;
        let cached = execution_allowed
            .then(|| self.observations.reuse(&self.project, self.preference))
            .flatten();
        self.clear_observation();
        if let Some(observation) = cached {
            self.apply_observation(observation);
        }
        true
    }

    fn observe(&mut self) -> Option<RepositoryObservation> {
        if !self.execution_allowed {
            return None;
        }
        let snapshot = self.snapshot.take()?;
        Some(RepositoryObservation {
            preference: self.preference,
            backend: self.backend.take(),
            snapshot: Some(snapshot),
            additions: self.additions.take(),
            deletions: self.deletions.take(),
        })
    }

    fn apply_observation(&mut self, observation: RepositoryObservation) {
        self.backend = observation.backend;
        self.snapshot = observation.snapshot;
        self.additions = observation.additions;
        self.deletions = observation.deletions;
        self.initialized = self.snapshot.is_some();
    }

    fn ensure_row_focus(&mut self, cx: &mut Context<FarcasterApp>) {
        let keys = self
            .snapshot
            .as_ref()
            .map(|snapshot| {
                snapshot
                    .changes
                    .iter()
                    .map(|change| change.target.key.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for key in keys {
            self.row_focus
                .entry(key)
                .or_insert_with(|| cx.focus_handle());
        }
    }

    pub(in crate::app) fn project_preference(
        &self,
        project: &std::path::Path,
    ) -> BackendPreference {
        preference_for(&self.preferences, project)
    }

    fn select_preference(&mut self, preference: BackendPreference) -> bool {
        if self.preference == preference {
            return false;
        }
        self.preference = preference;
        self.preferences.insert(self.project.clone(), preference);
        self.clear_observation();
        true
    }

    pub(in crate::app) fn can_sync(&self) -> bool {
        self.execution_allowed && self.snapshot_validated && self.sync.action.is_none()
    }

    fn clear_observation(&mut self) {
        self.observations.forget(&self.project);
        self.snapshot_validated = false;
        self.refresh.invalidate();
        self.backend = None;
        self.snapshot = None;
        self.loading = false;
        self.initialized = false;
        self.error = None;
        self.watcher_error = None;
        self.sync.clear();
        self.edits.clear();
        self.additions = None;
        self.deletions = None;
        self.row_focus.clear();
        self.watcher = None;
        self.watcher_binding = None;
        self.watcher_generation = self.watcher_generation.saturating_add(1);
    }
}

impl FarcasterApp {
    pub(in crate::app) fn wait_for_repository_trust(
        &mut self,
    ) -> Option<futures::channel::oneshot::Receiver<()>> {
        self.project.repository.trust_check.as_ref()?;
        let (sender, receiver) = futures::channel::oneshot::channel();
        self.project.repository.center_restore = Some(sender);
        Some(receiver)
    }

    pub(in crate::app) fn select_repository_project(
        &mut self,
        project: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let repository = &mut self.project.repository;
        repository.center_restore = None;
        if let Some((previous, _)) = repository.trust_check.take() {
            repository.execution_allowed = previous;
        }
        if repository.project != project {
            repository.refresh_after_trust = false;
            let preference = preference_for(&repository.preferences, &project);
            let cached = repository.observations.reuse(&project, preference);
            repository.select_project(project.clone(), false);
            if let Some(cached) = cached {
                repository.observations.remember(project.clone(), cached);
            }
        }
        let previous = std::mem::replace(&mut repository.execution_allowed, false);
        repository.trust_check = Some((
            previous,
            cx.spawn(async move |weak, cx| {
                let path = project.clone();
                let allowed = cx
                    .background_spawn(async move {
                        crate::app::project::trust::repository_execution_allowed(&path)
                            .unwrap_or(false)
                    })
                    .await;
                let _ = weak.update(cx, |app, cx| {
                    app.set_repository_project_execution(project, allowed, cx);
                });
            }),
        ));
    }

    pub(in crate::app) fn set_repository_project_execution(
        &mut self,
        project: PathBuf,
        execution_allowed: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some((previous, _)) = self.project.repository.trust_check.take() {
            self.project.repository.execution_allowed = previous;
            if !execution_allowed {
                self.project.repository.observations.forget(&project);
            }
        }
        if let Some(restore) = self.project.repository.center_restore.take()
            && self.project.repository.project == project
        {
            let _ = restore.send(());
        }
        let missed_refresh = std::mem::take(&mut self.project.repository.refresh_after_trust);
        if self
            .project
            .repository
            .select_project(project, execution_allowed)
        {
            self.project.repository.ensure_row_focus(cx);
            self.notify_run_panel(cx);
            self.request_repository_refresh(cx);
        } else {
            self.notify_run_panel(cx);
            if missed_refresh && execution_allowed {
                self.request_repository_refresh(cx);
            }
        }
    }

    pub(in crate::app) fn set_repository_backend_preference(
        &mut self,
        preference: BackendPreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if preference == BackendPreference::Jujutsu {
            if self.project.repository.jj_init_in_flight {
                return;
            }
            let location = self
                .project
                .repository
                .snapshot
                .as_ref()
                .map(|snapshot| Ok(Some(snapshot.location.clone())))
                .unwrap_or_else(|| {
                    RepositoryBackend::discover(
                        &self.project.repository.project,
                        BackendPreference::Auto,
                    )
                    .map(|backend| backend.map(|backend| backend.location().clone()))
                });
            match location.and_then(|location| {
                location
                    .map(|location| {
                        RepositoryBackend::jj_init_required(&location)
                            .map(|required| (location, required))
                    })
                    .transpose()
            }) {
                Ok(Some((location, true))) => {
                    let pending = PendingJjInit {
                        focus: cx.focus_handle(),
                        repository: location.workspace_root.clone(),
                        project: self.project.repository.project.clone(),
                        return_focus: window.focused(cx),
                    };
                    self.cover_native_workspace_surface(cx);
                    self.focus_overlay(&pending.focus, window, cx);
                    self.project.repository.pending_jj_init = Some(pending);
                    cx.notify();
                    return;
                }
                Ok(Some((_, false)) | None) => {}
                Err(error) => {
                    self.project.repository.error = Some(error.to_string());
                    self.notify_run_panel(cx);
                    return;
                }
            }
        }
        self.apply_repository_backend_preference(preference, false, cx);
    }

    fn apply_repository_backend_preference(
        &mut self,
        preference: BackendPreference,
        refresh_unchanged: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.project.repository.select_preference(preference) {
            if refresh_unchanged {
                self.project.repository.clear_observation();
                self.request_repository_refresh(cx);
            }
            return;
        }
        self.composer.project_files.clear();
        self.composer.project_files_error = None;
        self.composer.project_files_project = None;
        self.composer.project_files_loading = None;
        self.persist_repository_preferences(cx);
        self.request_repository_refresh(cx);
    }

    pub(in crate::app) fn close_jj_init_confirmation(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PendingJjInit> {
        let pending = self.project.repository.pending_jj_init.take()?;
        self.restore_overlay_focus(pending.return_focus.clone(), &pending.focus, window, cx);
        self.restore_active_native_workspace_surface(window, cx);
        cx.notify();
        Some(pending)
    }

    pub(in crate::app) fn confirm_jj_init(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pending) = self.close_jj_init_confirmation(window, cx) else {
            return;
        };
        let repository = pending.repository;
        let project = pending.project;
        self.project.repository.jj_init_in_flight = true;
        let task =
            cx.background_spawn(async move { RepositoryBackend::init_jj_colocated(&repository) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.project.repository.project != project {
                    return;
                }
                this.project.repository.jj_init_in_flight = false;
                match result {
                    Ok(()) => this.apply_repository_backend_preference(
                        BackendPreference::Jujutsu,
                        true,
                        cx,
                    ),
                    Err(error) => {
                        this.project.repository.error =
                            Some(format!("Jujutsu initialization failed: {error}"));
                        this.notify_run_panel(cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn request_repository_sync(
        &mut self,
        action: RepositorySyncAction,
        cx: &mut Context<Self>,
    ) {
        if !self.project.repository.can_sync() || self.project.repository.edits.pending.is_some() {
            return;
        }
        let (Some(backend), Some(snapshot)) = (
            self.project.repository.backend.clone(),
            self.project.repository.snapshot.clone(),
        ) else {
            return;
        };
        self.project.repository.sync.action = Some(action);
        self.project.repository.sync.error = None;
        let generation = self.project.repository.sync.generation;
        self.notify_run_panel(cx);
        let task = cx.background_spawn(async move { backend.sync(&snapshot, action) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.project.repository.sync.generation != generation
                    || this.project.repository.sync.action != Some(action)
                {
                    return;
                }
                this.project.repository.sync.action = None;
                this.project.repository.sync.error = result.err().map(|error| error.to_string());
                this.notify_run_panel(cx);
                if this.project.repository.sync.error.is_none() {
                    this.request_repository_refresh(cx);
                }
            });
        })
        .detach();
    }

    pub(crate) fn request_repository_refresh(&mut self, cx: &mut Context<Self>) {
        if self.project.repository.trust_check.is_some() {
            self.project.repository.refresh_after_trust = true;
            return;
        }
        if !self.project.repository.execution_allowed {
            self.project.repository.clear_observation();
            self.notify_run_panel(cx);
            return;
        }
        let repository = &mut self.project.repository;
        repository.observations.invalidate(&repository.project);
        repository.warmed.insert(repository.project.clone());
        let notify = !repository.initialized && !repository.loading;
        self.project.repository.loading = true;
        if !self.project.repository.initialized {
            self.project.repository.error = None;
        }
        let generation = self.project.repository.refresh.request();
        if notify {
            self.notify_run_panel(cx);
        }
        if let Some(generation) = generation {
            self.start_repository_refresh(generation, cx);
        }
    }

    fn start_repository_refresh(&mut self, generation: u64, cx: &mut Context<Self>) {
        let project = self.project.repository.project.clone();
        let preference = self.project.repository.preference;
        let task = cx.background_spawn(async move { observe_project(&project, preference) });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                let Some(completion) = this.project.repository.refresh.finish(generation) else {
                    return;
                };
                if this.project.repository.trust_check.is_some() {
                    this.project.repository.refresh_after_trust = true;
                    this.project.repository.refresh.in_flight = None;
                    this.project.repository.loading = false;
                    return;
                }
                let mut display_changed =
                    completion.publish && !this.project.repository.initialized;
                if completion.publish {
                    this.project.repository.initialized = true;
                    match result {
                        Ok(Some((backend, Ok((snapshot, additions, deletions))))) => {
                            display_changed |= !this.project.repository.snapshot_validated;
                            this.project.repository.snapshot_validated = true;
                            let observation_changed = this
                                .project
                                .repository
                                .snapshot
                                .as_ref()
                                .is_none_or(|current| !displayed_snapshot_eq(current, &snapshot))
                                || this.project.repository.additions != additions
                                || this.project.repository.deletions != deletions;
                            if observation_changed {
                                this.project.repository.row_focus.retain(|key, _| {
                                    snapshot
                                        .changes
                                        .iter()
                                        .any(|change| &change.target.key == key)
                                });
                                for change in &snapshot.changes {
                                    this.project
                                        .repository
                                        .row_focus
                                        .entry(change.target.key.clone())
                                        .or_insert_with(|| cx.focus_handle());
                                }
                            }
                            let location = snapshot.location.clone();
                            this.project.repository.edits.selection.retain(&snapshot);
                            this.project.repository.backend = Some(backend);
                            this.project.repository.snapshot = Some(snapshot);
                            this.project.repository.additions = additions;
                            this.project.repository.deletions = deletions;
                            display_changed |= this.project.repository.error.take().is_some();
                            display_changed |= this.install_repository_watcher(location, cx);
                            if observation_changed {
                                display_changed = true;
                                this.invalidate_repository_file_mentions(cx);
                            }
                        }
                        Ok(Some((backend, Err(error)))) => {
                            let location = backend.location().clone();
                            if this
                                .project
                                .repository
                                .snapshot
                                .as_ref()
                                .is_some_and(|snapshot| snapshot.location != location)
                            {
                                this.project.repository.backend = None;
                                this.project.repository.snapshot = None;
                                this.project.repository.additions = None;
                                this.project.repository.deletions = None;
                                this.project.repository.row_focus.clear();
                                display_changed = true;
                            }
                            this.project.repository.backend = Some(backend);
                            if this.project.repository.snapshot.is_some() {
                                display_changed |= this.install_repository_watcher(location, cx);
                            } else {
                                display_changed |= this.install_repository_discovery_watcher(cx);
                            }
                            let error = error.to_string();
                            display_changed |=
                                this.project.repository.error.as_deref() != Some(error.as_str());
                            this.project.repository.error = Some(error);
                        }
                        Ok(None) => {
                            let had_observation = this.project.repository.backend.is_some()
                                || this.project.repository.snapshot.is_some();
                            this.project.repository.backend = None;
                            this.project.repository.snapshot = None;
                            this.project.repository.additions = None;
                            this.project.repository.deletions = None;
                            display_changed |= this.project.repository.error.take().is_some();
                            this.project.repository.row_focus.clear();
                            display_changed |= this.install_repository_discovery_watcher(cx);
                            if had_observation {
                                display_changed = true;
                                this.invalidate_repository_file_mentions(cx);
                            }
                        }
                        Err(error) => {
                            if this.project.repository.snapshot.is_none() {
                                display_changed |= this.install_repository_discovery_watcher(cx);
                            }
                            let error = error.to_string();
                            display_changed |=
                                this.project.repository.error.as_deref() != Some(error.as_str());
                            this.project.repository.error = Some(error);
                        }
                    }
                }
                if let Some(next) = completion.next {
                    this.start_repository_refresh(next, cx);
                } else {
                    this.project.repository.loading = false;
                }
                if display_changed {
                    this.notify_run_panel(cx);
                }
            });
        })
        .detach();
    }

    fn invalidate_repository_file_mentions(&mut self, cx: &mut Context<Self>) {
        self.composer.project_files.clear();
        self.composer.project_files_error = None;
        self.composer.project_files_project = None;
        self.composer.project_files_loading = None;
        let input = self.composer.input.read(cx);
        let has_active_mention =
            crate::app::composer::file_mentions::query_at_cursor(&input.value(), input.cursor())
                .is_some();
        if has_active_mention {
            self.request_composer_project_files(cx);
        } else {
            self.notify_composer(cx);
        }
    }

    fn persist_repository_preferences(&mut self, cx: &mut Context<Self>) {
        if self.project.repository.preference_save_in_flight {
            self.project.repository.preference_save_pending = true;
            return;
        }
        self.project.repository.preference_save_in_flight = true;
        let preferences = self.project.repository.preferences.clone();
        let task = cx.background_spawn(async move {
            crate::repository::save_preferences(&*crate::app::persistence::open()?, &preferences)
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |this, cx| {
                this.project.repository.preference_save_in_flight = false;
                this.project.repository.preference_error = result.err();
                let rerun = std::mem::take(&mut this.project.repository.preference_save_pending);
                if rerun {
                    this.persist_repository_preferences(cx);
                }
                this.notify_run_panel(cx);
            });
        })
        .detach();
    }
}

fn displayed_snapshot_eq(left: &WorkingCopySnapshot, right: &WorkingCopySnapshot) -> bool {
    left.location == right.location
        && displayed_identity_eq(&left.identity, &right.identity)
        && left.changes.len() == right.changes.len()
        && left
            .changes
            .iter()
            .zip(&right.changes)
            .all(|(left, right)| {
                left.relative_path == right.relative_path
                    && left.original_relative_path == right.original_relative_path
                    && left.layer == right.layer
                    && left.kind == right.kind
                    && left.counts == right.counts
                    && left.target.exists == right.target.exists
            })
}

fn displayed_identity_eq(
    left: &crate::repository::SnapshotIdentity,
    right: &crate::repository::SnapshotIdentity,
) -> bool {
    match (left, right) {
        (
            crate::repository::SnapshotIdentity::Git(left),
            crate::repository::SnapshotIdentity::Git(right),
        ) => left == right,
        (
            crate::repository::SnapshotIdentity::Jujutsu(left),
            crate::repository::SnapshotIdentity::Jujutsu(right),
        ) => {
            left.change_id == right.change_id
                && left.description == right.description
                && left.bookmarks == right.bookmarks
                && left.closest_bookmarks == right.closest_bookmarks
                && left.ahead == right.ahead
                && left.conflicted == right.conflicted
        }
        _ => false,
    }
}

fn preference_for(
    preferences: &BTreeMap<PathBuf, BackendPreference>,
    project: &std::path::Path,
) -> BackendPreference {
    preferences.get(project).copied().unwrap_or_default()
}

#[cfg(test)]
#[path = "mod_tests.rs"]
mod tests;
