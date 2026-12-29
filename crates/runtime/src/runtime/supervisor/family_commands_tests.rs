use crate::agents::Backend;
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, SystemTime},
};

use super::*;
use crate::agents::{
    HarnessAccessMode, StartWorker, WorkerContext, WorkerEvent, WorkerInputResponse, WorkerLaunch,
    WorkerPool, WorkerSendMode, WorkerSession, WorkerSessionFactory, WorkerStatus,
};
use crate::sessions::UsageSummary;
use serde_json::json;

#[derive(Default)]
struct LifecycleFactory {
    aborts: Arc<AtomicUsize>,
    closes: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
    fail_close: Arc<AtomicBool>,
    close_gate: Arc<(Mutex<bool>, Condvar)>,
}

struct CloseGateGuard(Arc<(Mutex<bool>, Condvar)>);

impl CloseGateGuard {
    fn block(factory: &LifecycleFactory) -> Self {
        *factory
            .close_gate
            .0
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = true;
        Self(factory.close_gate.clone())
    }
}

impl Drop for CloseGateGuard {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap_or_else(|error| error.into_inner()) = false;
        self.0.1.notify_all();
    }
}

struct LifecycleSession {
    aborts: Arc<AtomicUsize>,
    closes: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
    fail_close: Arc<AtomicBool>,
    close_gate: Arc<(Mutex<bool>, Condvar)>,
}

impl WorkerSessionFactory for LifecycleFactory {
    fn create(&self, _launch: WorkerLaunch) -> Result<Box<dyn WorkerSession>, String> {
        Ok(Box::new(LifecycleSession {
            aborts: self.aborts.clone(),
            closes: self.closes.clone(),
            drops: self.drops.clone(),
            fail_close: self.fail_close.clone(),
            close_gate: self.close_gate.clone(),
        }))
    }
}

impl WorkerSession for LifecycleSession {
    fn send(&mut self, _message: String, _mode: WorkerSendMode) -> Result<(), String> {
        Ok(())
    }

    fn respond(&mut self, _response: WorkerInputResponse) -> Result<(), String> {
        Ok(())
    }

    fn abort(&mut self) -> Result<(), String> {
        self.aborts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn poll(&mut self) -> Option<WorkerEvent> {
        None
    }

    fn close(&mut self) -> Result<(), String> {
        self.closes.fetch_add(1, Ordering::SeqCst);
        let (gate, changed) = &*self.close_gate;
        let mut blocked = gate.lock().map_err(|_| "close gate")?;
        while *blocked {
            blocked = changed.wait(blocked).map_err(|_| "close gate")?;
        }
        if self.fail_close.load(Ordering::SeqCst) {
            Err("gated close failed".into())
        } else {
            Ok(())
        }
    }
}

impl Drop for LifecycleSession {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

fn summary(project: &Path, id: &str, parent: Option<&str>) -> SessionSummary {
    SessionSummary::from_cached(
        id.into(),
        project.join(format!("{id}.jsonl")),
        project.to_owned(),
        id.into(),
        String::new(),
        String::new(),
        parent.map(str::to_owned),
        SystemTime::now(),
        0,
        UsageSummary::default(),
        false,
        true,
        String::new(),
    )
}

fn lifecycle_pool(project: &Path, factory: Arc<LifecycleFactory>) -> Result<WorkerPool, String> {
    let factory: Arc<dyn WorkerSessionFactory> = factory;
    WorkerPool::new(
        BTreeMap::from([(Backend::Pi, factory)]),
        Backend::Pi,
        project.to_owned(),
        4,
    )
}

fn start_worker(
    pool: &WorkerPool,
    project: &Path,
    name: &str,
    parent: &Path,
) -> Result<crate::agents::CallerIdentity, String> {
    let identity = crate::agents::CallerRegistry::shared().issue(
        project,
        crate::agents::CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    identity.bind(parent.to_string_lossy().into_owned());
    let context = crate::agents::CallerRegistry::shared().resolve(identity.token())?;
    pool.start_assigned(
        StartWorker {
            project: project.to_owned(),
            name: name.into(),
            prompt: "stay alive".into(),
            backend: Backend::Pi,
            parent_session: parent.to_string_lossy().into_owned(),
            parent_worker_id: Some(context.worker_id),
            context: WorkerContext::Fresh,
            provider: None,
            model: None,
            effort: None,
            access_mode: HarnessAccessMode::Auto,
        },
        None,
    )?;
    Ok(identity)
}

fn supervisor_for_family(
    state: StateStore,
    sessions: Vec<SessionSummary>,
) -> (Supervisor, mpsc::Receiver<RuntimeEvent>) {
    let (_commands, command_rx) = mpsc::channel();
    let (events_tx, events) = mpsc::channel();
    let (wake, _) = async_channel::bounded(1);
    let (_, configuration_rx) = mpsc::channel();
    (
        Supervisor {
            accounts: crate::runtime::accounts::AccountService::new(None, false),
            host: crate::test_support::host(),
            process_command: AgentLaunchConfig::default(),
            command_rx,
            pending_command: None,
            signal_rx: mpsc::channel().1,
            event_tx: UiEventSender {
                events: events_tx,
                wake,
            },
            supervisor_thread: thread::current(),
            catalog_key: "catalog".into(),
            actors: HashMap::new(),
            selected: "catalog".into(),
            selected_project: sessions[0].project.clone(),
            selected_session: None,
            generation: 0,
            latest: HashMap::new(),
            catalog_sessions: sessions.into(),
            catalog_generation: 7,
            actor_paths: Default::default(),
            failed_actor_shutdowns: HashMap::new(),
            failed_draft_shutdowns: HashMap::new(),
            interacted: HashSet::new(),
            document_revisions: HashMap::new(),
            pending_extensions: HashMap::new(),
            active_dialogs: HashMap::new(),
            clock: 0,
            last_touch: HashMap::new(),
            configurations: HarnessConfigurationStore::default(),
            catalog_state: Some(state.into()),
            configuration_catalogs: Vec::new(),
            configuration_rx,
            configuration_tx: None,
            configuration_requests: HashSet::new(),
            requested_access_modes: HashMap::new(),
            published_statuses: HashMap::new(),
        },
        events,
    )
}

fn attach_catalog(supervisor: &mut Supervisor, database: &Path) {
    let actor = SessionRuntimeHandle::spawn(
        supervisor.selected_project.clone(),
        Default::default(),
        SessionRole::Chat(None),
        thread::current(),
        crate::test_support::host_at(database),
    );
    supervisor
        .actors
        .insert(supervisor.catalog_key.clone(), actor);
}

fn receive_archive_result(supervisor: &mut Supervisor) -> Result<(), String> {
    let key = supervisor.catalog_key.clone();
    loop {
        let event = supervisor.actors[&key]
            .events
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| error.to_string())?;
        if matches!(event, RuntimeEvent::SessionArchiveResult { .. }) {
            supervisor.handle_actor_event(key, event);
            return Ok(());
        }
        assert!(
            !matches!(event, RuntimeEvent::Sessions { .. }),
            "archive reloaded the full catalog"
        );
    }
}

#[test]
fn archive_intent_resolves_a_draft_bound_and_promoted_before_command_execution()
-> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut state = StateStore::open_at(&database)?;
    let mut draft = crate::sessions::DraftSession::with_id(
        Some(Backend::Pi),
        "draft".into(),
        temp.path().into(),
    );
    draft.submitted = true;
    draft.app_session_id = state.allocate_app_session_id(&draft)?;
    let target = ArchiveTarget::App(
        crate::sessions::AppSessionId::new(draft.app_session_id).expect("identity"),
    );
    let command = RuntimeCommand::SetSessionArchived {
        request: ArchiveRequest {
            target,
            archived: true,
            sequence: Some(1),
        },
        draft_saved: None,
    };
    draft.session_path = Some(temp.path().join("bound.jsonl"));
    state.allocate_app_session_id(&draft)?;
    state.remove_draft(&draft.id)?;
    let sessions = state.cached_sessions("")?;
    let path = sessions[0].path.clone();
    let (mut supervisor, events) = supervisor_for_family(state, sessions);
    attach_catalog(&mut supervisor, &database);
    assert!(command_targets_catalog(&command));
    supervisor.actors[&supervisor.catalog_key].send(command.clone());
    receive_archive_result(&mut supervisor)?;
    assert!(archived(&database, &path)?);
    assert!(supervisor.catalog_sessions[0].archived);
    assert!(
        matches!(events.try_recv(), Ok(RuntimeEvent::SessionArchiveResult { rows: Ok(rows), .. }) if rows.len() == 1)
    );
    assert!(events.try_iter().next().is_none());

