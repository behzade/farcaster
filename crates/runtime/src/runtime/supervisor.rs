use super::*;
use crate::agent_activity::SessionStatusRecord;
use crate::agents::Backend;

mod commands;
mod dialog;
mod events;
mod family_commands;
#[cfg(test)]
#[path = "supervisor_proxy_tests.rs"]
mod proxy_tests;

use dialog::{ActiveDialog, STALE_QUESTION};

pub struct RuntimeHandle {
    pub session_targets: HashMap<PathBuf, crate::sessions::SessionTarget>,
    commands: mpsc::Sender<RuntimeCommand>,
    signals: mpsc::Sender<(String, RuntimeSignal)>,
    events: mpsc::Receiver<RuntimeEvent>,
    wake: async_channel::Receiver<()>,
    thread: thread::Thread,
    join: Option<thread::JoinHandle<()>>,
}

struct SupervisorChannels {
    commands: mpsc::Receiver<RuntimeCommand>,
    signals: mpsc::Receiver<(String, RuntimeSignal)>,
    events: UiEventSender,
}

#[cfg(any(test, feature = "test-support"))]
pub struct TestRuntime {
    channels: SupervisorChannels,
    projection: reviews::ReviewProjection,
}

#[cfg(any(test, feature = "test-support"))]
impl TestRuntime {
    pub fn publish(&mut self, mut snapshot: RuntimeSnapshot) {
        self.projection.apply(&mut snapshot);
        self.send_event(RuntimeEvent::Snapshot {
            generation: 1,
            snapshot: Arc::new(snapshot),
        });
    }

    pub fn send_event(&self, event: RuntimeEvent) {
        self.channels
            .events
            .send(event)
            .expect("offline app event receiver");
    }

    pub fn try_recv_signal(&self) -> Option<(String, RuntimeSignal)> {
        self.channels.signals.try_recv().ok()
    }

    pub fn try_recv_command(&self) -> Option<RuntimeCommand> {
        self.channels.commands.try_recv().ok()
    }
}

#[derive(Clone)]
pub(super) struct UiEventSender {
    pub(super) events: mpsc::Sender<RuntimeEvent>,
    pub(super) wake: async_channel::Sender<()>,
}

impl UiEventSender {
    pub(super) fn send(&self, event: RuntimeEvent) -> Result<(), ()> {
        self.events.send(event).map_err(|_| ())?;
        let _ = self.wake.try_send(());
        Ok(())
    }
}

struct Startup {
    project: PathBuf,
    draft: sessions::DraftSession,
    initial_session: Option<sessions::SessionTarget>,
    process_command: AgentLaunchConfig,
    host: Arc<dyn RuntimeHost>,
    catalog: Option<Vec<SessionSummary>>,
    refresh_configuration: bool,
}

