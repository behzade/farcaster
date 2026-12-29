use super::worker::WorkerSnapshot;
use crate::Backend;
use farcaster_sessions::SessionKey;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use self::setup::{
    canonical_directory, validate_fixed_profile, validate_start, wait_for_setup, worker_id,
};
use super::{
    concurrency::WorkerConcurrency,
    run::RunCommand,
    worker::{WorkerLaunch, WorkerSessionFactory},
};
use crate::contract::{StartWorker, WorkerContext, WorkerStatus};

#[path = "pool_setup.rs"]
mod setup;

#[path = "pool_family.rs"]
mod family;
use family::FamilyFence;
pub use family::WorkerFamilyStop;
type FamilyKey = (std::path::PathBuf, BTreeSet<SessionKey>);

const MAX_TERMINAL_HISTORY: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WorkerStopMode {
    IdleOnly,
    CancelActive,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WorkerPoolUpdate {
    Catalog,
    Status(String),
}

#[derive(Clone)]
pub struct WorkerPool {
    inner: Arc<PoolInner>,
}

type StatusSink = Arc<dyn Fn(farcaster_sessions::AppSessionId, WorkerStatus) + Send + Sync>;

struct PoolInner {
    status_sink: std::sync::OnceLock<StatusSink>,
    factories: BTreeMap<Backend, Arc<dyn WorkerSessionFactory>>,
    allowed_projects: Mutex<BTreeSet<std::path::PathBuf>>,
    app_proxy: Mutex<Option<String>>,
    concurrency: WorkerConcurrency,
    process_limit: usize,
    updates: async_channel::Sender<WorkerPoolUpdate>,
    update_receiver: async_channel::Receiver<WorkerPoolUpdate>,
    state: Mutex<PoolState>,
}

#[derive(Default)]
struct PoolState {
    sequence: u64,
    retirement: Option<Retirement>,
    records: BTreeMap<String, WorkerRecord>,
    stopping_families: BTreeMap<FamilyKey, FamilyFence>,
}

struct Retirement {
    done: Arc<(Mutex<bool>, Condvar)>,
    incoming: Option<super::caller::WorkerParent>,
    cancelled: bool,
}

struct WorkerRecord {
    snapshot: Arc<Mutex<WorkerSnapshot>>,
    commands: Option<mpsc::Sender<RunCommand>>,
    thread: Option<thread::JoinHandle<()>>,
    factory: Arc<dyn WorkerSessionFactory>,
    launch: WorkerLaunch,
    assignment: Option<super::WorkerAssignment>,
    restored_access_mode: Option<crate::HarnessAccessMode>,
    session_binding: super::caller::SessionBinding,
    parent_binding: super::caller::SessionBinding,
    cleanup_confirmed: Arc<AtomicBool>,
    setup_done: Arc<(Mutex<bool>, Condvar)>,
    setup_cancelled: Arc<Mutex<bool>>,
    setup_stop_requested: Arc<AtomicBool>,
    pending_messages: Vec<crate::PeerMessage>,
}

impl WorkerRecord {
    fn matches_parent(
        &self,
        worker_id: Option<&str>,
        binding: &super::caller::SessionBinding,
    ) -> bool {
        if let Some(saved) = self.launch.parent_worker_id.as_deref()
            && super::CallerRegistry::shared().has_worker(saved)
        {
            return Some(saved) == worker_id;
        }
        let left = self
            .parent_binding
            .lock()
            .ok()
            .and_then(|value| value.clone());
        let right = binding.lock().ok().and_then(|value| value.clone());
        left.zip(right)
            .is_some_and(|(left, right)| left.same_session(&right))
    }

    fn matches_context(&self, parent: &super::CallerContext) -> bool {
        let identity = super::caller::CallerSession::from_context(parent);
        self.matches_parent(
            Some(&parent.worker_id),
            &Arc::new(Mutex::new(Some(identity))),
        )
    }
}

struct ReservedStart {
    id: String,
    prompt: String,
    parent: Option<super::caller::WorkerParent>,
    assignment: Option<super::WorkerAssignment>,
}

enum ReservedStartResult {
    Reserved(ReservedStart),
    Existing {
        assignment: super::WorkerAssignment,
        pending: bool,
    },
}

impl WorkerPool {
    pub fn new(
        factories: BTreeMap<Backend, Arc<dyn WorkerSessionFactory>>,
        default_backend: Backend,
        allowed_project: std::path::PathBuf,
        maximum: usize,
    ) -> Result<Self, String> {
        if maximum == 0 {
            return Err("worker pool capacity must be positive".into());
        }
        if !factories.contains_key(&default_backend) {
            return Err(format!("unknown default worker backend: {default_backend}"));
        }
        let allowed_project = canonical_directory(&allowed_project)?;
        let (updates, update_receiver) = async_channel::unbounded();
        Ok(Self {
            inner: Arc::new(PoolInner {
                status_sink: Default::default(),
                factories,
                allowed_projects: Mutex::new(BTreeSet::from([allowed_project])),
                app_proxy: Mutex::new(None),
                concurrency: WorkerConcurrency::new(maximum),
                process_limit: maximum,
                updates,
                update_receiver,
                state: Mutex::new(PoolState::default()),
            }),
        })
    }

    pub fn set_status_sink(&self, sink: StatusSink) -> Result<(), String> {
        self.inner
            .status_sink
            .set(sink)
            .map_err(|_| "worker status sink already installed".into())
    }

    pub fn updates(&self) -> async_channel::Receiver<WorkerPoolUpdate> {
        self.inner.update_receiver.clone()
    }

    pub fn set_profile_limits(&self, profiles: &super::WorkerProfiles) -> Result<(), String> {
        self.inner.concurrency.set_profile_limits(
            std::iter::once(("inherit".into(), profiles.inherit_limit)).chain(
                profiles
                    .profiles
                    .iter()
                    .map(|profile| (profile.name.clone(), profile.limit)),
            ),
        )
    }

    pub fn restore_families(
        &self,
        families: impl IntoIterator<Item = super::WorkerFamilyLink>,
    ) -> Result<(), String> {
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| "worker pool state is unavailable".to_owned())?;
        for family in families {
            let Some(routing) = family.routing else {
                continue;
            };
            if !crate::valid_worker_name(&routing.name)
                || family.child_session.trim().is_empty()
                || family.parent_session.trim().is_empty()
                || routing.assignment.execution.harness != family.child_backend
            {
                zlog::warn!("Ignore invalid saved worker route for {}", routing.name);
                continue;
            }
            let project = match canonical_directory(&family.project) {
                Ok(project) => project,
                Err(error) => {
                    zlog::warn!("Ignore saved worker route {}: {error}", routing.name);
                    continue;
                }
            };
            let parent_identity = super::caller::CallerSession {
                native: farcaster_sessions::NativeSessionIdentity {
                    project: project.clone(),
                    harness: family.parent_backend,
                    profile_id: family.parent_key.as_ref().and_then(|key| match key {
                        farcaster_sessions::SessionKey::Locator { profile_id, .. } => {
                            profile_id.clone()
                        }
                        _ => None,
                    }),
                    id: family.parent_session.clone(),
                },
                key: family.parent_key.clone(),
            };
            if state.records.values().any(|record| {
                record.launch.project == project
                    && record
                        .parent_binding
                        .lock()
                        .ok()
                        .and_then(|binding| binding.clone())
                        .is_some_and(|identity| identity.same_session(&parent_identity))
                    && record
                        .launch
                        .worker_name
                        .eq_ignore_ascii_case(&routing.name)
            }) {
                return Err(format!(
                    "ambiguous saved worker route for child {}",
                    routing.name
                ));
            }
            let Some(factory) = self.inner.factories.get(&family.child_backend).cloned() else {
                zlog::warn!(
                    "Ignore saved worker route {} for unavailable backend {}",
                    routing.name,
                    family.child_backend
                );
                continue;
            };
            state.sequence = state.sequence.saturating_add(1);
            let id = worker_id(state.sequence)?;
            let snapshot = WorkerSnapshot {
                id: id.clone(),
                backend: family.child_backend,
                project: project.clone(),
                session_key: family.child_key.clone(),
                session_locator: Some(family.child_session.clone()),
                status: WorkerStatus::Idle,
                output: None,
                error: None,
                pending_input: None,
            };
            let session_binding = Arc::new(Mutex::new(Some(super::caller::CallerSession {
                native: farcaster_sessions::NativeSessionIdentity {
                    project: project.clone(),
                    harness: family.child_backend,
                    profile_id: routing.assignment.harness_profile_id.clone(),
                    id: family.child_session.clone(),
                },
                key: family.child_key.clone(),
            })));
            super::CallerRegistry::shared().track_binding(&session_binding);
            let parent_binding = Arc::new(Mutex::new(Some(parent_identity)));
            super::CallerRegistry::shared().track_binding(&parent_binding);
            super::activity::record(&snapshot.project);
            state.records.insert(
                id.clone(),
                WorkerRecord {
                    snapshot: Arc::new(Mutex::new(snapshot)),
                    commands: None,
                    thread: None,
                    factory,
                    launch: WorkerLaunch {
                        slot: None,
                        worker_id: id,
                        worker_name: routing.name,
                        project,
                        parent_session: family.parent_session,
                        parent_worker_id: None,
                        context: WorkerContext::Resume {
                            session_locator: family.child_session,
                        },
                        provider: Some(routing.assignment.execution.provider.clone()),
                        model: Some(routing.assignment.execution.model.clone()),
                        effort: routing.assignment.execution.effort.clone(),
                        service_tier: routing.assignment.execution.service_tier.clone(),
                        harness_profile_id: routing.assignment.harness_profile_id.clone(),
                        access_mode: routing.access_mode,
                        app_proxy: None,
                        ephemeral: false,
                    },
                    assignment: Some(routing.assignment),
                    restored_access_mode: Some(routing.access_mode),
                    session_binding,
                    parent_binding,
                    cleanup_confirmed: Arc::new(AtomicBool::new(true)),
                    setup_done: Arc::new((Mutex::new(true), Condvar::new())),
                    setup_cancelled: Arc::new(Mutex::new(false)),
                    setup_stop_requested: Arc::new(AtomicBool::new(false)),
                    pending_messages: Vec::new(),
                },
            );
        }
        Ok(())
    }

    pub fn set_app_proxy(&self, proxy: Option<String>) -> Result<(), String> {
        *self
            .inner
            .app_proxy
            .lock()
            .map_err(|_| "worker proxy configuration is unavailable".to_owned())? = proxy;
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn delayed_setup_completion_for_test(&self, id: &str) -> Result<impl Drop, String> {
        let state = self
            .inner
            .state
            .lock()
            .map_err(|_| "worker pool state is unavailable")?;
        let record = state.records.get(id).ok_or("worker is unavailable")?;
        Ok(setup::SetupCompletion(record.setup_done.clone()))
    }

    #[cfg(test)]
    pub fn fence_family(&self, parent: &super::CallerContext) -> Result<WorkerFamilyStop, String> {
        let identity = super::caller::CallerSession::from_context(parent);
        let key = identity.key.ok_or("parent has no canonical session key")?;
        let keys = BTreeSet::from([key]);
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| "worker pool state unavailable")?;
        let mut fence = FamilyFence::new(parent.project.clone(), keys.clone());
        fence.expand(&state);
        Ok(WorkerFamilyStop::begin(
            self,
            &mut state,
            (parent.project.clone(), keys),
            fence,
            0,
        ))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn app_proxy(&self) -> Result<Option<String>, String> {
        self.inner
            .app_proxy
            .lock()
            .map(|proxy| proxy.clone())
            .map_err(|_| "worker proxy configuration is unavailable".to_owned())
    }

    pub fn allow_project(&self, project: &Path) -> Result<(), String> {
        let project = canonical_directory(project)?;
        self.inner
            .allowed_projects
            .lock()
            .map_err(|_| "worker project registry is unavailable".to_owned())?
            .insert(project);
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn start(&self, request: StartWorker) -> Result<WorkerSnapshot, String> {
        self.start_assigned(request, None)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn start_assigned(
        &self,
        request: StartWorker,
        assignment: Option<super::WorkerAssignment>,
    ) -> Result<WorkerSnapshot, String> {
        let reserved = self.reserve_start(request, assignment, false, None)?;
        self.provision_reserved(reserved)
    }

    pub fn queue_pending_child(
        &self,
        parent: &super::CallerContext,
        name: &str,
        message: String,
        profile: Option<&str>,
    ) -> Result<Option<super::WorkerAssignment>, String> {
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| "worker pool state is unavailable".to_owned())?;
        state.check_parent(parent)?;
        let Some(record) = find_pending_child(&mut state, parent, name) else {
            return Ok(None);
        };
        let assignment = record
            .assignment
            .clone()
            .ok_or("pending child has no saved worker assignment")?;
        validate_fixed_profile(&assignment, profile)?;
        crate::validate_child_access(parent.access_mode, record.launch.access_mode)?;
        record.pending_messages.push(crate::PeerMessage {
            from: parent.worker_name.clone(),
            message,
        });
        Ok(Some(assignment))
    }

    pub fn queue_assigned(
        &self,
        request: StartWorker,
        assignment: super::WorkerAssignment,
        concurrent_message: crate::PeerMessage,
    ) -> Result<(super::WorkerAssignment, bool, bool), String> {
        let reserved =
            match self.reserve_start(request, Some(assignment), true, Some(concurrent_message))? {
                ReservedStartResult::Existing {
                    assignment,
                    pending,
                } => return Ok((assignment, false, pending)),
                ReservedStartResult::Reserved(reserved) => reserved,
            };
        let queued_assignment = reserved
            .assignment
            .clone()
            .ok_or("queued child has no saved worker assignment")?;
        let worker_id = reserved.id.clone();
        let pool = self.clone();
        if let Err(error) = thread::Builder::new()
            .name(format!("farcaster-worker-setup-{worker_id}"))
            .spawn(move || {
                let _ = pool.provision_reserved(ReservedStartResult::Reserved(reserved));
            })
        {
            let error = format!("queue worker setup: {error}");
            self.fail_reserved_setup(&worker_id, error.clone(), true);
            return Err(error);
        }
        notify(&self.inner.updates);
        Ok((queued_assignment, true, true))
    }

    fn reserve_start(
        &self,
        request: StartWorker,
        assignment: Option<super::WorkerAssignment>,
        deduplicate_child: bool,
        concurrent_message: Option<crate::PeerMessage>,
    ) -> Result<ReservedStartResult, String> {
        validate_start(&request)?;
        let project = canonical_directory(&request.project)?;
        if !self
            .inner
            .allowed_projects
            .lock()
            .map_err(|_| "worker project registry is unavailable".to_owned())?
            .contains(&project)
        {
            return Err(format!(
                "worker project is outside this Farcaster instance: {}",
                project.display()
            ));
        }
        let context = match request.context {
            WorkerContext::Fresh => WorkerContext::Fresh,
            WorkerContext::Session { session_locator } => {
                if session_locator.trim().is_empty() {
                    return Err("worker source session locator must not be empty".into());
                }
                WorkerContext::Session { session_locator }
            }
            WorkerContext::Resume { session_locator } => {
                return Err(format!(
                    "new workers cannot request a retired session resume: {session_locator}"
                ));
            }
        };
        let factory = self
            .inner
            .factories
            .get(&request.backend)
            .ok_or_else(|| format!("unsupported worker backend: {}", request.backend))?
            .clone();
        let app_proxy = self
            .inner
            .app_proxy
            .lock()
            .map_err(|_| "worker proxy configuration is unavailable".to_owned())?
            .clone();
        let parent = request.parent_worker_id.as_ref().map(|parent_id| {
            super::caller::WorkerParent::new(
                parent_id.clone(),
                project.clone(),
                request.name.clone(),
                request.parent_session.clone(),
            )
        });
        let parent_binding = parent
            .as_ref()
            .map(|parent| parent.binding.clone())
            .unwrap_or_default();
        let prompt = if parent.is_some() {
            format!(
                "You are a farcaster child worker. Your final reply goes to your parent.\n\n{}",
                request.prompt
            )
        } else {
            request.prompt
        };

        let mut state = self.admission_state()?;
        let check_family = |state: &PoolState| {
            state.check_family(
                &project,
                request.parent_worker_id.as_deref(),
                &parent_binding,
            )
        };
        check_family(&state)?;
        if deduplicate_child
            && let Some(record) = state.records.values_mut().find(|record| {
                record.launch.project == project
                    && record.matches_parent(request.parent_worker_id.as_deref(), &parent_binding)
                    && record
                        .launch
                        .worker_name
                        .eq_ignore_ascii_case(&request.name)
                    && snapshot(record).is_ok_and(|snapshot| !snapshot.status.terminal())
            })
        {
            let existing = record
                .assignment
                .clone()
                .ok_or("existing child has no saved worker assignment")?;
            if let Some(requested) = assignment.as_ref() {
                validate_fixed_profile(&existing, Some(&requested.profile))?;
            }
            let pending = snapshot(record)?.status == WorkerStatus::Pending;
            if pending && let Some(message) = concurrent_message {
                record.pending_messages.push(message);
            }
            return Ok(ReservedStartResult::Existing {
                assignment: existing,
                pending,
            });
        }
        let slot = self.reserve_slot(assignment.as_ref(), request.backend)?;
        state.sequence = state.sequence.saturating_add(1);
        let id = worker_id(state.sequence)?;
        join_terminal_runs(&mut state)?;
        reap_terminal(&mut state);
        state = self.retire_idle_for_new_worker(state, parent.as_ref())?;
        check_family(&state)?;
        let launch = WorkerLaunch {
            slot: Some(slot),
            worker_id: id.clone(),
            worker_name: request.name,
            project: project.clone(),
            parent_session: request.parent_session,
            parent_worker_id: request.parent_worker_id,
            context,
            provider: request.provider,
            model: request.model,
            effort: request.effort,
            service_tier: assignment
                .as_ref()
                .and_then(|assignment| assignment.execution.service_tier.clone()),
            harness_profile_id: assignment
                .as_ref()
                .and_then(|assignment| assignment.harness_profile_id.clone()),
            access_mode: request.access_mode,
            app_proxy,
            ephemeral: false,
        };
        let initial = WorkerSnapshot {
            id: id.clone(),
            backend: request.backend,
            project,
            session_key: None,
            session_locator: None,
            status: WorkerStatus::Pending,
            output: None,
            error: None,
            pending_input: None,
        };
        super::activity::record(&initial.project);
        state.records.insert(
            id.clone(),
            WorkerRecord {
                snapshot: Arc::new(Mutex::new(initial.clone())),
                commands: None,
                thread: None,
                factory,
                launch,
                assignment: assignment.clone(),
                restored_access_mode: None,
                session_binding: Default::default(),
                parent_binding,
                cleanup_confirmed: Arc::new(AtomicBool::new(false)),
                setup_done: Arc::new((Mutex::new(false), Condvar::new())),
                setup_cancelled: Arc::new(Mutex::new(false)),
                setup_stop_requested: Arc::new(AtomicBool::new(false)),
                pending_messages: Vec::new(),
            },
        );
        Ok(ReservedStartResult::Reserved(ReservedStart {
            id,
            prompt,
            parent,
            assignment,
        }))
    }

    pub fn snapshots(&self) -> Result<Vec<WorkerSnapshot>, String> {
        let state = self
            .inner
            .state
            .lock()
            .map_err(|_| "worker pool state is unavailable".to_owned())?;
        state.records.values().map(snapshot).collect()
    }

    /// Return a live update only when one worker owns this session. Shared bindings
    /// need the same ordering and outcome reconciliation as full catalog discovery.
    pub fn status_snapshot(&self, id: &str) -> Result<Option<WorkerSnapshot>, String> {
        let state = self
            .inner
            .state
            .lock()
            .map_err(|_| "worker pool state is unavailable")?;
        let Some(record) = state.records.get(id) else {
            return Ok(None);
        };
        let worker = snapshot(record)?;
        let Some(key) = worker.session_key.as_ref() else {
            return Ok(None);
        };
        for (other_id, other) in &state.records {
            if other_id == id || other.launch.project != worker.project {
                continue;
            }
            let binding = other
                .session_binding
                .lock()
                .map_err(|_| "worker session binding is unavailable")?;
            if binding.as_ref().and_then(|owner| owner.key.as_ref()) == Some(key) {
                return Ok(None);
            }
        }
        Ok(Some(worker))
    }

    pub fn stop_session_family(
        &self,
        project: &Path,
        sessions: &[SessionKey],
        mode: WorkerStopMode,
    ) -> Result<WorkerFamilyStop, String> {
        self.stop_session_family_with_refresh(project, sessions, mode, |project| {
            super::CallerRegistry::shared().refresh_session_bindings(project)
        })
    }

    pub(super) fn stop_session_family_with_refresh(
        &self,
        project: &Path,
        sessions: &[SessionKey],
        mode: WorkerStopMode,
        refresh: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<WorkerFamilyStop, String> {
        let project = canonical_directory(project)?;
        let keys = sessions.iter().cloned().collect::<BTreeSet<_>>();
        let fence_key = (project.clone(), keys.clone());
        let mut fence = {
            let state = self
                .inner
                .state
                .lock()
                .map_err(|_| "worker pool state is unavailable")?;
            let mut fence = state
                .stopping_families
                .get(&fence_key)
                .cloned()
                .unwrap_or_else(|| FamilyFence::new(project.clone(), keys));
            fence.expand(&state);
            fence
        };
        refresh(&project)?;
        fence.refresh_roots();
        let mut state = self
            .inner
            .state
            .lock()
            .map_err(|_| "worker pool state is unavailable")?;
        let ids = fence.expand(&state);
        // The incoming worker has no record until retirement finishes. Its
        // family can stop and release the fence while we wait for close().
        if let Some(retirement) = &mut state.retirement
            && let Some(parent) = &retirement.incoming
            && fence.matches_parent(&parent.project, Some(&parent.id), &parent.binding)
        {
            if mode == WorkerStopMode::IdleOnly {
                return Err("A worker is starting in this session family".into());
            }
            retirement.cancelled = true;
        }
        if mode == WorkerStopMode::IdleOnly {
            let mut idle = Vec::new();
            for id in &ids {
                let record = &state.records[id];
                let status = snapshot(record)?.status;
                if status.terminal()
                    || (record.thread.is_none() && record.cleanup_confirmed.load(Ordering::SeqCst))
                {
                    continue;
                }
                if status != WorkerStatus::Idle || !record.pending_messages.is_empty() {
                    return Err(
                        "Wait for active workers to finish before moving this session".into(),
                    );
                }
                // A concurrent admission already retired this idle slot. The
                // normal shutdown wait below must still verify its cleanup.
                if record.thread.is_none() {
                    continue;
                }
                let slot = record
                    .launch
                    .slot
                    .as_ref()
                    .ok_or("idle worker has no slot")?;
                idle.push((id.as_str(), slot));
            }
            super::CallerRegistry::shared().retire_idle(&idle)?;
        }
        // The guard owns the canonical key even if cleanup removes the project.
        let stop = WorkerFamilyStop::begin(self, &mut state, fence_key, fence, ids.len());
        self.stop_matching_workers(state, ids, &stop)?;
        Ok(stop)
    }

    fn stop_matching_workers<'a>(
        &'a self,
        mut state: MutexGuard<'a, PoolState>,
        ids: Vec<String>,
        stop: &WorkerFamilyStop,
    ) -> Result<(), String> {
        let setup_waiters = ids
            .iter()
            .filter_map(|id| {
                let record = state.records.get(id)?;
                let (done, _) = &*record.setup_done;
                let unfinished = done.lock().ok().is_some_and(|done| !*done);
                unfinished.then(|| {
                    (
                        id.clone(),
                        record.setup_done.clone(),
                        record.setup_cancelled.clone(),
                        record.setup_stop_requested.clone(),
                    )
                })
            })
            .collect::<Vec<_>>();
        if !setup_waiters.is_empty() {
            drop(state);
            for (_, _, setup_cancelled, setup_stop_requested) in &setup_waiters {
                setup_stop_requested.store(true, Ordering::SeqCst);
                *setup_cancelled
                    .lock()
                    .map_err(|_| "worker setup cancellation state is unavailable".to_owned())? =
                    true;
            }
            state = self
                .inner
                .state
                .lock()
                .map_err(|_| "worker pool state is unavailable".to_owned())?;
            for (id, _, _, _) in &setup_waiters {
                let Some(record) = state.records.get_mut(id) else {
                    continue;
                };
                if let Ok(mut current) = record.snapshot.lock()
                    && current.status == WorkerStatus::Pending
                {
                    current.status = WorkerStatus::Stopped;
                    super::activity::record(&current.project);
                    current.pending_input = None;
                    let _ = self
                        .inner
                        .updates
                        .try_send(WorkerPoolUpdate::Status(id.clone()));
                }
            }
            drop(state);
            for (_, setup_done, _, _) in &setup_waiters {
                wait_for_setup(setup_done)?;
            }
            state = self
                .inner
                .state
                .lock()
                .map_err(|_| "worker pool state is unavailable".to_owned())?;
        }
        let mut failures = Vec::new();
        for id in &ids {
            let Some(record) = state.records.get_mut(id) else {
                continue;
            };
            if record.thread.is_some() {
                if let Err(error) = finish_run(record, RunCommand::Stop) {
                    failures.push(format!("{}: {error}", record.launch.worker_name));
                    continue;
                }
            } else if let Ok(mut current) = record.snapshot.lock()
                && (current.status == WorkerStatus::Pending
                    || record.cleanup_confirmed.load(Ordering::SeqCst))
            {
                current.status = WorkerStatus::Stopped;
                super::activity::record(&current.project);
                current.pending_input = None;
                let _ = self
                    .inner
                    .updates
                    .try_send(WorkerPoolUpdate::Status(id.clone()));
            }
            let current = snapshot(record)?;
            if current.status != WorkerStatus::Stopped
                || !record.cleanup_confirmed.load(Ordering::SeqCst)
            {
                failures.push(current.error.unwrap_or_else(|| {
                    format!("worker {} process cleanup was not confirmed", current.id)
                }));
            }
        }
        if failures.is_empty() {
            stop.confirm(&mut state);
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }

    pub fn resume_child(
        &self,
        parent: &super::CallerContext,
        name: &str,
        message: String,
        profile: Option<&str>,
        route: impl Fn(
            &super::WorkerAssignment,
            crate::HarnessAccessMode,
        ) -> Option<crate::HarnessAccessMode>,
    ) -> Result<Option<super::WorkerAssignment>, String> {
        let (reserved, assignment) = {
            let mut state = self.admission_state()?;
            state.check_parent(parent)?;
            let Some(id) = state.records.iter().find_map(|(id, record)| {
                (record.launch.project == parent.project
                    && record.matches_context(parent)
                    && record.launch.worker_name.eq_ignore_ascii_case(name)
                    && record.thread.is_none()
                    && record.cleanup_confirmed.load(Ordering::SeqCst)
                    && snapshot(record).is_ok_and(|snapshot| snapshot.status == WorkerStatus::Idle))
                .then(|| id.clone())
            }) else {
                return Ok(None);
            };
            let app_proxy = self
                .inner
                .app_proxy
                .lock()
                .map_err(|_| "worker proxy configuration is unavailable".to_owned())?
                .clone();
            let record = &state.records[&id];
            let saved = snapshot(record)?;
            let locator = saved
                .session_locator
                .filter(|locator| !locator.trim().is_empty())
                .ok_or("retired child has no resumable session locator")?;
            let assignment = record
                .assignment
                .clone()
                .ok_or("retired child has no saved worker assignment")?;
            validate_fixed_profile(&assignment, profile)?;
            let requested_access = record.restored_access_mode.unwrap_or(parent.access_mode);
            crate::validate_child_access(parent.access_mode, requested_access)?;
            let access_mode = route(&assignment, requested_access)
                .ok_or("saved child assignment has no protected access mode for this parent")?;
            if record
                .restored_access_mode
                .is_some_and(|saved| access_mode != saved)
            {
                return Err(
                    "saved child access mode is no longer available for this parent".into(),
                );
            }
            let slot = self.reserve_slot(Some(&assignment), saved.backend)?;
            let worker_parent = super::caller::WorkerParent::new(
                parent.worker_id.clone(),
                parent.project.clone(),
                record.launch.worker_name.clone(),
                parent.session.clone(),
            );
            state = self.retire_idle_for_new_worker(state, Some(&worker_parent))?;
            state.check_parent(parent)?;
            let record = state
                .records
                .get_mut(&id)
                .ok_or("retired child is unavailable")?;
            if snapshot(record)?.status != WorkerStatus::Idle || !record.matches_context(parent) {
                return Err("retired child is no longer available for resume".into());
            }
            record.launch.slot = Some(slot);
            record.launch.parent_worker_id = Some(parent.worker_id.clone());
            record.launch.parent_session.clone_from(&parent.session);
            record.launch.context = WorkerContext::Resume {
                session_locator: locator,
            };
            record.launch.access_mode = access_mode;
            record.launch.app_proxy = app_proxy;
            record.cleanup_confirmed.store(false, Ordering::SeqCst);
            record.pending_messages.clear();
            record.setup_stop_requested.store(false, Ordering::SeqCst);
            if let Ok(mut cancelled) = record.setup_cancelled.lock() {
                *cancelled = false;
            }
            record.setup_done = Arc::new((Mutex::new(false), Condvar::new()));
            if let Ok(mut current) = record.snapshot.lock() {
                current.status = WorkerStatus::Pending;
                super::activity::record(&current.project);
                current.error = None;
                current.pending_input = None;
            }
            record.parent_binding = worker_parent.binding.clone();
            let prompt = crate::PeerMessage {
                from: parent.worker_name.clone(),
                message,
            }
            .prompt();
            (
                ReservedStartResult::Reserved(ReservedStart {
                    id,
                    prompt,
                    parent: Some(worker_parent),
                    assignment: Some(assignment.clone()),
                }),
                assignment,
            )
        };
        let ReservedStartResult::Reserved(ref setup) = reserved else {
            return Err("retired child reservation unexpectedly reused another worker".into());
        };
        let worker_id = setup.id.clone();
        let pool = self.clone();
        if let Err(error) = thread::Builder::new()
            .name(format!("farcaster-worker-setup-{worker_id}"))
            .spawn(move || {
                let _ = pool.provision_reserved(reserved);
            })
        {
            let error = format!("queue worker resume: {error}");
            self.fail_reserved_setup(&worker_id, error.clone(), true);
            return Err(error);
        }
        notify(&self.inner.updates);
        Ok(Some(assignment))
    }
}

fn find_pending_child<'a>(
    state: &'a mut PoolState,
    parent: &super::CallerContext,
    name: &str,
) -> Option<&'a mut WorkerRecord> {
    state.records.values_mut().find(|record| {
        record.launch.project == parent.project
            && record.matches_context(parent)
            && record.launch.worker_name.eq_ignore_ascii_case(name)
            && snapshot(record).is_ok_and(|snapshot| snapshot.status == WorkerStatus::Pending)
    })
}

fn notify(updates: &async_channel::Sender<WorkerPoolUpdate>) {
    let _ = updates.try_send(WorkerPoolUpdate::Catalog);
}

impl Drop for PoolInner {
    fn drop(&mut self) {
        let Ok(state) = self.state.get_mut() else {
            return;
        };
        for record in state.records.values() {
            if let Some(commands) = &record.commands {
                let _ = commands.send(RunCommand::Stop);
            }
        }
        for record in state.records.values_mut() {
            if let Some(handle) = record.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

fn reap_terminal(state: &mut PoolState) {
    let remove = state
        .records
        .values()
        .filter(|record| {
            record.cleanup_confirmed.load(Ordering::SeqCst)
                && snapshot(record).is_ok_and(|snapshot| snapshot.status.terminal())
        })
        .count()
        .saturating_sub(MAX_TERMINAL_HISTORY);
    let ids = state
        .records
        .iter()
        .filter(|(_, record)| {
            record.cleanup_confirmed.load(Ordering::SeqCst)
                && snapshot(record).is_ok_and(|snapshot| snapshot.status.terminal())
        })
        .map(|(id, _)| id.clone())
        .take(remove)
        .collect::<Vec<_>>();
    for id in ids {
        if let Some(record) = state.records.remove(&id) {
            super::activity::record(&record.launch.project);
        }
    }
}

fn join_terminal_runs(state: &mut PoolState) -> Result<(), String> {
    for record in state.records.values_mut() {
        if record.thread.is_none()
            || !snapshot(record).is_ok_and(|snapshot| snapshot.status.terminal())
        {
            continue;
        }
        record.commands.take();
        if record
            .thread
            .take()
            .expect("selected worker thread exists")
            .join()
            .is_err()
        {
            return Err("worker thread panicked during cleanup".into());
        }
        if !record.cleanup_confirmed.load(Ordering::SeqCst) {
            return Err(snapshot(record)?
                .error
                .unwrap_or_else(|| "worker process cleanup was not confirmed".into()));
        }
    }
    Ok(())
}

impl WorkerPool {
    fn reserve_slot(
        &self,
        assignment: Option<&super::WorkerAssignment>,
        backend: Backend,
    ) -> Result<super::WorkerSlot, String> {
        let Some(assignment) = assignment else {
            return self.inner.concurrency.reserve();
        };
        if !crate::valid_worker_name(&assignment.profile) {
            return Err("invalid worker profile name".into());
        }
        if assignment.execution.harness != backend {
            return Err("worker assignment does not match the requested backend".into());
        }
        assignment.execution.validate()?;
        self.inner.concurrency.reserve_profile(&assignment.profile)
    }

    // Only admissions need to wait for a replacement to claim the retiring
    // process's capacity. Readers and family stops can still access the pool.
    fn admission_state(&self) -> Result<MutexGuard<'_, PoolState>, String> {
        loop {
            let state = self
                .inner
                .state
                .lock()
                .map_err(|_| "worker pool state is unavailable")?;
            let Some(retirement) = &state.retirement else {
                return Ok(state);
            };
            let done = retirement.done.clone();
            drop(state);
            wait_for_setup(&done)?;
        }
    }

    fn retire_idle_for_new_worker<'a>(
        &'a self,
        mut state: MutexGuard<'a, PoolState>,
        incoming: Option<&super::caller::WorkerParent>,
    ) -> Result<MutexGuard<'a, PoolState>, String> {
        while let Some(id) = idle_worker_to_retire(&state, self.inner.process_limit)? {
            let record = state.records.get_mut(&id).expect("selected worker exists");
            let slot = record
                .launch
                .slot
                .as_ref()
                .ok_or("idle worker has no slot")?;
            super::CallerRegistry::shared().retire_idle(&[(&id, slot)])?;
            // Give family shutdown the same completion signal as a pending setup.
            let done = Arc::new((Mutex::new(false), Condvar::new()));
            record.setup_done = done.clone();
            let commands = record.commands.take();
            let thread = record.thread.take();
            let completion = setup::SetupCompletion(done.clone());
            state.retirement = Some(Retirement {
                done,
                incoming: incoming.cloned(),
                cancelled: false,
            });
            drop(state);
            let result = shutdown(commands, thread, RunCommand::Retire);
            state = self
                .inner
                .state
                .lock()
                .map_err(|_| "worker pool state is unavailable")?;
            let retirement = state.retirement.take().ok_or("missing worker retirement")?;
            drop(completion);
            let record = &state.records[&id];
            check_shutdown(record, result)?;
            if retirement.cancelled {
                return Err("worker session family stopped during admission".into());
            }
        }
        Ok(state)
    }
}

fn idle_worker_to_retire(
    state: &PoolState,
    process_limit: usize,
) -> Result<Option<String>, String> {
    let live = state
        .records
        .values()
        .filter(|record| {
            record.thread.is_some() || !record.cleanup_confirmed.load(Ordering::SeqCst)
        })
        .count();
    let mut remaining = live.saturating_add(1).saturating_sub(process_limit);
    let mut first = None;
    let mut protected = false;
    for (id, record) in &state.records {
        if remaining == 0 {
            break;
        }
        if record.thread.is_some()
            && snapshot(record).is_ok_and(|snapshot| snapshot.status == WorkerStatus::Idle)
            && record
                .launch
                .slot
                .as_ref()
                .is_some_and(|slot| !slot.is_active())
        {
            if state
                .stopping_families
                .values()
                .any(|fence| fence.contains_worker(id))
                || !super::CallerRegistry::shared().worker_inbox_idle(id)
            {
                protected = true;
                continue;
            }
            first.get_or_insert(id);
            remaining -= 1;
        }
    }
    if remaining > 0
        && let Some(error) = state.records.values().find_map(|record| {
            (record.thread.is_none()
                && !record.cleanup_confirmed.load(Ordering::SeqCst)
                && record.setup_done.0.lock().is_ok_and(|done| *done))
            .then(|| {
                snapshot(record)
                    .ok()
                    .and_then(|snapshot| snapshot.error)
                    .unwrap_or_else(|| "worker cleanup is not confirmed".into())
            })
        })
    {
        return Err(error);
    }
    if remaining > 0 && protected {
        return Err("worker capacity is reserved for pending messages or family shutdown".into());
    }
    Ok(first.cloned())
}

fn finish_run(record: &mut WorkerRecord, command: RunCommand) -> Result<(), String> {
    let result = shutdown(record.commands.take(), record.thread.take(), command);
    check_shutdown(record, result)
}

fn shutdown(
    commands: Option<mpsc::Sender<RunCommand>>,
    thread: Option<thread::JoinHandle<()>>,
    command: RunCommand,
) -> (Option<String>, Option<String>) {
    let send_error = commands.and_then(|commands| {
        commands
            .send(command)
            .err()
            .map(|_| "worker command channel is unavailable".to_owned())
    });
    let join_error = thread.and_then(|thread| {
        thread
            .join()
            .err()
            .map(|_| "worker thread panicked during shutdown".to_owned())
    });
    (send_error, join_error)
}

fn check_shutdown(
    record: &WorkerRecord,
    (send_error, join_error): (Option<String>, Option<String>),
) -> Result<(), String> {
    if let Some(join) = join_error {
        return Err(send_error.map_or(join.clone(), |send| format!("{send}; {join}")));
    }
    if record.cleanup_confirmed.load(Ordering::SeqCst) {
        Ok(())
    } else {
        let cleanup = snapshot(record)?
            .error
            .unwrap_or_else(|| "worker process cleanup was not confirmed".into());
        Err(send_error.map_or(cleanup.clone(), |send| format!("{send}; {cleanup}")))
    }
}

fn snapshot(record: &WorkerRecord) -> Result<WorkerSnapshot, String> {
    let mut snapshot = record
        .snapshot
        .lock()
        .map_err(|_| "worker state is unavailable")?
        .clone();
    snapshot.session_key = record
        .session_binding
        .lock()
        .map_err(|_| "worker session binding is unavailable")?
        .as_ref()
        .and_then(|identity| identity.key.clone());
    Ok(snapshot)
}