    supervisor
        .catalog_state
        .as_ref()
        .expect("store")
        .with(|store| {
            let row = &supervisor.catalog_sessions[0];
            let operation = store.begin_session_operation(std::slice::from_ref(row), None, true)?;
            store.record_session_progress(&operation, &[row.target()], None)?;
            store.finish_session_operation(operation)
        })?;
    supervisor.actors[&supervisor.catalog_key].send(command);
    receive_archive_result(&mut supervisor)?;
    assert!(matches!(
        events.try_recv(),
        Ok(RuntimeEvent::SessionArchiveResult { rows: Err(_), .. })
    ));
    Ok(())
}

fn archived(database: &Path, path: &Path) -> Result<bool, String> {
    let state = StateStore::open_at(database)?;
    let path = crate::sessions::normalize_session_path(path);
    Ok(state
        .cached_sessions("")?
        .into_iter()
        .find(|session| session.path == path)
        .ok_or_else(|| format!("missing session {}", path.display()))?
        .archived)
}

fn wait_for(counter: &AtomicUsize, expected: usize) {
    for _ in 0..100 {
        if counter.load(Ordering::SeqCst) >= expected {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("counter did not reach {expected}");
}

fn write_transcript(root: &SessionSummary) -> Result<(), String> {
    fs::write(
        &root.path,
        format!(
            "{}\n",
            json!({
                "type":"session","version":3,"id":root.id,"cwd":root.project
            })
        ),
    )
    .map_err(|error| error.to_string())
}

#[test]
fn shared_path_delete_keeps_sibling_actor_and_queue_and_reports_local_failure() -> Result<(), String>
{
    for failure in [None, Some("commit"), Some("receipt")] {
        let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
        let database = temp.path().join("state.sqlite3");
        let mut root = summary(temp.path(), "root", None);
        root.archived = true;
        write_transcript(&root)?;
        let mut other = summary(temp.path(), "other", None);
        other.harness = Backend::Codex;
        other.path = root.path.clone();
        let mut store = StateStore::open_at(&database)?;
        store.replace_sessions(&[root, other])?;
        let rows = store.cached_sessions("")?;
        let root = rows
            .iter()
            .find(|r| r.harness == Backend::Pi)
            .unwrap()
            .clone();
        let other = rows
            .iter()
            .find(|r| r.harness == Backend::Codex)
            .unwrap()
            .clone();
        let mut ids = Vec::new();
        for row in &rows {
            ids.push(store.enqueue_prompt(
                &sessions::session_buffer(row.harness, &row.path),
                row.harness,
                &row.project,
                Some(&row.path),
                crate::protocol::PromptMode::Normal,
                &row.id,
                &[],
            )?);
        }
        if let Some(mode) = failure {
            let trigger = if mode == "commit" {
                "CREATE TRIGGER reject_delete BEFORE DELETE ON sessions BEGIN SELECT RAISE(ABORT,'local delete failed'); END;"
            } else {
                "CREATE TRIGGER reject_progress BEFORE UPDATE OF result_json ON session_ops BEGIN SELECT RAISE(ABORT,'local delete failed'); END;"
            };
            store
                .with_connection(|db| db.execute_batch(trigger))
                .map_err(|e| e.to_string())?;
        }
        let pool = lifecycle_pool(temp.path(), Arc::new(LifecycleFactory::default()))?;
        let (mut supervisor, events) = supervisor_for_family(store, rows);
        supervisor.host = crate::test_support::host_at(&database);
        let sibling = sessions::session_target(&other.path);
        supervisor
            .actor_paths
            .insert(other.path.clone(), other.harness, sibling.clone());
        supervisor.selected = sibling.clone();
        supervisor.selected_session = Some(other.path.clone());
        farcaster_mcp_server::with_test_worker_pool(pool, || {
            assert!(supervisor.handle_session_family_command(
                &RuntimeCommand::StopAndDeleteSessionFamily {
                    family: [root.clone()].into(),
                }
            ));
        });
        let result = events.try_iter().collect::<Vec<_>>();
        assert!(!root.path.exists(), "{result:?}");
        assert_eq!(supervisor.selected, sibling);
        assert_eq!(
            supervisor.actor_paths.get(&other.path, other.harness),
            Some(&sibling)
        );
        let state = StateStore::open_at(&database)?;
        let pending = state.queued_prompts()?;
        assert!(pending.iter().any(|prompt| prompt.message == "other"));
        assert_eq!(pending.len(), 1);
        assert_eq!(
            state.pending_outbox_ids(&ids)?.len(),
            if failure.is_some() { 2 } else { 1 }
        );
        assert_eq!(
            state.cached_session(other.app_session_id)?.unwrap().title,
            other.title
        );
        assert_eq!(
            state.cached_session(root.app_session_id)?.is_some(),
            failure.is_some()
        );
        let deleted = result.iter().find_map(|event| match event {
            RuntimeEvent::SessionDeleted { family, .. } => Some(family.as_ref()),
            _ => None,
        });
        assert_eq!(
            deleted,
            failure.is_none().then_some(std::slice::from_ref(&root)),
            "{result:?}"
        );
        if failure.is_some() {
            assert!(
                result.iter().any(
                    |event| matches!(event, RuntimeEvent::SessionsFailed { message, .. }
                if message.contains("local delete failed"))
                ),
                "{result:?}"
            );
        }
    }
    Ok(())
}

struct StoredFamily {
    supervisor: Supervisor,
    events: mpsc::Receiver<RuntimeEvent>,
    family: Arc<[SessionSummary]>,
}

fn stored_family(
    db: &Path,
    root: SessionSummary,
    child: SessionSummary,
) -> Result<StoredFamily, String> {
    let mut store = StateStore::open_at(db)?;
    store.replace_sessions(&[root, child])?;
    store
        .with_connection(|db| {
            db.execute(
                "UPDATE sessions SET parent_id=(SELECT id FROM sessions WHERE backend_id='root')
                 WHERE backend_id='child'",
                [],
            )
        })
        .map_err(|e| e.to_string())?;
    let rows = store.cached_sessions("")?;
    let key = rows
        .iter()
        .find(|row| row.id == "root")
        .unwrap()
        .catalog_key();
    let (mut supervisor, events) = supervisor_for_family(store, rows);
    supervisor.host = crate::test_support::host_at(db);
    let family = supervisor.catalog_sessions.checked_family(&key).unwrap();
    assert_eq!(family.len(), 2);
    Ok(StoredFamily {
        supervisor,
        events,
        family,
    })
}

#[test]
fn partial_deletion_reports_only_committed_children_before_failure() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let db = dir.path().join("db");
    let profile = crate::agents::HarnessProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name: "Unavailable Codex".into(),
        backend: Backend::Codex,
        executable: dir.path().join("missing-executable"),
        data_directory: None,
    };
    let mut root = summary(dir.path(), "root", None);
    root.archived = true;
    root.harness = Backend::Codex;
    root.profile_id = Some(profile.id.clone());
    root.path = dir
        .path()
        .join("profiles")
        .join(&profile.id)
        .join("codex-cli/root");
    let mut child = summary(dir.path(), "child", Some("root"));
    child.parent_harness = Some(Backend::Codex);
    write_transcript(&child)?;
    let StoredFamily {
        mut supervisor,
        events,
        family,
    } = stored_family(&db, root, child)?;
    assert_eq!(family[0].profile_id.as_ref(), Some(&profile.id));
    supervisor.process_command.profiles.replace(vec![profile])?;
    let pool = lifecycle_pool(dir.path(), Arc::new(LifecycleFactory::default()))?;
    farcaster_mcp_server::with_test_worker_pool(pool, || {
        supervisor.handle_session_family_command(&RuntimeCommand::StopAndDeleteSessionFamily {
            family: family.clone(),
        })
    });
    let results = events
        .try_iter()
        .filter(|event| {
            matches!(
                event,
                RuntimeEvent::SessionDeleted { .. } | RuntimeEvent::SessionsFailed { .. }
            )
        })
        .collect::<Vec<_>>();
    assert!(!family[1].path.exists(), "{results:?}");
    let store = StateStore::open_at(&db)?;
    assert!(store.cached_session(family[0].app_session_id)?.is_some());
    assert!(store.cached_session(family[1].app_session_id)?.is_none());
    let [
        RuntimeEvent::SessionDeleted {
            family: removed, ..
        },
        RuntimeEvent::SessionsFailed { .. },
    ] = results.as_slice()
    else {
        return Err(format!("Expected deletion before failure, got {results:?}"));
    };
    assert_eq!(removed.as_ref(), &family[1..]);
    Ok(())
}

#[test]
fn deletion_after_a_partial_move_checks_each_members_project() -> Result<(), String> {
    let source = tempfile::tempdir().map_err(|e| e.to_string())?;
    let destination = tempfile::tempdir().map_err(|e| e.to_string())?;
    let db = source.path().join("db");
    let root = summary(destination.path(), "root", None);
    let child = summary(source.path(), "child", Some("root"));
    write_transcript(&root)?;
    write_transcript(&child)?;
    let StoredFamily {
        mut supervisor,
        family,
        ..
    } = stored_family(&db, root, child)?;
    let factory = Arc::new(LifecycleFactory::default());
    let pool = lifecycle_pool(source.path(), factory.clone())?;
    pool.allow_project(destination.path())?;
    let parent = start_worker(&pool, source.path(), "child-worker", &family[1].path)?;
    parent.bind_execution_for_test(crate::agents::ExecutionBinding {
        session_record: family[1].app_session_id,
        turn_id: "child-turn".into(),
        prompt_id: None,
    });
    farcaster_mcp_server::with_test_worker_pool(pool, || {
        supervisor.change_session_family(&family, None, true, false)
    })?;
    assert_eq!(factory.closes.load(Ordering::SeqCst), 1);
    assert!(family.iter().all(|row| !row.path.exists()));
    assert!(StateStore::open_at(&db)?.cached_sessions("")?.is_empty());
    Ok(())
}

#[test]
fn preflight_rejects_changed_or_unsupported_family_before_stopping_workers() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut root = summary(temp.path(), "root", None);
    root.archived = true;
    write_transcript(&root)?;
    let mut child = summary(temp.path(), "child", Some("root"));
    child.harness = Backend::Claude;
    child.parent_harness = Some(root.harness);
    let mut state = StateStore::open_at(&database)?;
    state.replace_sessions(&[root.clone(), child.clone()])?;
    state.enqueue_prompt(
        &sessions::session_target(&root.path),
        root.harness,
        &root.project,
        Some(&root.path),
        crate::protocol::PromptMode::Normal,
        "keep",
        &[],
    )?;
    let factory = Arc::new(LifecycleFactory::default());
    let pool = lifecycle_pool(temp.path(), factory.clone())?;
    let _parent = start_worker(&pool, temp.path(), "family-child", &root.path)?;
    let (mut supervisor, events) = supervisor_for_family(state, vec![root.clone(), child.clone()]);
    supervisor.host = crate::test_support::host_at(&database);
    farcaster_mcp_server::with_test_worker_pool(pool, || {
        for (family, reason) in [
            (vec![root.clone()], "family changed"),
            (vec![root.clone(), child], "not supported"),
        ] {
            assert!(supervisor.handle_session_family_command(
                &RuntimeCommand::StopAndDeleteSessionFamily {
                    family: family.into()
                }
            ));
            let result = events.try_iter().collect::<Vec<_>>();
            assert!(
                result.iter().any(|event| matches!(event,
                RuntimeEvent::SessionsFailed { message, .. } if message.contains(reason))),
                "{result:?}"
            );
            assert!(
                result
                    .iter()
                    .all(|event| !matches!(event, RuntimeEvent::SessionDeleted { .. }))
            );
        }
        assert_eq!(factory.aborts.load(Ordering::SeqCst), 0);
    });
    assert!(root.path.is_file());
    assert_eq!(StateStore::open_at(&database)?.queued_prompts()?.len(), 1);
    Ok(())
}