impl RuntimeHandle {
    fn channels() -> (Self, SupervisorChannels) {
        let (commands, command_rx) = mpsc::channel();
        let (signals, signal_rx) = mpsc::channel();
        let (events_tx, events) = mpsc::channel();
        let (wake_tx, wake) = async_channel::bounded(1);
        (
            Self {
                session_targets: HashMap::new(),
                commands,
                signals,
                events,
                wake,
                thread: thread::current(),
                join: None,
            },
            SupervisorChannels {
                commands: command_rx,
                signals: signal_rx,
                events: UiEventSender {
                    events: events_tx,
                    wake: wake_tx,
                },
            },
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn offline_for_test() -> (Self, TestRuntime) {
        let (handle, channels) = Self::channels();
        (
            handle,
            TestRuntime {
                channels,
                projection: Default::default(),
            },
        )
    }

    pub fn spawn(
        project: PathBuf,
        draft: crate::sessions::DraftSession,
        initial_session: Option<crate::sessions::SessionTarget>,
        command: AgentLaunchConfig,
        host: Arc<dyn RuntimeHost>,
    ) -> Self {
        Self::spawn_with_catalog(project, draft, initial_session, command, host, None)
    }

    pub fn spawn_with_catalog(
        project: PathBuf,
        draft: crate::sessions::DraftSession,
        initial_session: Option<crate::sessions::SessionTarget>,
        command: AgentLaunchConfig,
        host: Arc<dyn RuntimeHost>,
        catalog: Option<Vec<SessionSummary>>,
    ) -> Self {
        Self::start(Startup {
            project,
            draft,
            initial_session,
            process_command: command,
            host,
            catalog,
            refresh_configuration: true,
        })
    }

    #[cfg(test)]
    pub fn spawn_with(
        project: PathBuf,
        draft_id: String,
        initial_session: Option<crate::sessions::SessionTarget>,
        process_command: AgentLaunchConfig,
        host: Arc<dyn RuntimeHost>,
    ) -> Self {
        Self::start(Startup {
            draft: sessions::DraftSession::with_id(Some(Backend::Pi), draft_id, project.clone()),
            project,
            initial_session,
            process_command,
            host,
            catalog: None,
            refresh_configuration: false,
        })
    }

    fn start(startup: Startup) -> Self {
        let (mut handle, channels) = Self::channels();
        let join = thread::Builder::new()
            .name("farcaster-supervisor".into())
            .spawn(move || Supervisor::new(startup, channels).run())
            .expect("start session supervisor");
        handle.thread = join.thread().clone();
        handle.join = Some(join);
        handle
    }

    pub fn send(&self, command: RuntimeCommand) -> Result<(), String> {
        self.commands
            .send(command)
            .map_err(|_| "Session runtime has stopped".to_owned())?;
        self.thread.unpark();
        Ok(())
    }

    pub fn signal(&self, target: &str, signal: RuntimeSignal) {
        let _ = self.signals.send((target.to_owned(), signal));
        self.thread.unpark();
    }

    pub fn try_recv(&self) -> Result<RuntimeEvent, mpsc::TryRecvError> {
        self.events.try_recv()
    }

    pub fn wake_receiver(&self) -> async_channel::Receiver<()> {
        self.wake.clone()
    }
}

impl Drop for RuntimeHandle {
    fn drop(&mut self) {
        let _ = self.commands.send(RuntimeCommand::Shutdown);
        self.thread.unpark();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

use documents::reconcile_live_session_documents;

#[derive(Clone)]
pub(super) struct SessionEventSender {
    pub(super) sender: mpsc::Sender<RuntimeEvent>,
    pub(super) supervisor: thread::Thread,
}

impl SessionEventSender {
    pub(super) fn send(&self, event: RuntimeEvent) -> Result<(), ()> {
        self.sender.send(event).map_err(|_| ())?;
        self.supervisor.unpark();
        Ok(())
    }
}

pub(super) struct SessionRuntimeHandle {
    commands: mpsc::Sender<RuntimeCommand>,
    signals: mpsc::Sender<RuntimeSignal>,
    pub(super) events: mpsc::Receiver<RuntimeEvent>,
    thread: thread::Thread,
    join: thread::JoinHandle<Result<(), String>>,
}

impl SessionRuntimeHandle {
    pub(super) fn spawn(
        project: PathBuf,
        process_command: AgentLaunchConfig,
        role: SessionRole,
        supervisor: thread::Thread,
        host: Arc<dyn RuntimeHost>,
    ) -> Self {
        let (commands, command_rx) = mpsc::channel();
        let (signals, signal_rx) = mpsc::channel();
        let (event_sender, events) = mpsc::channel();
        let event_tx = SessionEventSender {
            sender: event_sender,
            supervisor,
        };
        let handle = thread::Builder::new()
            .name("farcaster-session".into())
            .spawn(move || {
                run(
                    project,
                    process_command,
                    command_rx,
                    signal_rx,
                    event_tx,
                    role,
                    host,
                )
            })
            .expect("start session runtime");
        Self {
            commands,
            signals,
            events,
            thread: handle.thread().clone(),
            join: handle,
        }
    }

    pub(super) fn send(&self, command: RuntimeCommand) {
        let _ = self.try_send(command);
    }

    fn try_send(&self, command: RuntimeCommand) -> Result<(), String> {
        self.commands
            .send(command)
            .map_err(|_| "Session runtime stopped".to_owned())?;
        self.thread.unpark();
        Ok(())
    }

    fn signal(&self, signal: RuntimeSignal) {
        let _ = self.signals.send(signal);
        self.thread.unpark();
    }

    fn join(self) -> Result<(), String> {
        self.join_with_events(drop)
    }

    fn join_with_events(self, on_event: impl FnMut(RuntimeEvent)) -> Result<(), String> {
        let result = self.join.join();
        self.events.try_iter().for_each(on_event);
        result.map_err(|_| "session runtime thread panicked during shutdown".to_owned())?
    }
}

#[derive(Clone, PartialEq, Eq)]
struct PublishedStatus {
    session: Option<PathBuf>,
    status: RunStatus,
    record: Option<SessionStatusRecord>,
    detail: Option<Arc<str>>,
}

type PublishedStatuses = HashMap<String, PublishedStatus>;

fn resident_status_record(
    published: &PublishedStatuses,
    catalog: &sessions::SessionCatalog,
    target: &str,
    snapshot: Option<&RuntimeSnapshot>,
    path: Option<&std::path::Path>,
) -> Option<SessionStatusRecord> {
    if let Some(id) = sessions::AppSessionId::from_key(target) {
        return Some(SessionStatusRecord::App(id));
    }
    let path = path?;
    if let Some(PublishedStatus {
        session: old_path,
        record: Some(previous),
        ..
    }) = published.get(target)
        && old_path.as_deref() == Some(path)
        && let Some(row) = previous.resolve(catalog)
        && row.path == path
        && snapshot
            .is_none_or(|snapshot| snapshot.harness.is_none() || snapshot.matches_session_row(row))
    {
        return Some(SessionStatusRecord::for_row(row));
    }
    if target.starts_with("session-record:") {
        let mut matches = catalog
            .at_path(path)
            .filter(|row| documents::record_actor_key(&row.catalog_key()) == target);
        if let Some(row) = matches.next()
            && matches.next().is_none()
        {
            return Some(SessionStatusRecord::for_row(row));
        }
    }
    let snapshot = snapshot?;
    if let Some(row) = snapshot.catalog_row_at(catalog, path) {
        return Some(SessionStatusRecord::for_row(row));
    }
    let native_id = &snapshot.session.as_ref()?.session_id;
    if native_id.is_empty()
        || catalog
            .at_path(path)
            .any(|row| snapshot.matches_session_row(row))
    {
        return None;
    }
    Some(SessionStatusRecord::Native(
        crate::agent_activity::WorkerActivityKey {
            path: path.to_owned(),
            native: sessions::NativeSessionIdentity {
                project: snapshot.project.clone(),
                harness: snapshot.harness?,
                profile_id: snapshot.profile_id.clone(),
                id: native_id.clone(),
            },
        },
    ))
}

impl Supervisor {
    fn dialogs(&self, key: &str) -> &[ActiveDialog] {
        self.active_dialogs.get(key).map_or(&[], Vec::as_slice)
    }

    fn blocking_dialog(&self, key: &str) -> Option<&ActiveDialog> {
        self.dialogs(key)
            .iter()
            .find(|dialog| dialog.request.is_blocking())
    }

    fn remove_dialog(&mut self, target: &str, id: &str) {
        self.retain_dialogs(target, |request| request.dialog_id() != Some(id));
    }

    fn retain_dialogs(&mut self, target: &str, keep: impl Fn(&ExtensionUiRequest) -> bool) {
        let Some(dialogs) = self.active_dialogs.get_mut(target) else {
            return;
        };
        for dialog in dialogs.extract_if(.., |dialog| !keep(&dialog.request)) {
            if let Some(id) = dialog.request.dialog_id() {
                let id = notifications::input_id(target, id);
                let _ = self.event_tx.send(RuntimeEvent::SessionInputResolved(id));
            }
        }
        if dialogs.is_empty() {
            self.active_dialogs.remove(target);
        }
    }

    fn publish_current_status(&mut self, target: &str) {
        let status = if self.blocking_dialog(target).is_some() {
            RunStatus::NeedsInput
        } else if let Some(snapshot) = self.latest.get(target) {
            if snapshot.history_preview && snapshot.live_status != RunStatus::Invalid {
                snapshot.live_status
            } else {
                semantic_status(snapshot)
            }
        } else {
            // A dialog can arrive and be dismissed before the first snapshot.
            RunStatus::Working
        };
        self.publish_resident_status(target, status);
    }

    fn publish_resident_status(&mut self, target: &str, status: RunStatus) {
        let snapshot = self.latest.get(target).map(AsRef::as_ref);
        let mut session =
            snapshot.and_then(|s| s.live_session.as_ref().or(s.selected_session.as_ref()));
        let record = resident_status_record(
            &self.published_statuses,
            &self.catalog_sessions,
            target,
            snapshot,
            session.map(PathBuf::as_path),
        );
        if record.is_none()
            && let Some(path) = session
            && self.catalog_sessions.by_path(path).is_some()
        {
            if sessions::session_path(target).is_some() {
                return;
            }
            if sessions::draft_id(target).is_none()
                || self.catalog_sessions.has_shared_path(path)
                || status == RunStatus::Stopped
            {
                session = None;
            }
        }
        let detail = status::status_detail(
            status,
            self.blocking_dialog(target).map(|dialog| &dialog.request),
            snapshot,
        );
        let next = PublishedStatus {
            session: session.cloned(),
            status,
            record,
            detail,
        };
        if self.published_statuses.get(target) == Some(&next) {
            return;
        }
        self.published_statuses
            .insert(target.to_owned(), next.clone());
        let _ = self.event_tx.send(RuntimeEvent::SessionStatus {
            target: target.to_owned(),
            session: next.session,
            status,
            record: next.record,
            detail: next.detail,
        });
    }
}

fn cache_configuration_catalog(
    entries: &mut Vec<farcaster_storage::CachedConfigurationCatalog>,
    harness: Backend,
    profile_id: Option<String>,
    project: PathBuf,
    catalog: crate::agents::ConfigurationCatalog,
) -> bool {
    if let Some(entry) = entries.iter_mut().find(|entry| {
        entry.harness == harness && entry.profile_id == profile_id && entry.project == project
    }) {
        if entry.catalog == catalog {
            return false;
        }
        entry.catalog = catalog;
        return true;
    }
    entries.push(farcaster_storage::CachedConfigurationCatalog {
        harness,
        profile_id,
        project,
        catalog,
    });
    true
}

fn adopts_selected_configuration(snapshot: &RuntimeSnapshot, sessions: &[SessionSummary]) -> bool {
    let session_path = snapshot
        .live_session
        .as_ref()
        .or(snapshot.selected_session.as_ref());
    !session_path.is_some_and(|path| crate::sessions::is_subagent_path(sessions, path))
}

fn update_selected_configuration(
    configurations: &mut HarnessConfigurationStore,
    snapshot: &RuntimeSnapshot,
    command: &RuntimeCommand,
) -> bool {
    match command {
        RuntimeCommand::SetModel(model) | RuntimeCommand::SetModelWithAccessMode { model, .. } => {
            configurations.set_model_for(
                snapshot.harness,
                snapshot.profile_id.as_deref(),
                model.clone(),
            )
        }
        RuntimeCommand::SetThinking(effort) => configurations.set_effort_for(
            snapshot.harness,
            snapshot.profile_id.as_deref(),
            effort.clone(),
        ),
        RuntimeCommand::ResetThinking => {
            configurations.reset_effort_for(snapshot.harness, snapshot.profile_id.as_deref())
        }
        RuntimeCommand::SetAccessMode(access_mode) => configurations.set_access_mode_for(
            snapshot.harness,
            snapshot.profile_id.as_deref(),
            *access_mode,
        ),
        _ => false,
    }
}

fn persist_configurations(
    state: Option<&farcaster_storage::SharedStateStore>,
    configurations: &HarnessConfigurationStore,
) {
    if let Some(state) = state {
        let _ = state.with(|store| store.save_session_control_defaults(&configurations.cached()));
    }
}

fn saved_access_mode(
    state: Option<&farcaster_storage::SharedStateStore>,
    session: &std::path::Path,
    harness: Option<Backend>,
) -> Option<HarnessAccessMode> {
    let state = state?;
    match state.with(|store| store.session_access_mode_for_backend(session, harness)) {
        Ok(mode) => mode,
        Err(error) => {
            zlog::error!("Restore session access mode: {error}");
            None
        }
    }
}

fn send_configured_command(
    actor: &SessionRuntimeHandle,
    command: RuntimeCommand,
    configurations: &HarnessConfigurationStore,
    access_mode: Option<HarnessAccessMode>,
    profile_id: Option<&str>,
) {
    // Both draft commands stage a blank chat. Give the actor the account we
    // resolved before acknowledging the route, even for an existing draft.
    let command = match command {
        RuntimeCommand::ResumeDraft {
            request,
            id,
            harness,
            project,
        } => RuntimeCommand::NewSession {
            request,
            id,
            harness,
            project,
            profile_id: profile_id.map(str::to_owned),
        },
        command => command,
    };
    let defaults_harness = match &command {
        RuntimeCommand::NewSession { harness, .. } => *harness,
        _ => None,
    };
    let defaults = defaults_harness.map(|harness| {
        (
            configurations.model_for(harness, profile_id),
            configurations.effort_for(harness, profile_id),
        )
    });
    let access_mode =
        access_mode.or_else(|| configurations.access_mode_for(defaults_harness, profile_id));
    let catalog = command_target(&command).and_then(|(_, project, harness)| {
        configurations.catalog_command_for_profile(harness, profile_id, &project)
    });
    if matches!(
        &command,
        RuntimeCommand::ForkSession { .. } | RuntimeCommand::RestartSession { .. }
    ) && let Some(catalog) = &catalog
    {
        actor.send(catalog.clone());
    }
    if let Some(mode) = access_mode {
        actor.send(RuntimeCommand::RestoreAccessMode(mode));
    }
    actor.send(command);
    if let Some(catalog) = catalog {
        actor.send(catalog);
    }
    let Some((model, effort)) = defaults else {
        return;
    };
    if let Some(model) = model {
        actor.send(RuntimeCommand::SetModel(model.clone()));
    }
    if let Some(effort) = effort {
        actor.send(RuntimeCommand::SetThinking(effort.to_owned()));
    }
}

type ConfigurationUpdate = (
    Backend,
    Option<String>,
    PathBuf,
    Result<crate::agents::ConfigurationCatalog, String>,
);

struct Supervisor {
    host: Arc<dyn RuntimeHost>,
    process_command: AgentLaunchConfig,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    pending_command: Option<RuntimeCommand>,
    signal_rx: mpsc::Receiver<(String, RuntimeSignal)>,
    event_tx: UiEventSender,
    supervisor_thread: thread::Thread,
    catalog_key: String,
    actors: HashMap<String, SessionRuntimeHandle>,
    selected: String,
    selected_project: PathBuf,
    selected_session: Option<PathBuf>,
    generation: u64,
    latest: HashMap<String, Arc<RuntimeSnapshot>>,
    accounts: super::accounts::AccountService,
    catalog_sessions: sessions::SessionCatalog,
    catalog_generation: u64,
    actor_paths: documents::ActorPaths,
    failed_actor_shutdowns: HashMap<PathBuf, String>,
    failed_draft_shutdowns: HashMap<sessions::AppSessionId, String>,
    interacted: HashSet<String>,
    document_revisions: HashMap<String, (PathBuf, SystemTime, usize)>,
    pending_extensions: HashMap<String, Vec<crate::protocol::ExtensionUiRequest>>,
    active_dialogs: HashMap<String, Vec<ActiveDialog>>,
    clock: u64,
    last_touch: HashMap<String, u64>,
    configurations: HarnessConfigurationStore,
    catalog_state: Option<farcaster_storage::SharedStateStore>,
    configuration_catalogs: Vec<farcaster_storage::CachedConfigurationCatalog>,
    configuration_rx: mpsc::Receiver<ConfigurationUpdate>,
    configuration_tx: Option<mpsc::Sender<ConfigurationUpdate>>,
    configuration_requests: HashSet<(Backend, Option<String>, PathBuf)>,
    requested_access_modes: HashMap<String, (Backend, PathBuf, HarnessAccessMode)>,
    published_statuses: PublishedStatuses,
}

impl Supervisor {
    fn new(startup: Startup, channels: SupervisorChannels) -> Self {
        let Startup {
            project,
            draft,
            initial_session,
            process_command,
            host,
            catalog,
            refresh_configuration,
        } = startup;
        let event_tx = channels.events;
        let supervisor_thread = thread::current();
        let initial_key = format!("draft:{}", draft.id);
        let catalog_key = "catalog".to_owned();
        let initial_project = project.clone();
        let initial_command = initial_draft_command(draft, initial_session.clone());
        let initial_harness = session_actor_harness(&initial_command);
        let mut actors = HashMap::from([
            (
                catalog_key.clone(),
                SessionRuntimeHandle::spawn(
                    project.clone(),
                    process_command.clone(),
                    SessionRole::Catalog(catalog),
                    supervisor_thread.clone(),
                    host.clone(),
                ),
            ),
            (
                initial_key.clone(),
                SessionRuntimeHandle::spawn(
                    project,
                    process_command.clone(),
                    SessionRole::Chat(initial_harness),
                    supervisor_thread.clone(),
                    host.clone(),
                ),
            ),
        ]);
        let selected = initial_key.clone();
        let generation = 0_u64;
        let mut latest = HashMap::<String, Arc<RuntimeSnapshot>>::new();
        let catalog_sessions = sessions::SessionCatalog::default();
        let catalog_generation = 0_u64;
        if let Some(target) = initial_session.clone() {
            latest.insert(
                initial_key.clone(),
                Arc::new(RuntimeSnapshot {
                    project: initial_project.clone(),
                    selected_session: Some(target.path),
                    harness: Some(target.harness),
                    history_preview: true,
                    ..RuntimeSnapshot::default()
                }),
            );
        }
        let mut actor_paths = documents::ActorPaths::default();
        if let Some(target) = &initial_session {
            actor_paths.insert(target.path.clone(), target.harness, initial_key.clone());
        }
        let interacted = HashSet::from([initial_key.clone()]);
        let document_revisions = HashMap::new();
        let pending_extensions = HashMap::<String, Vec<crate::protocol::ExtensionUiRequest>>::new();
        let active_dialogs = HashMap::new();
        let clock = 0_u64;
        let last_touch = HashMap::from([(initial_key.clone(), clock)]);
        let mut configurations = HarnessConfigurationStore::default();
        let catalog_state = host.state_store().ok();
        let configuration_catalogs = catalog_state
            .as_ref()
            .and_then(|state| state.with(|store| store.load_configuration_catalogs()).ok())
            .unwrap_or_default();
        for entry in &configuration_catalogs {
            let mut config = process_command.clone();
            config.profile_id = entry.profile_id.clone();
            crate::agents::seed_configuration_catalog(
                &config,
                entry.harness,
                &entry.project,
                &entry.catalog,
            );
            configurations.set_catalog_for_profile(
                entry.harness,
                entry.profile_id.clone(),
                entry.project.clone(),
                entry.catalog.clone(),
            );
        }
        if let Some(state) = catalog_state.as_ref()
            && let Ok(defaults) = state.with(|store| store.load_session_control_defaults())
        {
            configurations.restore(defaults);
        }
        if let Some(actor) = actors.get(&initial_key) {
            let access_mode = initial_session.as_ref().and_then(|session| {
                saved_access_mode(catalog_state.as_ref(), &session.path, Some(session.harness))
            });
            match configuration_for_target(
                &process_command,
                catalog_state.as_ref(),
                LaunchTarget::for_command(&initial_command).expect("initial session target"),
            ) {
                Ok(config) => send_configured_command(
                    actor,
                    initial_command,
                    &configurations,
                    access_mode,
                    config.profile_id.as_deref(),
                ),
                Err(error) => {
                    let _ = event_tx.send(RuntimeEvent::SystemNotification {
                        kind: NotificationKind::General,
                        title: "Farcaster: Harness configuration unavailable".into(),
                        body: error,
                        target: None,
                    });
                }
            }
        }
        let (configuration_tx, configuration_rx) = mpsc::channel();
        let published_statuses = PublishedStatuses::new();
        if let Ok(prompts) = host
            .state_store()
            .and_then(|state| state.with(|store| agents::queued_prompts(store)))
            .inspect_err(|error| {
                zlog::error!("Recover pending prompts at startup: {error}");
            })
        {
            for prompt in prompts {
                let key = prompt.session.as_ref().map_or_else(
                    || prompt.target.clone(),
                    |session| {
                        let key = actor_paths.session_key(session, prompt.harness, &latest);
                        actor_paths.insert(session.clone(), prompt.harness, key.clone());
                        key
                    },
                );
                let actor = actors.entry(key).or_insert_with(|| {
                    SessionRuntimeHandle::spawn(
                        prompt.project.clone(),
                        process_command.clone(),
                        SessionRole::Chat(Some(prompt.harness)),
                        supervisor_thread.clone(),
                        host.clone(),
                    )
                });
                actor.send(RuntimeCommand::RecoverPending(prompt));
            }
        }
        let selected_session = initial_session.as_ref().map(|target| target.path.clone());
        let accounts =
            super::accounts::AccountService::new(catalog_state.clone(), refresh_configuration);
        Self {
            accounts,
            host,
            process_command,
            command_rx: channels.commands,
            pending_command: None,
            signal_rx: channels.signals,
            event_tx,
            supervisor_thread,
            catalog_key,
            actors,
            selected,
            selected_project: initial_project,
            selected_session,
            generation,
            latest,
            catalog_sessions,
            catalog_generation,
            actor_paths,
            failed_actor_shutdowns: HashMap::new(),
            failed_draft_shutdowns: HashMap::new(),
            interacted,
            document_revisions,
            pending_extensions,
            active_dialogs,
            clock,
            last_touch,
            configurations,
            catalog_state,
            configuration_catalogs,
            configuration_rx,
            configuration_tx: refresh_configuration.then_some(configuration_tx),
            configuration_requests: HashSet::new(),
            requested_access_modes: HashMap::new(),
            published_statuses,
        }
    }

    fn run(mut self) {
        let mut running = true;
        while running {
            self.accounts.tick(
                &self.process_command,
                &self.selected_project,
                &self.event_tx,
            );
            self.drain_configuration_updates();
            self.drain_actor_events();
            running = self.process_next_command();
        }
        for actor in self.actors.values() {
            actor.send(RuntimeCommand::Shutdown);
        }
        for actor in self.actors.into_values() {
            let _ = actor.join();
        }
        let _ = self.event_tx.send(RuntimeEvent::Stopped);
    }
}

pub(super) fn initial_draft_command(
    draft: crate::sessions::DraftSession,
    session: Option<crate::sessions::SessionTarget>,
) -> RuntimeCommand {
    let project = draft.project;
    if let Some(target) = session {
        return RuntimeCommand::SelectSession {
            display_stamp: None,
            session_id: target.id,
            path: target.path,
            harness: target.harness,
            project,
            key: None,
            request: None,
        };
    }
    if draft.app_session_id > 0 {
        RuntimeCommand::ResumeDraft {
            request: None,
            id: draft.id,
            harness: draft.harness,
            project,
        }
    } else {
        RuntimeCommand::NewSession {
            request: None,
            id: draft.id,
            harness: draft.harness,
            profile_id: draft.profile_id,
            project,
        }
    }
}

#[derive(Debug)]
pub(super) enum SupervisorSessionAction {
    Publish(Box<RuntimeEvent>),
    RefreshCatalog,
}

pub(super) fn command_targets_catalog(command: &RuntimeCommand) -> bool {
    matches!(
        command,
        RuntimeCommand::LoadSessions(_)
            | RuntimeCommand::RefreshSessions
            | RuntimeCommand::RefreshWorkerStatus(_)
            | RuntimeCommand::UpdateSessionMetadata(_)
            | RuntimeCommand::CommitSessionRename(_)
            | RuntimeCommand::SetSessionArchived { .. }
            | RuntimeCommand::MoveSession { .. }
            | RuntimeCommand::StopAndMoveSession { .. }
            | RuntimeCommand::PreviewImport { .. }
            | RuntimeCommand::CommitImport { .. }
    )
}

pub(super) fn route_session_discovery(
    actor_key: &str,
    catalog_key: &str,
    event: RuntimeEvent,
) -> SupervisorSessionAction {
    if actor_key == catalog_key {
        SupervisorSessionAction::Publish(Box::new(event))
    } else {
        SupervisorSessionAction::RefreshCatalog
    }
}

fn session_actor_harness(command: &RuntimeCommand) -> Option<Backend> {
    command_target(command)
        .map(|(_, _, harness)| harness)
        .expect("session actors spawn from a harnessed command")
}

fn command_target(command: &RuntimeCommand) -> Option<(String, PathBuf, Option<Backend>)> {
    match command {
        RuntimeCommand::NewSession {
            id,
            project,
            harness,
            ..
        }
        | RuntimeCommand::ResumeDraft {
            id,
            project,
            harness,
            ..
        } => Some((format!("draft:{id}"), project.clone(), *harness)),
        RuntimeCommand::ForkSession {
            path,
            project,
            harness,
            ..
        } => Some((
            format!("fork:{}", path.display()),
            project.clone(),
            Some(*harness),
        )),
        RuntimeCommand::SelectSession {
            path,
            project,
            harness,
            ..
        }
        | RuntimeCommand::RestartSession {
            path,
            project,
            harness,
            ..
        } => Some((
            format!("session:{}", path.display()),
            project.clone(),
            Some(*harness),
        )),
        _ => None,
    }
}

pub(super) fn is_view_only_selection(command: &RuntimeCommand) -> bool {
    matches!(command, RuntimeCommand::SelectSession { .. })
}

pub(super) fn target_command_needs_actor_message(
    command: &RuntimeCommand,
    resident: Option<&RuntimeSnapshot>,
) -> bool {
    let Some(snapshot) = resident else {
        return true;
    };
    match command {
        RuntimeCommand::ResumeDraft {
            harness, project, ..
        } => snapshot.harness != *harness || snapshot.project != *project,
        RuntimeCommand::SelectSession { harness, .. } => {
            snapshot.harness != Some(*harness) || !snapshot.document_ready
        }
        _ => true,
    }
}

pub(super) fn actor_key_for_command(
    command: &RuntimeCommand,
    requested_key: &str,
    paths: &documents::ActorPaths,
    latest: &HashMap<String, Arc<RuntimeSnapshot>>,
) -> String {
    let (path, harness) = match command {
        RuntimeCommand::ForkSession { .. } => {
            return format!("{requested_key}:{}", uuid::Uuid::new_v4());
        }
        RuntimeCommand::SelectSession { path, harness, .. }
        | RuntimeCommand::RestartSession { path, harness, .. } => (path, *harness),
        _ => return requested_key.to_owned(),
    };
    if let Some(key) = paths.resident(path, harness, latest) {
        return key.clone();
    }
    latest
        .iter()
        .find(|(_, snapshot)| {
            snapshot.harness == Some(harness)
                && (snapshot.live_session.as_ref() == Some(path)
                    || snapshot.selected_session.as_ref() == Some(path))
        })
        .map_or_else(
            || paths.available_key(path, harness, requested_key, latest),
            |(key, _)| key.clone(),
        )
}

#[cfg(test)]
#[path = "supervisor_tests.rs"]
mod harness_birth_tests;

#[cfg(test)]
#[path = "catalog_lifecycle_tests.rs"]
mod catalog_lifecycle_tests;