#[test]
fn rejected_move_preserves_selected_actor_queue_and_command_route() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = summary(temp.path(), "root", None);
    write_transcript(&root)?;
    let mut state = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
    state.replace_sessions(std::slice::from_ref(&root))?;
    let pool = lifecycle_pool(temp.path(), Arc::new(LifecycleFactory::default()))?;
    let (mut supervisor, events) = supervisor_for_family(state, vec![root.clone()]);
    let key = format!("session:{}", root.path.display());
    let (actor_commands, actor_command_rx) = mpsc::channel();
    let (_actor_events_tx, actor_events) = mpsc::channel();
    let join = thread::spawn(move || {
        while let Ok(command) = actor_command_rx.recv() {
            if matches!(command, RuntimeCommand::Shutdown) {
                break;
            }
        }
        Ok(())
    });
    supervisor.actors.insert(
        key.clone(),
        SessionRuntimeHandle {
            commands: actor_commands,
            signals: mpsc::channel().0,
            events: actor_events,
            thread: join.thread().clone(),
            join,
        },
    );
    supervisor
        .actor_paths
        .insert(root.path.clone(), root.harness, key.clone());
    supervisor.selected = key.clone();
    supervisor.selected_session = Some(root.path.clone());
    let host_state = supervisor.host.state_store()?;
    host_state.with(|store| {
        store.replace_sessions(std::slice::from_ref(&root))?;
        store.enqueue_prompt(
            &key,
            Backend::Pi,
            temp.path(),
            Some(&root.path),
            crate::protocol::PromptMode::Normal,
            "do not replay",
            &[],
        )?;
        Ok(())
    })?;

    farcaster_mcp_server::with_test_worker_pool(pool, || {
        assert!(
            supervisor.handle_session_family_command(&RuntimeCommand::StopAndMoveSession {
                family: [root.clone()].into(),
                target_project: temp.path().join("missing-project"),
            },)
        );
        assert_eq!(supervisor.selected, key);
        assert_eq!(
            supervisor.actor_paths.get(&root.path, root.harness),
            Some(&key)
        );
        assert!(supervisor.actors.contains_key(&key));
        assert!(root.path.is_file());
        assert_eq!(host_state.with(|store| store.queued_prompts())?.len(), 1);
        let failure_events = events.try_iter().collect::<Vec<_>>();
        assert!(
            failure_events.iter().any(|event| matches!(
                event,
                RuntimeEvent::SessionsFailed { message, .. }
                    if message.contains("resolve target project")
            )),
            "{failure_events:?}"
        );
        assert!(
            failure_events
                .iter()
                .all(|event| !matches!(event, RuntimeEvent::SessionMoved { .. }))
        );

        assert_eq!(supervisor.generation, 0);
        supervisor
            .actors
            .remove(&key)
            .unwrap()
            .send(RuntimeCommand::Shutdown);
        Ok(())
    })
}

#[test]
fn failed_stop_keeps_an_archived_session_and_its_pending_message() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut root = summary(temp.path(), "root", None);
    root.archived = true;
    write_transcript(&root)?;
    let mut state = StateStore::open_at(&database)?;
    state.replace_sessions(std::slice::from_ref(&root))?;
    let factory = Arc::new(LifecycleFactory::default());
    factory.fail_close.store(true, Ordering::SeqCst);
    let pool = lifecycle_pool(temp.path(), factory)?;
    let _parent = start_worker(&pool, temp.path(), "family-child", &root.path)?;
    let (mut supervisor, events) = supervisor_for_family(state, vec![root.clone()]);
    let host_state = supervisor.host.state_store()?;
    let prompt = host_state.with(|store| {
        store.replace_sessions(std::slice::from_ref(&root))?;
        store.enqueue_prompt(
            &format!("session:{}", root.path.display()),
            Backend::Pi,
            temp.path(),
            Some(&root.path),
            crate::protocol::PromptMode::Normal,
            "keep this message",
            &[],
        )
    })?;

    farcaster_mcp_server::with_test_worker_pool(pool, || {
        assert!(supervisor.handle_session_family_command(
            &RuntimeCommand::StopAndDeleteSessionFamily {
                family: [root.clone()].into(),
            },
        ));
        assert!(
            supervisor
                .catalog_sessions
                .iter()
                .any(|session| session.path == root.path)
        );
        assert!(archived(&database, &root.path)?);
        assert!(
            host_state
                .with(|store| store.queued_prompts())?
                .iter()
                .any(|row| row.id == prompt)
        );
        assert!(events.try_iter().any(|event| matches!(
            event,
            RuntimeEvent::SessionsFailed { message, .. } if message.contains("gated close failed")
        )));
        Ok(())
    })
}

#[test]
fn direct_delete_preserves_files_and_queue_when_a_worker_cannot_stop() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut root = summary(temp.path(), "root", None);
    root.archived = true;
    write_transcript(&root)?;
    let original = fs::read_to_string(&root.path).unwrap();
    let mut state = StateStore::open_at(&database)?;
    state.replace_sessions(std::slice::from_ref(&root))?;
    let factory = Arc::new(LifecycleFactory::default());
    factory.fail_close.store(true, Ordering::SeqCst);
    let pool = lifecycle_pool(temp.path(), factory)?;
    let _parent = start_worker(&pool, temp.path(), "family-child", &root.path)?;
    let (mut supervisor, events) = supervisor_for_family(state, vec![root.clone()]);
    let host_state = supervisor.host.state_store()?;
    let prompt = host_state.with(|store| {
        store.replace_sessions(std::slice::from_ref(&root))?;
        store.enqueue_prompt(
            &format!("session:{}", root.path.display()),
            Backend::Pi,
            temp.path(),
            Some(&root.path),
            crate::protocol::PromptMode::Normal,
            "keep this message",
            &[],
        )
    })?;

    farcaster_mcp_server::with_test_worker_pool(pool, || {
        assert!(
            supervisor.handle_session_family_command(&RuntimeCommand::DeleteSessionFamily {
                family: [root.clone()].into(),
            },)
        );
        assert!(
            supervisor
                .catalog_sessions
                .iter()
                .any(|session| session.path == root.path)
        );
        assert!(archived(&database, &root.path)?);
        assert_eq!(
            std::fs::read_to_string(&root.path).map_err(|error| error.to_string())?,
            original
        );
        assert!(
            host_state
                .with(|store| store.queued_prompts())?
                .iter()
                .any(|row| row.id == prompt)
        );
        assert!(events.try_iter().any(|event| matches!(
            event,
            RuntimeEvent::SessionsFailed { message, .. } if message.contains("gated close failed")
        )));
        Ok(())
    })
}

#[test]
fn retrying_actor_blocks_destructive_family_commands() {
    let mut snapshot = RuntimeSnapshot::default();
    assert!(!session_actor_has_active_work(&snapshot, false));
    Arc::make_mut(&mut snapshot.conversation).reduce(&json!({
        "type": "auto_retry_start",
        "attempt": 1,
    }));

    assert!(!snapshot.conversation.running);
    assert!(snapshot.conversation.retrying);
    assert!(session_actor_has_active_work(&snapshot, false));
}

#[test]
fn supervisor_waits_for_pool_shutdown_before_archiving_and_leaves_other_families_alive()
-> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let root = summary(temp.path(), "root", None);
    let child = summary(temp.path(), "child", Some("root"));
    let unrelated = summary(temp.path(), "unrelated", None);
    let mut state = StateStore::open_at(&database)?;
    state.replace_sessions(&[root.clone(), child.clone(), unrelated.clone()])?;

    let factory = Arc::new(LifecycleFactory::default());
    let pool = lifecycle_pool(temp.path(), factory.clone())?;
    let release_close_gate = CloseGateGuard::block(&factory);
    let _parent = start_worker(&pool, temp.path(), "family-child", &root.path)?;
    let _other_parent = start_worker(&pool, temp.path(), "other-child", &unrelated.path)?;
    let (mut supervisor, events) =
        supervisor_for_family(state, vec![root.clone(), child, unrelated.clone()]);

    attach_catalog(&mut supervisor, &database);
    farcaster_mcp_server::with_test_worker_pool(pool.clone(), || {
        let _release_close_gate = release_close_gate;
        let path = root.path.clone();
        let handle =
            thread::spawn(move || {
                let mut supervisor = supervisor;
                assert!(supervisor.handle_session_family_command(
                    &RuntimeCommand::StopSessionFamily { path, key: None }
                ));
                supervisor
            });
        wait_for(&factory.closes, 1);
        assert!(!archived(&database, &root.path)?);
        assert!(events.try_iter().all(|event| !matches!(
            event,
            RuntimeEvent::SessionStatus { ref status, .. } if *status == RunStatus::Stopped
        )));
        assert_eq!(factory.aborts.load(Ordering::SeqCst), 1);

        *factory.close_gate.0.lock().map_err(|_| "close gate")? = false;
        factory.close_gate.1.notify_all();
        let mut supervisor = handle.join().map_err(|_| "supervisor test panicked")?;
        receive_archive_result(&mut supervisor)?;
        assert!(archived(&database, &root.path)?);
        assert_eq!(factory.aborts.load(Ordering::SeqCst), 1);
        assert_eq!(factory.closes.load(Ordering::SeqCst), 1);
        assert_eq!(factory.drops.load(Ordering::SeqCst), 1);
        assert_eq!(
            pool.snapshots()?
                .into_iter()
                .filter(|worker| worker.status == WorkerStatus::Running)
                .count(),
            1,
            "an unrelated family must remain usable after the target shutdown"
        );
        assert!(events.try_iter().any(|event| matches!(
            event,
            RuntimeEvent::SessionStatus { ref status, .. } if *status == RunStatus::Stopped
        )));
        assert!(
            supervisor
                .catalog_sessions
                .iter()
                .find(|session| session.path == root.path)
                .is_some_and(|session| session.archived)
        );

        drop(pool.stop_session_family(
            temp.path(),
            &[unrelated.key()],
            crate::agents::WorkerStopMode::CancelActive,
        )?);
        Ok(())
    })
}

#[test]
fn confirmed_stop_archives_only_the_persisted_record_at_a_shared_locator() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let pi = summary(temp.path(), "shared", None);
    let mut codex = pi.clone();
    codex.harness = Backend::Codex;
    let mut state = StateStore::open_at(&database)?;
    state.replace_sessions(&[pi, codex])?;
    let mut rows = state.cached_sessions("")?;
    assert_eq!(rows.len(), 2);
    for row in &mut rows {
        row.is_running = true;
    }
    let requested = rows[0].clone();
    let other = rows[1].clone();
    let pool = lifecycle_pool(temp.path(), Arc::new(LifecycleFactory::default()))?;
    let (mut supervisor, events) = supervisor_for_family(state, rows);
    attach_catalog(&mut supervisor, &database);

    farcaster_mcp_server::with_test_worker_pool(pool, || {
        assert!(
            supervisor.handle_session_family_command(&RuntimeCommand::StopSessionFamily {
                path: requested.path.clone(),
                key: Some(requested.catalog_key()),
            })
        );
        let before_archive = events.try_iter().collect::<Vec<_>>();
        assert!(
            before_archive
                .iter()
                .all(|event| !matches!(event, RuntimeEvent::SessionsFailed { .. })),
            "{before_archive:?}"
        );
        assert!(
            supervisor
                .catalog_sessions
                .by_key(&other.catalog_key())
                .unwrap()
                .is_running
        );
        assert!(
            !supervisor
                .catalog_sessions
                .by_key(&requested.catalog_key())
                .unwrap()
                .is_running
        );
        receive_archive_result(&mut supervisor)?;
        let state = StateStore::open_at(&database)?;
        let saved = state.cached_sessions("")?;
        assert!(
            saved
                .iter()
                .find(|row| row.same_record(&requested))
                .unwrap()
                .archived
        );
        assert!(
            !saved
                .iter()
                .find(|row| row.same_record(&other))
                .unwrap()
                .archived
        );
        Ok(())
    })
}

#[test]
fn supervisor_does_not_archive_or_report_stopped_when_pool_close_fails() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let root = summary(temp.path(), "root", None);
    let mut state = StateStore::open_at(&database)?;
    state.replace_sessions(std::slice::from_ref(&root))?;
    let factory = Arc::new(LifecycleFactory::default());
    factory.fail_close.store(true, Ordering::SeqCst);
    let pool = lifecycle_pool(temp.path(), factory.clone())?;
    let _parent = start_worker(&pool, temp.path(), "family-child", &root.path)?;
    let (mut supervisor, events) = supervisor_for_family(state, vec![root.clone()]);

    farcaster_mcp_server::with_test_worker_pool(pool, || {
        assert!(
            supervisor.handle_session_family_command(&RuntimeCommand::StopSessionFamily {
                key: None,
                path: root.path.clone(),
            })
        );
        assert!(!archived(&database, &root.path)?);
        let first_events = events.try_iter().collect::<Vec<_>>();
        assert!(first_events.iter().any(|event| matches!(
            event,
            RuntimeEvent::SessionsFailed { message, .. } if message.contains("gated close failed")
        )));
        assert!(first_events.iter().all(|event| !matches!(
            event,
            RuntimeEvent::SessionStatus { status, .. } if *status == RunStatus::Stopped
        )));
        assert_eq!(factory.aborts.load(Ordering::SeqCst), 1);
        assert_eq!(factory.closes.load(Ordering::SeqCst), 1);
        assert_eq!(factory.drops.load(Ordering::SeqCst), 1);
        Ok(())
    })
}

#[test]
fn supervisor_does_not_archive_or_report_stopped_when_actor_close_fails() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let root = summary(temp.path(), "root", None);
    let mut state = StateStore::open_at(&database)?;
    state.replace_sessions(std::slice::from_ref(&root))?;
    let pool = lifecycle_pool(temp.path(), Arc::new(LifecycleFactory::default()))?;
    let (mut supervisor, events) = supervisor_for_family(state, vec![root.clone()]);
    let key = format!("session:{}", root.path.display());
    let (commands, _command_rx) = mpsc::channel();
    let (event_tx, actor_events) = mpsc::channel();
    let rename_key = root.catalog_key();
    let join = thread::spawn(move || {
        event_tx
            .send(RuntimeEvent::SessionRenameResult {
                key: rename_key,
                sequence: 7,
                result: Err("interrupted".to_owned()),
            })
            .unwrap();
        Err("actor transport close failed".to_owned())
    });
    supervisor
        .actor_paths
        .insert(root.path.clone(), root.harness, key.clone());
    supervisor.actors.insert(
        key,
        SessionRuntimeHandle {
            commands,
            signals: mpsc::channel().0,
            events: actor_events,
            thread: join.thread().clone(),
            join,
        },
    );

    farcaster_mcp_server::with_test_worker_pool(pool, || {
        assert!(
            supervisor.handle_session_family_command(&RuntimeCommand::StopSessionFamily {
                key: None,
                path: root.path.clone(),
            })
        );
        assert!(!archived(&database, &root.path)?);
        let first_events = events.try_iter().collect::<Vec<_>>();
        assert!(first_events.iter().any(|event| matches!(
            event,
            RuntimeEvent::SessionRenameResult { key, sequence: 7, result: Err(_) }
                if *key == root.catalog_key()
        )));
        assert!(first_events.iter().any(|event| matches!(
            event,
            RuntimeEvent::SessionsFailed { message, .. }
                if message.contains("actor transport close failed")
        )));
        assert!(first_events.iter().all(|event| !matches!(
            event,
            RuntimeEvent::SessionStatus { status, .. } if *status == RunStatus::Stopped
        )));
        assert!(
            supervisor.handle_session_family_command(&RuntimeCommand::StopSessionFamily {
                key: None,
                path: root.path.clone(),
            })
        );
        assert!(!archived(&database, &root.path)?);
        let retry_events = events.try_iter().collect::<Vec<_>>();
        assert!(retry_events.iter().any(|event| matches!(
            event,
            RuntimeEvent::SessionsFailed { message, .. }
                if message.contains("actor transport close failed")
        )));
        assert!(retry_events.iter().all(|event| !matches!(
            event,
            RuntimeEvent::SessionStatus { status, .. } if *status == RunStatus::Stopped
        )));
        Ok(())
    })
}

#[test]
fn stale_catalog_identity_cannot_authorize_archive_after_bindings_already_merged()
-> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut state = StateStore::open_at(&database)?;
    state.replace_sessions(&[summary(temp.path(), "root", None)])?;
    let old = state.cached_sessions("")?.remove(0);
    let mut draft = crate::sessions::DraftSession::with_id(
        Some(Backend::Pi),
        "draft".into(),
        temp.path().into(),
    );
    draft.submitted = true;
    draft.app_session_id = state.allocate_app_session_id(&draft)?;
    draft.session_path = Some(old.path.clone());
    state.allocate_app_session_id(&draft)?;
    let current = state.cached_sessions("")?.remove(0);
    assert_ne!(old.key(), current.key());
    let factory = Arc::new(LifecycleFactory::default());
    let pool = lifecycle_pool(temp.path(), factory.clone())?;
    let parent = start_worker(&pool, temp.path(), "family-child", &old.path)?;
    parent.bind_execution_for_test(crate::agents::ExecutionBinding {
        session_record: current.app_session_id,
        turn_id: "after-merge".into(),
        prompt_id: None,
    });
    let (mut supervisor, _) = supervisor_for_family(state, vec![old.clone()]);
    attach_catalog(&mut supervisor, &database);
    farcaster_mcp_server::with_test_worker_pool(pool.clone(), || {
        let error = supervisor
            .stop_session_family_work(&old.path, None, true)
            .unwrap_err();
        assert!(error.contains("identity changed"), "{error}");
        assert!(!archived(&database, &old.path)?);
        assert_eq!(factory.aborts.load(Ordering::SeqCst), 0);
        assert_eq!(pool.snapshots()?[0].status, WorkerStatus::Running);
        supervisor.catalog_sessions = vec![current].into();
        supervisor.stop_session_family_work(&old.path, None, true)?;
        receive_archive_result(&mut supervisor)?;
        assert_eq!(pool.snapshots()?[0].status, WorkerStatus::Stopped);
        assert!(archived(&database, &old.path)?);
        Ok(())
    })
}

#[test]
fn merge_during_stop_releases_original_fence_before_retry() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("state.sqlite3");
    let mut state = StateStore::open_at(&database)?;
    state.replace_sessions(&[summary(temp.path(), "root", None)])?;
    let old = state.cached_sessions("")?.remove(0);
    let factory = Arc::new(LifecycleFactory::default());
    let pool = lifecycle_pool(temp.path(), factory.clone())?;
    let release_close_gate = CloseGateGuard::block(&factory);
    let parent = start_worker(&pool, temp.path(), "family-child", &old.path)?;
    parent.bind_execution_for_test(crate::agents::ExecutionBinding {
        session_record: old.app_session_id,
        turn_id: "before-merge".into(),
        prompt_id: None,
    });
    let (mut supervisor, _) = supervisor_for_family(state, vec![old.clone()]);
    let store = supervisor.catalog_state.as_ref().unwrap().clone();
    farcaster_mcp_server::with_test_worker_pool(pool.clone(), || {
        let _release_close_gate = release_close_gate;
        let path = old.path.clone();
        let stop = thread::spawn(move || {
            let result = supervisor.stop_session_family_work(&path, None, true);
            (supervisor, result)
        });
        wait_for(&factory.closes, 1);
        let current = store.with(|state| {
            let mut draft = crate::sessions::DraftSession::with_id(
                Some(Backend::Pi),
                "draft".into(),
                temp.path().into(),
            );
            draft.submitted = true;
            draft.app_session_id = state.allocate_app_session_id(&draft)?;
            draft.session_path = Some(old.path.clone());
            state.allocate_app_session_id(&draft)?;
            Ok(state.cached_sessions("")?.remove(0))
        })?;
        assert_ne!(old.key(), current.key());
        parent.bind_execution_for_test(crate::agents::ExecutionBinding {
            session_record: current.app_session_id,
            turn_id: "after-merge".into(),
            prompt_id: None,
        });
        *factory.close_gate.0.lock().map_err(|_| "close gate")? = false;
        factory.close_gate.1.notify_all();
        let (mut supervisor, result) = stop.join().map_err(|_| "stop panicked")?;
        assert!(result.unwrap_err().contains("identity changed"));
        assert!(!archived(&database, &old.path)?);
        supervisor.catalog_sessions = vec![current].into();
        supervisor.stop_session_family_work(&old.path, None, false)?;
        let context = crate::agents::CallerRegistry::shared().resolve(parent.token())?;
        let child = pool.start(StartWorker {
            project: temp.path().into(),
            name: "after-retry".into(),
            prompt: "stay alive".into(),
            backend: Backend::Pi,
            parent_session: context.session,
            parent_worker_id: Some(context.worker_id),
            context: WorkerContext::Fresh,
            provider: None,
            model: None,
            effort: None,
            access_mode: HarnessAccessMode::Auto,
        })?;
        assert_eq!(child.status, WorkerStatus::Running);
        Ok(())
    })
}

#[test]
fn known_pool_status_reaches_the_ui_without_reading_the_session_store() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database = project.path().join("state.sqlite3");
    let root = summary(project.path(), "root", None);
    let child = summary(project.path(), "child", Some("root")).with_app_session_id(2);
    let snapshot = crate::agents::WorkerSnapshot {
        id: "worker".into(),
        backend: child.harness,
        project: child.project.clone(),
        session_key: Some(child.key()),
        session_locator: Some(child.id.clone()),
        status: WorkerStatus::NeedsInput,
        output: None,
        error: None,
        pending_input: None,
    };
    let workers = Arc::new(Mutex::new((0, vec![snapshot], false)));
    let (mut owner, actor_events) =
        crate::runtime::tests::owner_without_process(project.path().into());
    owner.host = crate::test_support::host_with_idle_metrics(workers.clone()).0;
    assert!(owner.state.is_none());
    let (mut supervisor, ui_events) =
        supervisor_for_family(StateStore::open_at(&database)?, vec![root, child.clone()]);
    for (status, expected) in [
        (
            WorkerStatus::NeedsInput,
            crate::agent_activity::AgentLifecycle::NeedsInput,
        ),
        (
            WorkerStatus::Running,
            crate::agent_activity::AgentLifecycle::Working,
        ),
        (
            WorkerStatus::Failed,
            crate::agent_activity::AgentLifecycle::Completed(
                crate::agent_activity::AgentOutcome::Failed,
            ),
        ),
    ] {
        workers.lock().unwrap().1[0].status = status;
        owner.apply_command(RuntimeCommand::RefreshWorkerStatus("worker".into()));
        let next = actor_events.try_recv().map_err(|error| error.to_string())?;
        supervisor.handle_actor_event(supervisor.catalog_key.clone(), next);
        assert!(
            matches!(ui_events.try_recv(), Ok(RuntimeEvent::AgentActivityUpdated { key, activity })
            if key == child.activity_key() && activity.session_path == child.path && activity.lifecycle == expected)
        );
        assert!(ui_events.try_recv().is_err());
    }
    owner.state = Some(StateStore::open_at(&database)?.into());
    workers.lock().unwrap().1[0].status = WorkerStatus::Idle;
    owner.apply_command(RuntimeCommand::RefreshWorkerStatus("worker".into()));
    assert!(matches!(
        actor_events.try_recv(),
        Ok(RuntimeEvent::Sessions { .. })
    ));
    Ok(())
}

#[test]
fn confirmed_unbound_draft_stops_its_actor_before_archive() -> Result<(), String> {
    for fail in [false, true] {
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let database = temp.path().join("state.sqlite3");
        let mut state = StateStore::open_at(&database)?;
        let mut draft = sessions::DraftSession::with_id(
            Some(Backend::Pi),
            "unbound".into(),
            temp.path().into(),
        );
        draft.submitted = true;
        let id = state.save_draft_with_identity(draft.clone())?;
        let pool = lifecycle_pool(temp.path(), Arc::new(LifecycleFactory::default()))?;
        let (mut supervisor, events) =
            supervisor_for_family(state, vec![summary(temp.path(), "unrelated", None)]);
        attach_catalog(&mut supervisor, &database);
        let (commands, rx) = mpsc::channel();
        let join = thread::spawn(move || {
            assert!(matches!(
                rx.recv_timeout(Duration::from_secs(5)),
                Ok(RuntimeCommand::Shutdown)
            ));
            if fail {
                Err("draft close failed".into())
            } else {
                Ok(())
            }
        });
        let actor = sessions::draft_target(&draft.id);
        supervisor.actors.insert(
            actor.clone(),
            SessionRuntimeHandle {
                commands,
                signals: mpsc::channel().0,
                events: mpsc::channel().1,
                thread: join.thread().clone(),
                join,
            },
        );
        let command = RuntimeCommand::StopAndArchiveDraft {
            draft: draft.id.clone(),
            identity: DraftArchiveIdentity::Saved(id),
        };
        farcaster_mcp_server::with_test_worker_pool(pool, || -> Result<(), String> {
            assert!(supervisor.handle_session_family_command(&command));
            assert!(!supervisor.actors.contains_key(&actor));
            if fail {
                for retry in [false, true] {
                    if retry {
                        assert!(supervisor.handle_session_family_command(&command));
                    }
                    let result = events.try_iter().collect::<Vec<_>>();
                    assert!(result.iter().any(|event| matches!(event, RuntimeEvent::SessionsFailed {message,..} if message.contains("draft close failed"))));
                    assert!(!result.iter().any(|event| matches!(
                        event,
                        RuntimeEvent::SessionStatus {
                            status: RunStatus::Stopped,
                            ..
                        }
                    )));
                }
            } else {
                receive_archive_result(&mut supervisor)?;
                assert!(events.try_iter().any(|event| matches!(event, RuntimeEvent::SessionStatus {target,status:RunStatus::Stopped,..} if target == actor)));
            }
            let saved = StateStore::open_at(&database)?
                .load_drafts()?
                .into_iter()
                .find(|row| row.id == draft.id)
                .unwrap();
            assert_eq!(saved.archived, !fail);
            Ok(())
        })?;
    }
    Ok(())
}
