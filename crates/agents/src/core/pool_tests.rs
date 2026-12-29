use crate::Backend;
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex, mpsc},
    time::{Duration, Instant},
};

use super::*;
use crate::contract::{StartWorker, WorkerContext, WorkerInputResponse, WorkerStatus};
use crate::{WorkerEvent, WorkerLaunch, WorkerSendMode, WorkerSession, WorkerSessionFactory};

#[derive(Default)]
struct FakeFactory {
    slots: Mutex<Vec<super::WorkerSlot>>,
    sends: Mutex<Vec<Arc<Mutex<Vec<WorkerSendMode>>>>>,
    events: Mutex<Vec<mpsc::Sender<WorkerEvent>>>,
    responses: Arc<Mutex<Vec<WorkerInputResponse>>>,
    question_responses: Arc<Mutex<Vec<crate::QuestionResponse>>>,
    peer_messages: Arc<Mutex<Vec<crate::PeerMessage>>>,
    aborts: Arc<std::sync::atomic::AtomicUsize>,
    closes: Arc<std::sync::atomic::AtomicUsize>,
    drops: Arc<std::sync::atomic::AtomicUsize>,
    launches: Mutex<Vec<WorkerLaunch>>,
    fail_close: Arc<std::sync::atomic::AtomicBool>,
    fail_send: Arc<std::sync::atomic::AtomicBool>,
    fail_send_on: Arc<std::sync::atomic::AtomicUsize>,
    send_count: Arc<std::sync::atomic::AtomicUsize>,
    fail_new_session_close: Arc<std::sync::atomic::AtomicBool>,
    close_gate: Arc<(Mutex<bool>, Condvar)>,
    creates: Arc<std::sync::atomic::AtomicUsize>,
    create_gate: Arc<(Mutex<bool>, Condvar)>,
}

struct FakeSession {
    events: mpsc::Receiver<WorkerEvent>,
    sent: Arc<Mutex<Vec<WorkerSendMode>>>,
    responses: Arc<Mutex<Vec<WorkerInputResponse>>>,
    question_responses: Arc<Mutex<Vec<crate::QuestionResponse>>>,
    peer_messages: Arc<Mutex<Vec<crate::PeerMessage>>>,
    aborts: Arc<std::sync::atomic::AtomicUsize>,
    closes: Arc<std::sync::atomic::AtomicUsize>,
    drops: Arc<std::sync::atomic::AtomicUsize>,
    identity: Option<crate::CallerIdentity>,
    fail_close: Arc<std::sync::atomic::AtomicBool>,
    fail_send: Arc<std::sync::atomic::AtomicBool>,
    fail_send_on: Arc<std::sync::atomic::AtomicUsize>,
    send_count: Arc<std::sync::atomic::AtomicUsize>,
    fail_created_session_close: bool,
    close_gate: Arc<(Mutex<bool>, Condvar)>,
}

impl WorkerSessionFactory for FakeFactory {
    fn create(&self, launch: WorkerLaunch) -> Result<Box<dyn WorkerSession>, String> {
        self.creates
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (gate, changed) = &*self.create_gate;
        let mut blocked = gate.lock().map_err(|_| "create gate")?;
        while *blocked {
            blocked = changed.wait(blocked).map_err(|_| "create gate")?;
        }
        self.launches
            .lock()
            .map_err(|_| "fake launches unavailable")?
            .push(launch.clone());
        if let Some(slot) = launch.slot.clone() {
            self.slots
                .lock()
                .map_err(|_| "fake slots unavailable")?
                .push(slot);
        }
        let (events, receiver) = mpsc::channel();
        let sent = Arc::new(Mutex::new(Vec::new()));
        self.sends
            .lock()
            .map_err(|_| "fake sessions unavailable".to_owned())?
            .push(sent.clone());
        self.events
            .lock()
            .map_err(|_| "fake events unavailable".to_owned())?
            .push(events);
        let identity = launch
            .parent_worker_id
            .clone()
            .map(|parent_id| {
                CallerRegistry::shared().issue_as_with_access(
                    &launch.project,
                    CallerProfile {
                        backend: Backend::Pi,
                        provider: None,
                        model: None,
                        effort: None,
                    },
                    None,
                    launch.worker_id.clone(),
                    launch.worker_name.clone(),
                    Some(parent_id),
                    launch.access_mode,
                )
            })
            .transpose()?
            .map(|caller| caller.with_slot(launch.slot));
        if let (
            Some(identity),
            WorkerContext::Session { session_locator } | WorkerContext::Resume { session_locator },
        ) = (&identity, &launch.context)
        {
            identity.bind(session_locator.clone());
        }
        Ok(Box::new(FakeSession {
            events: receiver,
            sent,
            responses: self.responses.clone(),
            question_responses: self.question_responses.clone(),
            peer_messages: self.peer_messages.clone(),
            aborts: self.aborts.clone(),
            closes: self.closes.clone(),
            drops: self.drops.clone(),
            identity,
            fail_close: self.fail_close.clone(),
            fail_send: self.fail_send.clone(),
            fail_send_on: self.fail_send_on.clone(),
            send_count: self.send_count.clone(),
            fail_created_session_close: self
                .fail_new_session_close
                .load(std::sync::atomic::Ordering::SeqCst),
            close_gate: self.close_gate.clone(),
        }))
    }
}

impl WorkerSession for FakeSession {
    fn send(&mut self, _message: String, mode: WorkerSendMode) -> Result<(), String> {
        let send_number = self
            .send_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if self.fail_send.load(std::sync::atomic::Ordering::SeqCst)
            || self.fail_send_on.load(std::sync::atomic::Ordering::SeqCst) == send_number
        {
            return Err("send failed".into());
        }
        self.sent
            .lock()
            .map_err(|_| "fake sends unavailable".to_owned())?
            .push(mode);
        Ok(())
    }

    fn respond(&mut self, response: WorkerInputResponse) -> Result<(), String> {
        self.responses
            .lock()
            .map_err(|_| "responses")?
            .push(response);
        Ok(())
    }

    fn respond_questions(&mut self, response: crate::QuestionResponse) -> Result<(), String> {
        self.question_responses
            .lock()
            .map_err(|_| "question responses")?
            .push(response);
        Ok(())
    }

    fn abort(&mut self) -> Result<(), String> {
        self.aborts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    fn poll(&mut self) -> Option<WorkerEvent> {
        if let Some(message) = self
            .identity
            .as_ref()
            .and_then(|identity| identity.try_recv())
        {
            self.peer_messages
                .lock()
                .expect("peer messages")
                .push(message);
        }
        let event = self.events.try_recv().ok()?;
        if let (Some(identity), WorkerEvent::SessionChanged { locator }) = (&self.identity, &event)
        {
            identity.bind(locator.clone());
        }
        Some(event)
    }

    fn close(&mut self) -> Result<(), String> {
        self.closes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (gate, changed) = &*self.close_gate;
        let mut blocked = gate.lock().map_err(|_| "close gate")?;
        changed.notify_all();
        while *blocked {
            blocked = changed.wait(blocked).map_err(|_| "close gate")?;
        }
        if self.fail_created_session_close
            || self.fail_close.load(std::sync::atomic::Ordering::SeqCst)
        {
            Err("close failed".into())
        } else {
            Ok(())
        }
    }
}

impl Drop for FakeSession {
    fn drop(&mut self) {
        self.drops.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

fn pool(
    factory: Arc<FakeFactory>,
    project: &std::path::Path,
    maximum: usize,
) -> Result<(WorkerPool, async_channel::Receiver<crate::WorkerPoolUpdate>), String> {
    let factory: Arc<dyn WorkerSessionFactory> = factory;
    let pool = WorkerPool::new(
        BTreeMap::from([(Backend::Pi, factory)]),
        Backend::Pi,
        project.to_owned(),
        maximum,
    )?;
    let receiver = pool.updates();
    Ok((pool, receiver))
}

fn request(project: &std::path::Path) -> StartWorker {
    StartWorker {
        project: project.to_owned(),
        name: "implementation".into(),
        prompt: "work".into(),
        backend: Backend::Pi,
        parent_session: "backend://parent".into(),
        parent_worker_id: None,
        context: WorkerContext::Fresh,
        provider: None,
        model: None,
        effort: None,
        access_mode: crate::HarnessAccessMode::Auto,
    }
}

fn assignment() -> super::WorkerAssignment {
    super::WorkerAssignment {
        profile: "test-profile".into(),
        harness_profile_id: None,
        execution: super::WorkerExecution {
            harness: Backend::Pi,
            provider: "test-provider".into(),
            model: "test-model".into(),
            effort: None,
            service_tier: None,
        },
    }
}

#[test]
fn starts_with_an_initial_prompt_and_enforces_capacity() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;

    let started = pool.start(request(project.path()))?;
    assert_eq!(started.backend, Backend::Pi);
    assert_eq!(
        factory.sends.lock().map_err(|_| "fake sends unavailable")?[0]
            .lock()
            .map_err(|_| "fake sends unavailable")?
            .as_slice(),
        [WorkerSendMode::Prompt]
    );
    assert!(pool.start(request(project.path())).is_err());
    Ok(())
}

#[test]
fn pending_workers_do_not_block_new_starts() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;
    let parent = canonical_parent(project.path(), None);
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_session = context.session;
    child.parent_worker_id = Some(context.worker_id);
    let (gate, changed) = &*factory.create_gate;
    *gate.lock().map_err(|_| "create gate")? = true;
    let pending_attempts = (0..2)
        .map(|index| {
            child.name = format!("child-{index}");
            pool.queue_assigned(
                child.clone(),
                assignment(),
                crate::PeerMessage {
                    from: "parent".into(),
                    message: "initial".into(),
                },
            )
        })
        .collect::<Vec<_>>();
    *gate.lock().map_err(|_| "create gate")? = false;
    changed.notify_all();

    for attempt in pending_attempts {
        let (_, created, pending) = attempt?;
        assert!(created && pending);
    }
    let snapshots = pool.snapshots()?;
    assert_eq!(snapshots.len(), 2);
    for snapshot in &snapshots {
        wait_for_worker_status(&pool, &snapshot.id, WorkerStatus::Running)?;
    }
    Ok(())
}

#[test]
fn future_launches_use_current_proxy_and_requested_access_mode() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 2)?;
    let proxy = "http://127.0.0.1:8118";
    pool.set_app_proxy(Some(proxy.into()))?;
    let mut first = request(project.path());
    first.access_mode = crate::HarnessAccessMode::Sandboxed;
    pool.start(first)?;

    pool.set_app_proxy(None)?;
    let mut second = request(project.path());
    second.name = "after-clear".into();
    second.access_mode = crate::HarnessAccessMode::Full;
    pool.start(second)?;

    let launches = factory.launches.lock().map_err(|_| "launches")?;
    assert_eq!(launches[0].app_proxy.as_deref(), Some(proxy));
    assert_eq!(launches[0].access_mode, crate::HarnessAccessMode::Sandboxed);
    assert_eq!(launches[1].app_proxy, None);
    assert_eq!(launches[1].access_mode, crate::HarnessAccessMode::Full);
    Ok(())
}

#[test]
fn projects_from_later_calling_sessions_can_be_allowed() -> Result<(), String> {
    let startup_project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let later_project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory, startup_project.path(), 1)?;

    assert!(pool.start(request(later_project.path())).is_err());
    pool.allow_project(later_project.path())?;
    assert_eq!(
        pool.start(request(later_project.path()))?.project,
        later_project
            .path()
            .canonicalize()
            .map_err(|error| error.to_string())?
    );
    Ok(())
}

#[test]
fn running_child_deduplication_requires_caller_registry_handoff() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 2)?;
    let parent = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("backend://parent");
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut first = request(project.path());
    first.parent_worker_id = Some(context.worker_id.clone());
    pool.start_assigned(first, Some(assignment()))?;

    let mut duplicate = request(project.path());
    duplicate.parent_worker_id = Some(context.worker_id);
    let (_, created, pending) = pool.queue_assigned(
        duplicate,
        assignment(),
        crate::PeerMessage {
            from: context.worker_name,
            message: "handoff".into(),
        },
    )?;

    assert!(!created);
    assert!(
        !pending,
        "running children must route through CallerRegistry"
    );
    assert_eq!(
        factory.sends.lock().map_err(|_| "sends")?[0]
            .lock()
            .map_err(|_| "send modes")?
            .as_slice(),
        &[WorkerSendMode::Prompt],
        "the provisioning queue must not retain a message after the child is running"
    );
    Ok(())
}

#[test]
fn restricted_parent_cannot_queue_to_a_pending_full_child() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (create_gate, create_changed) = &*factory.create_gate;
    *create_gate.lock().map_err(|_| "create gate")? = true;
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;
    let profile = CallerProfile {
        backend: Backend::Pi,
        provider: None,
        model: None,
        effort: None,
    };
    let full_parent = CallerRegistry::shared().issue_with_access(
        project.path(),
        profile.clone(),
        None,
        crate::HarnessAccessMode::Full,
    );
    full_parent.bind_with_locator("backend://parent", Some("/catalog/parent".into()));
    let full_context = CallerRegistry::shared().resolve(full_parent.token())?;
    let mut full = request(project.path());
    full.access_mode = crate::HarnessAccessMode::Full;
    full.parent_worker_id = Some(full_context.worker_id);
    pool.queue_assigned(
        full,
        assignment(),
        crate::PeerMessage {
            from: "parent".into(),
            message: "initial".into(),
        },
    )?;
    drop(full_parent);
    let restricted_parent = CallerRegistry::shared().issue_with_access(
        project.path(),
        profile,
        None,
        crate::HarnessAccessMode::Sandboxed,
    );
    restricted_parent.bind_with_locator("backend://parent", Some("/catalog/parent".into()));
    let context = CallerRegistry::shared().resolve(restricted_parent.token())?;

    let error = pool
        .queue_pending_child(&context, "implementation", "blocked".into(), None)
        .expect_err("restricted parent must not queue to a Full child");
    assert!(error.contains("restricted parent cannot reuse"), "{error}");

    drop(pool.fence_family(&context)?);
    let error = pool
        .queue_pending_child(&context, "implementation", "after stop".into(), None)
        .expect_err("family fence must reject pending sends");
    assert!(error.contains("family is stopping"), "{error}");

    *create_gate.lock().map_err(|_| "create gate")? = false;
    create_changed.notify_all();
    Ok(())
}

#[test]
fn setup_failure_reports_every_acknowledged_undelivered_message() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    factory
        .fail_send_on
        .store(2, std::sync::atomic::Ordering::SeqCst);
    let (create_gate, create_changed) = &*factory.create_gate;
    *create_gate.lock().map_err(|_| "create gate")? = true;
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;
    let parent = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("backend://delivery-parent");
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_session = context.session.clone();
    child.parent_worker_id = Some(context.worker_id.clone());
    let (_, _, pending) = pool.queue_assigned(
        child,
        assignment(),
        crate::PeerMessage {
            from: context.worker_name.clone(),
            message: "initial".into(),
        },
    )?;
    assert!(pending);
    pool.queue_pending_child(&context, "implementation", "queued one".into(), None)?;
    pool.queue_pending_child(&context, "implementation", "queued two".into(), None)?;

    *create_gate.lock().map_err(|_| "create gate")? = false;
    create_changed.notify_all();
    let id = pool
        .snapshots()?
        .into_iter()
        .next()
        .ok_or("pending child missing")?
        .id;
    wait_for_worker_status(&pool, &id, WorkerStatus::Failed)?;
    let failed = pool
        .snapshots()?
        .into_iter()
        .find(|snapshot| snapshot.id == id)
        .ok_or("failed child missing")?;
    let error = failed.error.ok_or("failure error missing")?;
    assert!(
        error.contains("2 acknowledged queued message(s)"),
        "{error}"
    );
    Ok(())
}

#[test]
fn child_settlement_sends_one_final_message_per_turn() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let parent = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("pi-parent");
    let parent_id = CallerRegistry::shared().resolve(parent.token())?.worker_id;
    let mut child_request = request(project.path());
    child_request.parent_worker_id = Some(parent_id);
    let child = pool.start(child_request)?;
    assert_eq!(wait_for_update(&updates)?, crate::WorkerPoolUpdate::Catalog);
    let events = factory.events.lock().map_err(|_| "events")?[0].clone();
    for (starts_turn, output, delivers) in [
        (false, "done", true),
        (false, "done", false),
        (true, "done", true),
        (true, "  ", false),
    ] {
        if starts_turn {
            events
                .send(WorkerEvent::Started)
                .map_err(|_| "start turn")?;
            assert_eq!(
                wait_for_update(&updates)?,
                crate::WorkerPoolUpdate::Status(child.id.clone())
            );
        }
        events
            .send(WorkerEvent::Settled {
                output: output.into(),
            })
            .map_err(|_| "finish turn")?;
        assert_eq!(
            wait_for_update(&updates)?,
            crate::WorkerPoolUpdate::Status(child.id.clone())
        );
        if delivers {
            let report = parent.try_recv().ok_or("missing final message")?;
            assert_eq!(report.from, "implementation");
            assert_eq!(report.message, output);
        }
        assert!(parent.try_recv().is_none(), "unexpected parent message");
    }
    Ok(())
}

#[test]
fn worker_parent_reports_and_inputs_follow_a_replacement_parent_process() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let registry = CallerRegistry::shared();
    let parent = registry.issue(
        project.path(),
        CallerProfile {
            backend: Backend::Codex,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("/sessions/stable-parent.jsonl");
    let original = registry.resolve(parent.token())?;
    let mut child_request = request(project.path());
    child_request.parent_session = original.session.clone();
    child_request.parent_worker_id = Some(original.worker_id);
    pool.start(child_request)?;
    wait_for_update(&updates)?;
    drop(parent);

    let replacement = registry.issue(
        project.path(),
        CallerProfile {
            backend: Backend::Codex,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    replacement.bind("/sessions/stable-parent.jsonl");
    let events = factory.events.lock().map_err(|_| "events")?[0].clone();
    events
        .send(WorkerEvent::Settled {
            output: "finished after restart".into(),
        })
        .map_err(|_| "settle")?;
    wait_for_update(&updates)?;
    assert_eq!(
        replacement
            .try_recv()
            .ok_or("replacement missed report")?
            .message,
        "finished after restart"
    );

    events.send(WorkerEvent::Started).map_err(|_| "start")?;
    wait_for_update(&updates)?;
    events
        .send(WorkerEvent::NeedsInput(crate::WorkerInput {
            id: "approval".into(),
            prompt: "Proceed?".into(),
            options: vec!["Yes".into(), "No".into()],
            secret: false,
        }))
        .map_err(|_| "input")?;
    wait_for_update(&updates)?;
    let inputs = registry.take_child_inputs(
        project.path(),
        Backend::Codex,
        "/sessions/stable-parent.jsonl",
    );
    assert_eq!(inputs.len(), 1);
    assert!(
        registry
            .take_child_inputs(
                project.path(),
                Backend::Codex,
                "/sessions/stable-parent.jsonl"
            )
            .is_empty(),
        "the replacement parent must not receive the same input twice"
    );
    assert!(
        registry
            .take_child_inputs(project.path(), Backend::Pi, "/sessions/stable-parent.jsonl")
            .is_empty()
    );
    registry.respond_to_child_input(WorkerInputResponse {
        id: inputs[0].id.clone(),
        value: Some("Yes".into()),
        cancel: false,
    })?;
    wait_for_update(&updates)?;
    assert_eq!(
        *factory.responses.lock().map_err(|_| "responses")?,
        vec![WorkerInputResponse {
            id: "approval".into(),
            value: Some("Yes".into()),
            cancel: false,
        }],
        "the replacement parent's answer must reach the child once with its backend id"
    );
    assert!(
        replacement.try_recv().is_none(),
        "unexpected duplicate report"
    );
    Ok(())
}

fn wait_for_update(
    receiver: &async_channel::Receiver<crate::WorkerPoolUpdate>,
) -> Result<crate::WorkerPoolUpdate, String> {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        match receiver.try_recv() {
            Ok(update) => return Ok(update),
            Err(async_channel::TryRecvError::Empty) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(format!("worker update was not delivered: {error}")),
        }
    }
}

fn settle_worker(
    pool: &WorkerPool,
    factory: &FakeFactory,
    index: usize,
    id: &str,
) -> Result<(), String> {
    factory.events.lock().map_err(|_| "events")?[index]
        .send(WorkerEvent::Settled {
            output: "done".into(),
        })
        .map_err(|_| "settle")?;
    wait_for_worker_status(pool, id, WorkerStatus::Idle)
}

#[test]
fn completed_workers_release_capacity_and_reactivation_waits_for_a_slot() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let first_started = pool.start(request(project.path()))?;
    wait_for_update(&updates)?;
    let first = factory.slots.lock().map_err(|_| "slots")?[0].clone();
    settle_worker(&pool, &factory, 0, &first_started.id)?;

    let second_started = pool.start(request(project.path()))?;
    wait_for_update(&updates)?;
    let second = factory.slots.lock().map_err(|_| "slots")?[1].clone();
    assert_eq!(factory.drops.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(
        !first.try_activate(),
        "reactivation cannot bypass a running worker"
    );
    settle_worker(&pool, &factory, 1, &second_started.id)?;
    assert!(second.try_activate());
    assert!(pool.start(request(project.path())).is_err());
    second.release();
    assert!(pool.start(request(project.path())).is_ok());
    Ok(())
}

#[test]
fn an_idle_worker_reactivated_by_peer_input_is_not_retired() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let started = pool.start(request(project.path()))?;
    wait_for_update(&updates)?;
    let slot = factory.slots.lock().map_err(|_| "slots")?[0].clone();
    settle_worker(&pool, &factory, 0, &started.id)?;
    assert!(slot.try_activate(), "peer input reserves the worker slot");

    let mut second = request(project.path());
    second.name = "second".into();
    assert!(pool.start(second.clone()).is_err());
    assert_eq!(factory.drops.load(std::sync::atomic::Ordering::SeqCst), 0);

    slot.release();
    assert!(pool.start(second).is_ok());
    assert_eq!(factory.drops.load(std::sync::atomic::Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn failure_releases_capacity_and_notifies_parent_without_a_child_registration() -> Result<(), String>
{
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let parent = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("failure-parent");
    let mut child_request = request(project.path());
    child_request.parent_worker_id =
        Some(CallerRegistry::shared().resolve(parent.token())?.worker_id);
    pool.start(child_request)?;
    wait_for_update(&updates)?;
    factory.events.lock().map_err(|_| "events")?[0]
        .send(WorkerEvent::Failed("connection lost".into()))
        .map_err(|_| "send event")?;
    wait_for_update(&updates)?;
    let report = parent.try_recv().ok_or("missing failure report")?;
    assert_eq!(report.from, "implementation");
    assert_eq!(report.message, "Worker failed: connection lost");
    assert!(parent.try_recv().is_none());
    assert!(pool.start(request(project.path())).is_ok());
    Ok(())
}

#[test]
fn questions_keep_workers_running_or_waiting_until_resolved() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let id = pool.start(request(project.path()))?.id;
    wait_for_update(&updates)?;
    let events = factory.events.lock().map_err(|_| "events")?[0].clone();
    for (request_id, blocking, expected) in [
        ("async", false, WorkerStatus::Running),
        ("blocking", true, WorkerStatus::NeedsInput),
    ] {
        events
            .send(WorkerEvent::QuestionsRequested(crate::QuestionRequest {
                id: request_id.into(),
                blocking,
                questions: vec![],
            }))
            .map_err(|_| "send question")?;
        wait_for_update(&updates)?;
        wait_for_worker_status(&pool, &id, expected)?;
    }
    events
        .send(WorkerEvent::InputResolved {
            id: "blocking".into(),
        })
        .map_err(|_| "resolve")?;
    wait_for_worker_status(&pool, &id, WorkerStatus::Running)?;
    events
        .send(WorkerEvent::Settled {
            output: "Main turn done".into(),
        })
        .map_err(|_| "settled")?;
    wait_for_worker_status(&pool, &id, WorkerStatus::NeedsInput)?;
    let second = pool.start(request(project.path()))?;
    assert_eq!(
        factory.closes.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "starting another worker must preserve the unanswered async question"
    );
    events.send(WorkerEvent::Started).map_err(|_| "started")?;
    wait_for_worker_status(&pool, &id, WorkerStatus::Running)?;
    events
        .send(WorkerEvent::InputResolved { id: "async".into() })
        .map_err(|_| "resolve")?;
    wait_for_worker_status(&pool, &id, WorkerStatus::Running)?;
    events
        .send(WorkerEvent::Settled {
            output: String::new(),
        })
        .map_err(|_| "settled")?;
    wait_for_worker_status(&pool, &id, WorkerStatus::Idle)?;
    factory.events.lock().map_err(|_| "events")?[1]
        .send(WorkerEvent::Settled {
            output: String::new(),
        })
        .map_err(|_| "settled")?;
    wait_for_worker_status(&pool, &second.id, WorkerStatus::Idle)?;
    pool.start(request(project.path()))?;
    assert_eq!(
        factory.closes.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "resolved questions must not prevent later idle retirement"
    );
    Ok(())
}

#[test]
fn child_questions_use_parent_messages_and_leave_no_user_dialog() -> Result<(), String> {
    for blocking in [false, true] {
        let project = tempfile::tempdir().map_err(|error| error.to_string())?;
        let factory = Arc::new(FakeFactory::default());
        let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
        let registry = CallerRegistry::shared();
        let parent = registry.issue(
            project.path(),
            CallerProfile {
                backend: Backend::Pi,
                provider: None,
                model: None,
                effort: None,
            },
            None,
        );
        parent.bind("question-parent");
        let context = registry.resolve(parent.token())?;
        let mut child = request(project.path());
        child.parent_worker_id = Some(context.worker_id);
        let id = pool.start(child)?.id;
        wait_for_update(&updates)?;
        let events = factory.events.lock().map_err(|_| "events")?[0].clone();
        events
            .send(WorkerEvent::QuestionsRequested(crate::QuestionRequest {
                id: "native-question-request".into(),
                blocking,
                questions: vec![
                    crate::Question {
                        id: "choice".into(),
                        header: "Search".into(),
                        prompt: "Include archived conversations?".into(),
                        options: vec![crate::QuestionOption {
                            label: "Exclude".into(),
                            description: "Only search active conversations".into(),
                        }],
                        allow_free_text: false,
                        secret: false,
                    },
                    crate::Question {
                        id: "scope".into(),
                        header: "Search scope".into(),
                        prompt: "Which conversations?".into(),
                        options: vec![crate::QuestionOption {
                            label: "All".into(),
                            description: String::new(),
                        }],
                        allow_free_text: true,
                        secret: false,
                    },
                    crate::Question {
                        id: "token".into(),
                        header: String::new(),
                        prompt: "Which access token?".into(),
                        options: vec![],
                        allow_free_text: true,
                        secret: true,
                    },
                ],
            }))
            .map_err(|_| "question event")?;
        events
            .send(WorkerEvent::Settled {
                output: String::new(),
            })
            .map_err(|_| "settle")?;
        wait_for_worker_status(&pool, &id, WorkerStatus::Idle)?;
        let message = parent.try_recv().ok_or("missing question")?;
        assert_eq!(message.from, "implementation");
        assert_eq!(
            message.message.split("\n\n").collect::<Vec<_>>(),
            [
                "Questions for the parent. Reply with worker_send to implementation. Identify each question in your reply. Ask the user only if their decision is needed.",
                "Question choice: Search\nInclude archived conversations?\nChoose from the listed options.\n- Exclude: Only search active conversations",
                "Question scope: Search scope\nWhich conversations?\nFree-text answers are allowed.\n- All",
                "Question token\nWhich access token?\nFree-text answers are allowed.\nSensitive answer requested.",
            ]
        );
        assert!(parent.try_recv().is_none(), "only one parent message");
        assert!(
            registry
                .take_child_inputs(&context.project, Backend::Pi, "question-parent")
                .is_empty()
        );
        assert_eq!(
            *factory.question_responses.lock().map_err(|_| "responses")?,
            vec![crate::QuestionResponse {
                id: "native-question-request".into(),
                answers: Default::default(),
                cancelled: true,
            }]
        );
        let reply = "Exclude archived conversations";
        registry.send(parent.token(), "implementation", reply.into())?;
        let deadline = Instant::now() + Duration::from_secs(1);
        while factory
            .peer_messages
            .lock()
            .map_err(|_| "messages")?
            .is_empty()
        {
            if Instant::now() >= deadline {
                return Err("parent reply did not reach worker".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            factory.peer_messages.lock().map_err(|_| "messages")?[0].message,
            reply
        );
    }
    Ok(())
}

#[test]
fn child_input_reaches_parent_and_answer_returns_to_worker() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let registry = CallerRegistry::shared();
    let parent = registry.issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("input-parent");
    let context = registry.resolve(parent.token())?;
    let mut child_request = request(project.path());
    child_request.parent_worker_id = Some(context.worker_id);
    pool.start(child_request)?;
    wait_for_update(&updates)?;
    factory.events.lock().map_err(|_| "events")?[0]
        .send(WorkerEvent::NeedsInput(crate::WorkerInput {
            id: "original".into(),
            prompt: "Which?".into(),
            options: vec!["A".into(), "B".into()],
            secret: false,
        }))
        .map_err(|_| "send event")?;
    wait_for_update(&updates)?;
    let inputs = registry.take_child_inputs(&context.project, Backend::Pi, "input-parent");
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0].options, ["A", "B"]);
    assert!(
        parent.try_recv().is_none(),
        "approval inputs must still go to the user"
    );
    registry.respond_to_child_input(WorkerInputResponse {
        id: inputs[0].id.clone(),
        value: Some("B".into()),
        cancel: false,
    })?;
    wait_for_update(&updates)?;
    assert_eq!(
        *factory.responses.lock().map_err(|_| "responses")?,
        vec![WorkerInputResponse {
            id: "original".into(),
            value: Some("B".into()),
            cancel: false,
        }]
    );
    Ok(())
}

#[test]
fn stopping_a_session_family_aborts_closes_and_joins_its_children() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 3)?;
    let registry = CallerRegistry::shared();
    let parent = registry.issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("/sessions/parent.jsonl");
    let parent_context = registry.resolve(parent.token())?;
    let mut child = request(project.path());
    child.name = "child".into();
    child.parent_session = parent_context.session;
    child.parent_worker_id = Some(parent_context.worker_id);
    pool.start(child)?;
    wait_for_update(&updates)?;
    factory.events.lock().map_err(|_| "events")?[0]
        .send(WorkerEvent::SessionChanged {
            locator: "/sessions/child.jsonl".into(),
        })
        .map_err(|_| "child locator")?;
    wait_for_update(&updates)?;
    let child_id = factory.launches.lock().map_err(|_| "launches")?[0]
        .worker_id
        .clone();
    let mut grandchild = request(project.path());
    grandchild.name = "grandchild".into();
    grandchild.parent_session = "/sessions/child.jsonl".into();
    grandchild.parent_worker_id = Some(child_id);
    pool.start(grandchild)?;
    wait_for_update(&updates)?;
    let mut unrelated = request(project.path());
    unrelated.name = "unrelated".into();
    unrelated.parent_session = "/sessions/other.jsonl".into();
    pool.start(unrelated)?;
    wait_for_update(&updates)?;
    let event_senders = factory.events.lock().map_err(|_| "events")?;
    let child_events = event_senders[0].clone();
    let grandchild_events = event_senders[1].clone();
    let unrelated_events = event_senders[2].clone();
    drop(event_senders);

    let stopped = pool.stop_session_family(
        project.path(),
        &[farcaster_sessions::SessionKey::Locator {
            harness: Backend::Pi,
            profile_id: None,
            path: "/sessions/parent.jsonl".into(),
        }],
        WorkerStopMode::CancelActive,
    )?;

    assert_eq!(stopped.count, 2);
    assert_eq!(factory.aborts.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(factory.closes.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(factory.drops.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(
        child_events
            .send(WorkerEvent::Settled {
                output: "late work".into()
            })
            .is_err(),
        "joined worker must not accept later backend work"
    );
    assert!(grandchild_events.send(WorkerEvent::Started).is_err());
    assert!(unrelated_events.send(WorkerEvent::Started).is_ok());
    let snapshots = pool.snapshots()?;
    assert_eq!(
        snapshots
            .iter()
            .filter(|snapshot| snapshot.status == WorkerStatus::Stopped)
            .count(),
        2
    );
    assert_eq!(
        snapshots
            .iter()
            .filter(|snapshot| snapshot.status == WorkerStatus::Running)
            .count(),
        1
    );
    Ok(())
}

#[test]
fn session_family_stop_reports_close_failure_instead_of_confirming_stop() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let parent = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("/sessions/parent.jsonl");
    let parent_context = CallerRegistry::shared().resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_session = parent_context.session.clone();
    child.parent_worker_id = Some(parent_context.worker_id.clone());
    pool.start(child)?;
    wait_for_update(&updates)?;
    factory
        .fail_close
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let error = pool
        .stop_session_family(
            project.path(),
            &[farcaster_sessions::SessionKey::Locator {
                harness: Backend::Pi,
                profile_id: None,
                path: "/sessions/parent.jsonl".into(),
            }],
            WorkerStopMode::CancelActive,
        )
        .expect_err("failed close cannot confirm a stopped family");

    assert!(error.contains("close failed"));
    assert_eq!(factory.aborts.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(factory.closes.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(factory.drops.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(pool.snapshots()?[0].status, WorkerStatus::Failed);
    factory
        .fail_close
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let repeated = pool
        .stop_session_family(
            project.path(),
            &[farcaster_sessions::SessionKey::Locator {
                harness: Backend::Pi,
                profile_id: None,
                path: "/sessions/parent.jsonl".into(),
            }],
            WorkerStopMode::CancelActive,
        )
        .expect_err("a repeated stop cannot confirm cleanup that already failed");
    assert!(repeated.contains("close failed"));
    assert_eq!(factory.closes.load(std::sync::atomic::Ordering::SeqCst), 1);
    let mut retry = request(project.path());
    retry.name = "retry".into();
    retry.parent_session = parent_context.session;
    retry.parent_worker_id = Some(parent_context.worker_id);
    let retry_error = pool
        .start(retry)
        .expect_err("an unconfirmed old process must keep its family fenced");
    assert!(retry_error.contains("family is stopping"));
    Ok(())
}

#[test]
fn rejected_starts_and_resumes_leave_the_idle_worker_running() -> Result<(), String> {
    use std::sync::atomic::Ordering;
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 2)?;
    pool.set_profile_limits(&WorkerProfiles::default())?;
    let parent = canonical_parent(project.path(), None);
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_session = context.session.clone();
    child.parent_worker_id = Some(context.worker_id.clone());
    let mut limited = assignment();
    limited.profile = "smartest".into();
    let first = pool.start_assigned(child.clone(), Some(limited.clone()))?;
    let events = factory.events.lock().map_err(|_| "events")?[0].clone();
    events
        .send(WorkerEvent::SessionChanged {
            locator: "/sessions/first.jsonl".into(),
        })
        .map_err(|_| "session")?;
    settle_worker(&pool, &factory, 0, &first.id)?;

    let mut other = child;
    other.name = "busy".into();
    pool.start_assigned(other.clone(), Some(limited.clone()))?;
    other.name = "idle".into();
    let idle = pool.start(other.clone())?;
    settle_worker(&pool, &factory, 2, &idle.id)?;
    assert_eq!(factory.closes.load(Ordering::SeqCst), 1);

    other.name = "new".into();
    let full = pool
        .start_assigned(other.clone(), Some(limited.clone()))
        .unwrap_err();
    assert!(full.contains("profile 'smartest' is full"), "{full}");
    limited.profile.clear();
    assert!(pool.start_assigned(other, Some(limited)).is_err());
    let resume = |profile| {
        pool.resume_child(
            &context,
            "implementation",
            "again".into(),
            profile,
            |_, mode| Some(mode),
        )
    };
    assert!(resume(Some("light")).unwrap_err().contains("fixed"));
    assert!(
        resume(None)
            .unwrap_err()
            .contains("profile 'smartest' is full")
    );
    assert_eq!(factory.creates.load(Ordering::SeqCst), 3);
    assert_eq!(factory.closes.load(Ordering::SeqCst), 1);
    assert!(factory.slots.lock().map_err(|_| "slots")?[2].try_activate());
    Ok(())
}

#[test]
fn retirement_skips_a_child_with_an_inbox_waiting_for_profile_capacity() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 3)?;
    pool.set_profile_limits(&WorkerProfiles::default())?;
    let parent = canonical_parent(project.path(), None);
    let registry = CallerRegistry::shared();
    let context = registry.resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_session = context.session;
    child.parent_worker_id = Some(context.worker_id);
    let mut limited = assignment();
    limited.profile = "smartest".into();
    let first = pool.start_assigned(child.clone(), Some(limited.clone()))?;
    settle_worker(&pool, &factory, 0, &first.id)?;
    child.name = "busy".into();
    let busy = pool.start_assigned(child, Some(limited))?;
    let spare = pool.start(request(project.path()))?;
    settle_worker(&pool, &factory, 2, &spare.id)?;
    registry
        .send(parent.token(), "implementation", "keep me".into())?
        .unwrap();
    pool.start(request(project.path()))?;
    settle_worker(&pool, &factory, 1, &busy.id)?;
    let deadline = Instant::now() + Duration::from_secs(2);
    while factory.peer_messages.lock().unwrap().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(factory.peer_messages.lock().unwrap()[0].message, "keep me");
    Ok(())
}

fn during_retirement<T>(
    pool: &WorkerPool,
    factory: &FakeFactory,
    request: StartWorker,
    assignment: Option<WorkerAssignment>,
    inspect: impl FnOnce() -> T,
) -> (Result<WorkerSnapshot, String>, T) {
    std::thread::scope(|scope| {
        let (gate, changed) = &*factory.close_gate;
        *gate.lock().unwrap() = true;
        let attempt = scope.spawn(|| pool.start_assigned(request, assignment));
        let (guard, wait) = changed
            .wait_timeout_while(gate.lock().unwrap(), Duration::from_secs(2), |_| {
                factory.closes.load(std::sync::atomic::Ordering::SeqCst) == 0
            })
            .unwrap();
        drop(guard);
        let observed = inspect();
        *gate.lock().unwrap() = false;
        changed.notify_all();
        assert!(!wait.timed_out(), "worker never started closing");
        (attempt.join().unwrap(), observed)
    })
}

#[test]
fn retirement_rejects_late_messages_and_a_start_cancelled_by_a_completed_stop() -> Result<(), String>
{
    use std::sync::atomic::Ordering;
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;
    let registry = CallerRegistry::shared();
    let parent = canonical_parent(project.path(), None);
    let other = canonical_parent(project.path(), Some("other"));
    let context = registry.resolve(parent.token())?;
    let incoming = registry.resolve(other.token())?;
    let child = |owner: &crate::CallerContext| StartWorker {
        parent_session: owner.session.clone(),
        parent_worker_id: Some(owner.worker_id.clone()),
        ..request(project.path())
    };
    let idle = pool.start_assigned(child(&context), Some(assignment()))?;
    settle_worker(&pool, &factory, 0, &idle.id)?;

    let keys = [incoming.session_key().unwrap()];
    let (start, (late, stopped)) =
        during_retirement(&pool, &factory, child(&incoming), None, || {
            let late = registry.send(parent.token(), "implementation", "late".into());
            let stopped = pool
                .stop_session_family(project.path(), &keys, WorkerStopMode::CancelActive)
                .map(drop);
            (late, stopped)
        });
    stopped?;
    assert!(late.unwrap_err().contains("retiring"));
    assert!(start.unwrap_err().contains("family stopped"));
    assert_eq!(factory.creates.load(Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn retirement_does_not_take_a_worker_from_a_stopping_family() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;
    let parent = canonical_parent(project.path(), None);
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_worker_id = Some(context.worker_id.clone());
    child.parent_session = context.session.clone();
    let idle = pool.start(child.clone())?;
    settle_worker(&pool, &factory, 0, &idle.id)?;
    let failed = pool.fence_family(&context)?;
    assert!(pool.start(request(project.path())).is_err());
    assert_eq!(factory.closes.load(std::sync::atomic::Ordering::SeqCst), 0);
    drop(pool.stop_session_family(
        project.path(),
        &[context.session_key().unwrap()],
        WorkerStopMode::IdleOnly,
    )?);
    // The failed attempt can release its guard after the successful retry.
    drop(failed);
    child.name = "after-retry".into();
    pool.start(child)?;
    Ok(())
}

#[test]
fn blocked_retirement_keeps_pool_readable_and_releases_the_profile_on_failure() -> Result<(), String>
{
    use std::sync::atomic::Ordering;
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;
    pool.set_profile_limits(&WorkerProfiles::default())?;
    let started = pool.start(request(project.path()))?;
    settle_worker(&pool, &factory, 0, &started.id)?;
    let idle_slot = factory.slots.lock().map_err(|_| "slots")?[0].clone();
    let mut limited = assignment();
    limited.profile = "smartest".into();
    let mut replacement = request(project.path());
    replacement.name = "replacement".into();
    factory.fail_close.store(true, Ordering::SeqCst);
    let (attempt, (activated, competing, read)) = during_retirement(
        &pool,
        &factory,
        replacement.clone(),
        Some(limited.clone()),
        || {
            let activated = idle_slot.try_activate();
            let competing = {
                let pool = pool.clone();
                let request = request(project.path());
                std::thread::spawn(move || pool.start(request))
            };
            let (tx, rx) = mpsc::channel();
            let reader = pool.clone();
            std::thread::spawn(move || {
                let _ = tx.send(reader.snapshots());
            });
            let read = rx.recv_timeout(Duration::from_secs(1));
            (activated, competing, read)
        },
    );
    let failure = attempt.unwrap_err();
    let concurrent = competing
        .join()
        .map_err(|_| "competing start")?
        .unwrap_err();
    assert!(concurrent.contains("close failed"), "{concurrent}");
    assert!(!activated);
    assert_eq!(read.expect("pool lock held during close")?.len(), 1);
    assert!(failure.contains("close failed"), "{failure}");
    factory.fail_close.store(false, Ordering::SeqCst);
    let retry = pool.start_assigned(replacement, Some(limited)).unwrap_err();
    assert!(retry.contains("close failed"), "{retry}");
    assert_eq!(factory.creates.load(Ordering::SeqCst), 1);
    assert_eq!(factory.closes.load(Ordering::SeqCst), 1);
    assert_eq!(factory.drops.load(Ordering::SeqCst), 1);
    assert_eq!(pool.snapshots()?[0].status, WorkerStatus::Failed);
    Ok(())
}

#[test]
fn failed_initial_send_cleanup_keeps_its_process_capacity_owned() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    factory
        .fail_send
        .store(true, std::sync::atomic::Ordering::SeqCst);
    factory
        .fail_close
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;

    let error = pool
        .start(request(project.path()))
        .expect_err("the initial send must fail");
    assert!(error.contains("send failed"));
    assert!(error.contains("close failed"));
    assert_eq!(pool.snapshots()?[0].status, WorkerStatus::Failed);

    factory
        .fail_send
        .store(false, std::sync::atomic::Ordering::SeqCst);
    factory
        .fail_close
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let mut retry = request(project.path());
    retry.name = "retry".into();
    let retry_error = pool
        .start(retry)
        .expect_err("unconfirmed setup cleanup must keep the process limit full");
    assert!(retry_error.contains("close failed"));
    assert_eq!(factory.creates.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(factory.closes.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(factory.drops.load(std::sync::atomic::Ordering::SeqCst), 1);
    Ok(())
}

#[test]
fn failed_resume_send_cleanup_keeps_its_process_capacity_owned() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let parent = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("/sessions/parent.jsonl");
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut first = request(project.path());
    first.parent_session = context.session.clone();
    first.parent_worker_id = Some(context.worker_id.clone());
    let started = pool.start_assigned(first, Some(assignment()))?;
    wait_for_update(&updates)?;
    factory.events.lock().map_err(|_| "events")?[0]
        .send(WorkerEvent::SessionChanged {
            locator: "/sessions/child.jsonl".into(),
        })
        .map_err(|_| "session")?;
    wait_for_update(&updates)?;
    factory.events.lock().map_err(|_| "events")?[0]
        .send(WorkerEvent::Settled {
            output: "done".into(),
        })
        .map_err(|_| "settle")?;
    wait_for_worker_status(&pool, &started.id, WorkerStatus::Idle)?;

    let mut second = request(project.path());
    second.name = "second".into();
    second.parent_session = context.session.clone();
    second.parent_worker_id = Some(context.worker_id.clone());
    let second = pool.start_assigned(second, Some(assignment()))?;
    wait_for_update(&updates)?;
    factory.events.lock().map_err(|_| "events")?[1]
        .send(WorkerEvent::SessionChanged {
            locator: "/sessions/second.jsonl".into(),
        })
        .map_err(|_| "second session")?;
    factory.events.lock().map_err(|_| "events")?[1]
        .send(WorkerEvent::Settled {
            output: "done".into(),
        })
        .map_err(|_| "second settle")?;
    wait_for_worker_status(&pool, &second.id, WorkerStatus::Idle)?;

    factory
        .fail_send
        .store(true, std::sync::atomic::Ordering::SeqCst);
    factory
        .fail_new_session_close
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(
        pool.resume_child(&context, "implementation", "again".into(), None, |_, _| {
            Some(context.access_mode)
        })?
        .is_some()
    );
    wait_for_worker_status(&pool, &started.id, WorkerStatus::Failed)?;
    let error = pool
        .snapshots()?
        .into_iter()
        .find(|snapshot| snapshot.id == started.id)
        .and_then(|snapshot| snapshot.error)
        .ok_or("resumed setup failure missing error")?;
    assert!(error.contains("send failed"));
    assert!(error.contains("close failed"));

    factory
        .fail_send
        .store(false, std::sync::atomic::Ordering::SeqCst);
    factory
        .fail_new_session_close
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let mut retry = request(project.path());
    retry.name = "retry".into();
    let retry_error = pool
        .start(retry)
        .expect_err("unconfirmed resumed cleanup must keep the process limit full");
    assert!(retry_error.contains("close failed"));
    assert_eq!(factory.creates.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert_eq!(factory.closes.load(std::sync::atomic::Ordering::SeqCst), 3);
    assert_eq!(factory.drops.load(std::sync::atomic::Ordering::SeqCst), 3);
    Ok(())
}

#[test]
fn family_stop_fence_blocks_new_children_until_shutdown_finishes() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 2)?;
    let parent = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("/sessions/parent.jsonl");
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_session = context.session.clone();
    child.parent_worker_id = Some(context.worker_id.clone());
    pool.start(child)?;
    wait_for_update(&updates)?;
    let (gate, _) = &*factory.close_gate;
    *gate.lock().map_err(|_| "close gate")? = true;

    let stopping_pool = pool.clone();
    let stopping_project = project.path().to_owned();
    let stop = std::thread::spawn(move || {
        stopping_pool.stop_session_family(
            &stopping_project,
            &[farcaster_sessions::SessionKey::Locator {
                harness: Backend::Pi,
                profile_id: None,
                path: "/sessions/parent.jsonl".into(),
            }],
            WorkerStopMode::CancelActive,
        )
    });
    let deadline = Instant::now() + Duration::from_secs(1);
    while factory.closes.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        if Instant::now() >= deadline {
            return Err("worker close did not start".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let mut same_family = request(project.path());
    same_family.name = "late-child".into();
    same_family.parent_session = context.session.clone();
    same_family.parent_worker_id = Some(context.worker_id.clone());
    let late_pool = pool.clone();
    let late = std::thread::spawn(move || late_pool.start(same_family));
    std::thread::sleep(Duration::from_millis(20));
    assert!(
        factory.launches.lock().map_err(|_| "launches")?.len() == 1,
        "a late child must not launch while family close is blocked"
    );

    let (gate, changed) = &*factory.close_gate;
    *gate.lock().map_err(|_| "close gate")? = false;
    changed.notify_all();
    let stop = stop.join().map_err(|_| "stop thread")??;
    assert_eq!(stop.count, 1);
    assert!(
        late.join().map_err(|_| "late start thread")?.is_err(),
        "the family fence must reject a late child after close completes"
    );
    let mut unrelated = request(project.path());
    unrelated.name = "unrelated".into();
    unrelated.parent_session = "/sessions/other.jsonl".into();
    assert!(pool.start(unrelated.clone()).is_ok());
    unrelated.name = "forged-unrelated".into();
    unrelated.parent_worker_id = Some(context.worker_id);
    assert!(
        pool.start(unrelated).is_err(),
        "raw parent text cannot bypass exact live ownership"
    );
    Ok(())
}

#[test]
fn family_stop_waits_for_and_cancels_an_in_flight_child_creation() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;
    let parent = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("/sessions/parent.jsonl");
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_session = context.session;
    child.parent_worker_id = Some(context.worker_id);
    let (gate, _) = &*factory.create_gate;
    *gate.lock().map_err(|_| "create gate")? = true;
    let (close_gate, _) = &*factory.close_gate;
    *close_gate.lock().map_err(|_| "close gate")? = true;

    let starting_pool = pool.clone();
    let start = std::thread::spawn(move || starting_pool.start(child));
    let deadline = Instant::now() + Duration::from_secs(1);
    while factory.creates.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        if Instant::now() >= deadline {
            return Err("worker creation did not start".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let stopping_pool = pool.clone();
    let stopping_project = project.path().to_owned();
    let stop = std::thread::spawn(move || {
        stopping_pool.stop_session_family(
            &stopping_project,
            &[farcaster_sessions::SessionKey::Locator {
                harness: Backend::Pi,
                profile_id: None,
                path: "/sessions/parent.jsonl".into(),
            }],
            WorkerStopMode::CancelActive,
        )
    });
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(factory.aborts.load(std::sync::atomic::Ordering::SeqCst), 0);

    let (gate, changed) = &*factory.create_gate;
    *gate.lock().map_err(|_| "create gate")? = false;
    changed.notify_all();
    let deadline = Instant::now() + Duration::from_secs(1);
    while factory.closes.load(std::sync::atomic::Ordering::SeqCst) == 0 {
        if Instant::now() >= deadline {
            return Err("cancelled worker close did not start".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let second_stopping_pool = pool.clone();
    let second_stopping_project = project.path().to_owned();
    let second_stop = std::thread::spawn(move || {
        second_stopping_pool.stop_session_family(
            &second_stopping_project,
            &[farcaster_sessions::SessionKey::Locator {
                harness: Backend::Pi,
                profile_id: None,
                path: "/sessions/parent.jsonl".into(),
            }],
            WorkerStopMode::CancelActive,
        )
    });
    std::thread::sleep(Duration::from_millis(20));
    assert!(
        !second_stop.is_finished(),
        "overlapping stop must wait for setup cleanup confirmation"
    );
    let (close_gate, close_changed) = &*factory.close_gate;
    *close_gate.lock().map_err(|_| "close gate")? = false;
    close_changed.notify_all();
    assert!(
        start.join().map_err(|_| "start thread")?.is_err(),
        "cancelled setup must not become a running child"
    );
    let stop = stop.join().map_err(|_| "stop thread")??;
    assert_eq!(stop.count, 1);
    assert_eq!(
        second_stop.join().map_err(|_| "second stop thread")??.count,
        1
    );
    assert_eq!(factory.aborts.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(factory.closes.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(factory.drops.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(
        factory.events.lock().map_err(|_| "events")?[0]
            .send(WorkerEvent::Started)
            .is_err()
    );
    Ok(())
}

#[test]
fn stopping_a_family_expires_its_delivered_child_input() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let registry = CallerRegistry::shared();
    let parent = registry.issue(
        project.path(),
        CallerProfile {
            backend: Backend::Codex,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("/sessions/parent.jsonl");
    let context = registry.resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_session = context.session.clone();
    child.parent_worker_id = Some(context.worker_id);
    pool.start(child)?;
    wait_for_update(&updates)?;
    factory.events.lock().map_err(|_| "events")?[0]
        .send(WorkerEvent::NeedsInput(crate::WorkerInput {
            id: "backend-input".into(),
            prompt: "Proceed?".into(),
            options: Vec::new(),
            secret: false,
        }))
        .map_err(|_| "input")?;
    wait_for_update(&updates)?;
    let shown =
        registry.take_child_inputs(project.path(), Backend::Codex, "/sessions/parent.jsonl");
    assert_eq!(shown.len(), 1);

    let _stop = pool.stop_session_family(
        project.path(),
        &[farcaster_sessions::SessionKey::Locator {
            harness: Backend::Codex,
            profile_id: None,
            path: "/sessions/parent.jsonl".into(),
        }],
        WorkerStopMode::CancelActive,
    )?;

    assert_eq!(
        registry.take_expired_child_inputs(
            project.path(),
            Backend::Codex,
            "/sessions/parent.jsonl"
        ),
        vec![shown[0].id.clone()]
    );
    assert!(
        registry
            .respond_to_child_input(WorkerInputResponse {
                id: shown[0].id.clone(),
                value: Some("yes".into()),
                cancel: false,
            })
            .is_err()
    );
    Ok(())
}

#[test]
fn delayed_setup_completion_cannot_complete_a_resumed_worker() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;
    let parent = canonical_parent(project.path(), None);
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_session = context.session.clone();
    child.parent_worker_id = Some(context.worker_id.clone());
    let first = pool.start_assigned(child.clone(), Some(assignment()))?;
    let old_completion = pool.delayed_setup_completion_for_test(&first.id)?;
    factory.events.lock().map_err(|_| "events")?[0]
        .send(WorkerEvent::SessionChanged {
            locator: "/sessions/first-child.jsonl".into(),
        })
        .map_err(|_| "session change")?;
    factory.events.lock().map_err(|_| "events")?[0]
        .send(WorkerEvent::Settled {
            output: "done".into(),
        })
        .map_err(|_| "settle")?;
    wait_for_worker_status(&pool, &first.id, WorkerStatus::Idle)?;
    child.name = "second".into();
    let second = pool.start_assigned(child.clone(), Some(assignment()))?;
    factory.events.lock().map_err(|_| "events")?[1]
        .send(WorkerEvent::Settled {
            output: "done".into(),
        })
        .map_err(|_| "settle")?;
    wait_for_worker_status(&pool, &second.id, WorkerStatus::Idle)?;

    let (gate, changed) = &*factory.create_gate;
    *gate.lock().map_err(|_| "create gate")? = true;
    let resumed = pool.resume_child(
        &context,
        "implementation",
        "continue".into(),
        None,
        |_, _| Some(context.access_mode),
    );
    drop(old_completion);
    child.name = "third".into();
    let next = pool.queue_assigned(
        child,
        assignment(),
        crate::PeerMessage {
            from: "parent".into(),
            message: "initial".into(),
        },
    );
    *gate.lock().map_err(|_| "create gate")? = false;
    changed.notify_all();

    assert!(resumed?.is_some(), "the retired child must resume");
    let (_, created, pending) = next?;
    assert!(
        created && pending,
        "a pending resume must not look like failed cleanup"
    );
    wait_for_worker_status(&pool, &first.id, WorkerStatus::Running)?;
    Ok(())
}

#[test]
fn idle_processes_are_bounded_and_a_retired_child_resumes_its_session() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, updates) = pool(factory.clone(), project.path(), 1)?;
    let parent = CallerRegistry::shared().issue_with_access(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
        crate::HarnessAccessMode::Full,
    );
    parent.bind("/sessions/parent.jsonl");
    parent.bind_execution_for_test(crate::ExecutionBinding {
        session_record: 41,
        turn_id: "before-restart".into(),
        prompt_id: None,
    });
    let parent_context = CallerRegistry::shared().resolve(parent.token())?;
    let mut first_worker_id = None;

    for index in 0..10 {
        let mut child_request = request(project.path());
        child_request.name = format!("worker-{index}");
        child_request.parent_session = parent_context.session.clone();
        child_request.parent_worker_id = Some(parent_context.worker_id.clone());
        let started = pool.start_assigned(child_request, Some(assignment()))?;
        if index == 0 {
            first_worker_id = Some(started.id.clone());
        }
        wait_for_update(&updates)?;
        factory.events.lock().map_err(|_| "events")?[index]
            .send(WorkerEvent::SessionChanged {
                locator: format!("/sessions/child-{index}.jsonl"),
            })
            .map_err(|_| "session change")?;
        wait_for_update(&updates)?;
        factory.events.lock().map_err(|_| "events")?[index]
            .send(WorkerEvent::Settled {
                output: "done".into(),
            })
            .map_err(|_| "settle")?;
        wait_for_worker_status(&pool, &started.id, WorkerStatus::Idle)?;
    }

    assert_eq!(
        factory.drops.load(std::sync::atomic::Ordering::SeqCst),
        9,
        "capacity one retains one live session and retires every older idle session"
    );
    let wrong_parent = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Codex,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    wrong_parent.bind("/sessions/parent.jsonl");
    let wrong_context = CallerRegistry::shared().resolve(wrong_parent.token())?;
    assert!(
        pool.resume_child(
            &wrong_context,
            "worker-0",
            "wrong parent".into(),
            None,
            |_, _| Some(wrong_context.access_mode),
        )?
        .is_none(),
        "an equal native session string from another backend must not resume the child"
    );
    parent.set_access_mode(crate::HarnessAccessMode::Auto);
    let restricted_context = CallerRegistry::shared().resolve(parent.token())?;
    let error = pool
        .resume_child(
            &restricted_context,
            "worker-0",
            "unsafe resume".into(),
            None,
            |_, _| None,
        )
        .expect_err("resume must fail when routing cannot provide protected access");
    assert!(error.contains("no protected access mode"), "{error}");
    assert_eq!(factory.closes.load(std::sync::atomic::Ordering::SeqCst), 9);
    assert_eq!(
        factory.creates.load(std::sync::atomic::Ordering::SeqCst),
        10
    );

    drop(parent);
    let replacement = CallerRegistry::shared().issue_with_access(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
        crate::HarnessAccessMode::Full,
    );
    replacement.bind("/sessions/parent.jsonl");
    replacement.bind_execution_for_test(crate::ExecutionBinding {
        session_record: 41,
        turn_id: "replacement".into(),
        prompt_id: None,
    });
    replacement.bind_execution_for_test(crate::ExecutionBinding {
        session_record: 84,
        turn_id: "merged".into(),
        prompt_id: None,
    });
    let parent_context = CallerRegistry::shared().resolve(replacement.token())?;
    pool.set_app_proxy(Some("https://resume-proxy.example:8443".into()))?;
    let (create_gate, create_changed) = &*factory.create_gate;
    *create_gate.lock().map_err(|_| "create gate")? = true;
    let began = Instant::now();
    let resumed = pool
        .resume_child(
            &parent_context,
            "worker-0",
            "follow up".into(),
            None,
            |_, _| Some(parent_context.access_mode),
        )?
        .ok_or("retired child was not found")?;
    assert!(
        began.elapsed() < Duration::from_millis(100),
        "resume waited for worker factory startup"
    );
    assert_eq!(resumed.profile, "test-profile");
    let deadline = Instant::now() + Duration::from_secs(1);
    while factory.creates.load(std::sync::atomic::Ordering::SeqCst) < 11 {
        if Instant::now() >= deadline {
            return Err("resumed worker creation did not start".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    *create_gate.lock().map_err(|_| "create gate")? = false;
    create_changed.notify_all();
    wait_for_worker_status(
        &pool,
        first_worker_id
            .as_deref()
            .ok_or("first worker id missing")?,
        WorkerStatus::Running,
    )?;
    let launches = factory.launches.lock().map_err(|_| "launches")?;
    assert!(matches!(
        &launches.last().ok_or("missing resume launch")?.context,
        WorkerContext::Resume { session_locator }
            if session_locator == "/sessions/child-0.jsonl"
    ));
    assert_eq!(
        launches.last().ok_or("missing resume launch")?.access_mode,
        crate::HarnessAccessMode::Full
    );
    assert_eq!(
        launches
            .last()
            .ok_or("missing resume launch")?
            .app_proxy
            .as_deref(),
        Some("https://resume-proxy.example:8443")
    );
    drop(launches);
    assert_eq!(
        factory
            .sends
            .lock()
            .map_err(|_| "sends")?
            .last()
            .ok_or("missing resumed send")?
            .lock()
            .map_err(|_| "send modes")?
            .as_slice(),
        [WorkerSendMode::Prompt]
    );
    assert_eq!(
        factory.creates.load(std::sync::atomic::Ordering::SeqCst),
        11,
        "resuming reopens the retired child instead of creating a new identity"
    );
    assert_eq!(
        factory.closes.load(std::sync::atomic::Ordering::SeqCst),
        10,
        "resuming at capacity must retire the prior idle process"
    );
    assert_eq!(
        factory.drops.load(std::sync::atomic::Ordering::SeqCst),
        10,
        "only the resumed process may remain live at capacity one"
    );
    assert!(
        factory.events.lock().map_err(|_| "events")?[9]
            .send(WorkerEvent::Started)
            .is_err(),
        "the prior idle process must be joined before the retired child resumes"
    );
    Ok(())
}

fn wait_for_worker_status(pool: &WorkerPool, id: &str, status: WorkerStatus) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let reached = pool
            .snapshots()?
            .iter()
            .any(|snapshot| snapshot.id == id && snapshot.status == status);
        if reached {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!("worker {id} did not reach {status:?}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn restored_child_keeps_route_through_parent_binding_and_merge_before_first_resume()
-> Result<(), String> {
    use farcaster_sessions::{AppSessionId, SessionKey};
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _updates) = pool(factory.clone(), project.path(), 1)?;
    pool.restore_families([WorkerFamilyLink {
        project: project.path().into(),
        child_backend: Backend::Pi,
        child_session: "/sessions/restored-child.jsonl".into(),
        parent_backend: Backend::Pi,
        parent_session: "/sessions/restored-parent.jsonl".into(),
        child_key: Some(SessionKey::App(AppSessionId::new(51).expect("child id"))),
        parent_key: Some(SessionKey::App(AppSessionId::new(41).expect("parent id"))),
        execution: Some(assignment().execution),
        routing: Some(WorkerRouting {
            name: "restored".into(),
            assignment: assignment(),
            access_mode: crate::HarnessAccessMode::Auto,
        }),
    }])?;
    let registry = CallerRegistry::shared();
    let parent = registry.issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("/sessions/restored-parent.jsonl");
    for id in [41, 84] {
        parent.bind_execution_for_test(crate::ExecutionBinding {
            session_record: id,
            turn_id: "binding".into(),
            prompt_id: None,
        });
    }
    let context = registry.resolve(parent.token())?;
    assert!(
        pool.resume_child(&context, "restored", "continue".into(), None, |_, mode| {
            Some(mode)
        })?
        .is_some()
    );
    let id = pool.snapshots()?[0].id.clone();
    wait_for_worker_status(&pool, &id, WorkerStatus::Running)?;
    assert_eq!(
        factory.launches.lock().map_err(|_| "launches")?[0].context,
        WorkerContext::Resume {
            session_locator: "/sessions/restored-child.jsonl".into()
        }
    );
    Ok(())
}

fn canonical_parent(project: &std::path::Path, profile: Option<&str>) -> crate::CallerIdentity {
    let parent = CallerRegistry::shared().issue(
        project,
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.set_harness_profile_id(profile.map(str::to_owned));
    parent.bind_with_locator("shared-native", Some("/catalog/synthetic-parent".into()));
    parent
}

#[test]
fn canonical_family_stops_descendants_before_their_locators_exist() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 3)?;
    let parent = canonical_parent(project.path(), None);
    let other = canonical_parent(project.path(), Some("other-profile"));
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let other_context = CallerRegistry::shared().resolve(other.token())?;
    let mut child = request(project.path());
    child.parent_session = context.session.clone();
    child.parent_worker_id = Some(context.worker_id.clone());
    let child = pool.start(child)?;
    let mut grandchild = request(project.path());
    grandchild.name = "grandchild".into();
    grandchild.parent_session = "no-native-id-yet".into();
    grandchild.parent_worker_id = Some(child.id.clone());
    let grandchild = pool.start(grandchild)?;
    let mut unrelated = request(project.path());
    unrelated.name = "profile-copy".into();
    unrelated.parent_session = other_context.session.clone();
    unrelated.parent_worker_id = Some(other_context.worker_id);
    let unrelated = pool.start(unrelated)?;
    assert!(
        pool.snapshots()?
            .iter()
            .all(|snapshot| snapshot.session_locator.is_none())
    );
    let keys = [context.session_key().unwrap()];
    assert!(
        pool.stop_session_family(project.path(), &keys, WorkerStopMode::IdleOnly)
            .is_err()
    );
    assert_eq!(factory.aborts.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(
        pool.stop_session_family(project.path(), &keys, WorkerStopMode::CancelActive)?
            .count,
        2
    );
    let snapshots = pool.snapshots()?;
    for id in [child.id, grandchild.id] {
        assert_eq!(
            snapshots
                .iter()
                .find(|snapshot| snapshot.id == id)
                .unwrap()
                .status,
            WorkerStatus::Stopped
        );
    }
    assert_eq!(
        snapshots
            .iter()
            .find(|snapshot| snapshot.id == unrelated.id)
            .unwrap()
            .status,
        WorkerStatus::Running
    );
    assert_eq!(factory.aborts.load(std::sync::atomic::Ordering::SeqCst), 2);
    Ok(())
}

#[test]
fn canonical_fence_precedes_children_and_follows_binding_and_merge() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory, project.path(), 2)?;
    let parent = canonical_parent(project.path(), None);
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let key = context.session_key().unwrap();
    let stopped = pool.stop_session_family(project.path(), &[key], WorkerStopMode::CancelActive)?;
    assert_eq!(stopped.count, 0);
    for app_id in [41, 84] {
        parent.bind_execution_for_test(crate::ExecutionBinding {
            session_record: app_id,
            turn_id: "turn".into(),
            prompt_id: None,
        });
        let mut child = request(project.path());
        child.parent_session = "forged-other-native-id".into();
        child.parent_worker_id = Some(context.worker_id.clone());
        assert!(
            pool.start(child)
                .unwrap_err()
                .contains("family is stopping")
        );
    }
    drop(parent);
    let replacement = canonical_parent(project.path(), None);
    replacement.bind_execution_for_test(crate::ExecutionBinding {
        session_record: 84,
        turn_id: "next-turn".into(),
        prompt_id: None,
    });
    let replacement_context = CallerRegistry::shared().resolve(replacement.token())?;
    let mut child = request(project.path());
    child.parent_worker_id = Some(replacement_context.worker_id);
    assert!(
        pool.start(child.clone())
            .unwrap_err()
            .contains("family is stopping")
    );
    // Deleting the final chat can remove its managed worktree before release.
    let moved = tempfile::tempdir().map_err(|e| e.to_string())?;
    let parked = moved.path().join("removed");
    std::fs::rename(project.path(), &parked).map_err(|e| e.to_string())?;
    drop(stopped);
    std::fs::rename(parked, project.path()).map_err(|e| e.to_string())?;
    assert!(pool.start(child).is_ok());
    Ok(())
}

#[test]
fn locator_fences_preserve_project_scope() -> Result<(), String> {
    let first = tempfile::tempdir().map_err(|error| error.to_string())?;
    let second = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory, first.path(), 1)?;
    pool.allow_project(second.path())?;
    let parent = canonical_parent(first.path(), None);
    let other = canonical_parent(second.path(), None);
    let first_context = CallerRegistry::shared().resolve(parent.token())?;
    let second_context = CallerRegistry::shared().resolve(other.token())?;
    assert_eq!(first_context.session_key(), second_context.session_key());
    let _stop = pool.stop_session_family(
        first.path(),
        &[first_context.session_key().unwrap()],
        WorkerStopMode::CancelActive,
    )?;
    let mut child = request(second.path());
    child.parent_worker_id = Some(second_context.worker_id);
    assert!(pool.start(child).is_ok());
    Ok(())
}

#[test]
fn family_stop_keeps_selection_when_authoritative_refresh_merges_its_key() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory, project.path(), 2)?;
    let parent = canonical_parent(project.path(), None);
    parent.bind_execution_for_test(crate::ExecutionBinding {
        session_record: 41,
        turn_id: "turn".into(),
        prompt_id: None,
    });
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let mut child = request(project.path());
    child.parent_worker_id = Some(context.worker_id.clone());
    pool.start(child.clone())?;
    let key = context.session_key().unwrap();
    let stopped = pool.stop_session_family_with_refresh(
        project.path(),
        std::slice::from_ref(&key),
        WorkerStopMode::CancelActive,
        |_| {
            parent.bind_execution_for_test(crate::ExecutionBinding {
                session_record: 84,
                turn_id: "turn".into(),
                prompt_id: None,
            });
            Ok(())
        },
    )?;
    assert_eq!(stopped.count, 1);
    assert_eq!(pool.snapshots()?[0].status, WorkerStatus::Stopped);
    child.name = "late-child".into();
    assert!(
        pool.start(child.clone())
            .unwrap_err()
            .contains("family is stopping")
    );
    assert_eq!(
        pool.stop_session_family(project.path(), &[key], WorkerStopMode::CancelActive)?
            .count,
        1
    );
    assert!(
        pool.start(child.clone())
            .unwrap_err()
            .contains("family is stopping")
    );
    drop(stopped);
    assert!(pool.start(child).is_ok());
    Ok(())
}

#[test]
fn finishing_refreshed_stop_releases_prior_equivalent_fence_only() -> Result<(), String> {
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory, project.path(), 2)?;
    let parent = canonical_parent(project.path(), None);
    parent.bind_execution_for_test(crate::ExecutionBinding {
        session_record: 41,
        turn_id: "old".into(),
        prompt_id: None,
    });
    let context = CallerRegistry::shared().resolve(parent.token())?;
    let old_key = context.session_key().unwrap();
    let mut child = request(project.path());
    child.parent_worker_id = Some(context.worker_id.clone());
    pool.start(child.clone())?;
    drop(pool.stop_session_family(project.path(), &[old_key], WorkerStopMode::CancelActive)?);
    // An earlier success cannot confirm a later failure just because the keys merge.
    let merged =
        farcaster_sessions::SessionKey::App(farcaster_sessions::AppSessionId::new(84).unwrap());
    let earlier =
        pool.stop_session_family(project.path(), &[merged], WorkerStopMode::CancelActive)?;
    let failed = pool.fence_family(&context)?;
    parent.bind_execution_for_test(crate::ExecutionBinding {
        session_record: 84,
        turn_id: "new".into(),
        prompt_id: None,
    });
    drop(earlier);
    drop(failed);
    assert!(
        pool.start(child.clone())
            .unwrap_err()
            .contains("family is stopping")
    );
    let unrelated = canonical_parent(project.path(), Some("unrelated"));
    let other = CallerRegistry::shared().resolve(unrelated.token())?;
    let _other_stop = pool.stop_session_family(
        project.path(),
        &[other.session_key().unwrap()],
        WorkerStopMode::CancelActive,
    )?;
    let fresh_key = CallerRegistry::shared()
        .resolve(parent.token())?
        .session_key()
        .unwrap();
    assert_eq!(
        pool.stop_session_family(project.path(), &[fresh_key], WorkerStopMode::CancelActive)?
            .count,
        1
    );
    child.name = "after-merge".into();
    assert!(pool.start(child.clone()).is_ok());
    child.name = "unrelated-fenced".into();
    child.parent_worker_id = Some(other.worker_id);
    assert!(
        pool.start(child)
            .unwrap_err()
            .contains("family is stopping")
    );
    Ok(())
}

#[test]
fn restored_snapshot_reads_merged_child_binding_without_a_session_event() -> Result<(), String> {
    use farcaster_sessions::{AppSessionId, SessionKey};
    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let factory = Arc::new(FakeFactory::default());
    let (pool, _) = pool(factory.clone(), project.path(), 1)?;
    let assignment = assignment();
    pool.restore_families([WorkerFamilyLink {
        project: project.path().into(),
        child_backend: Backend::Pi,
        child_session: "/sessions/restored-child.jsonl".into(),
        parent_backend: Backend::Pi,
        parent_session: "/sessions/parent.jsonl".into(),
        child_key: Some(SessionKey::App(AppSessionId::new(41).unwrap())),
        parent_key: Some(SessionKey::App(AppSessionId::new(10).unwrap())),
        execution: Some(assignment.execution.clone()),
        routing: Some(WorkerRouting {
            name: "restored".into(),
            assignment: assignment.clone(),
            access_mode: crate::HarnessAccessMode::Auto,
        }),
    }])?;
    let child = CallerRegistry::shared().issue(
        project.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    child.set_harness_profile_id(assignment.harness_profile_id);
    child.bind("/sessions/restored-child.jsonl");
    for id in [41, 84] {
        child.bind_execution_for_test(crate::ExecutionBinding {
            session_record: id,
            turn_id: "binding".into(),
            prompt_id: None,
        });
        let snapshot = pool.snapshots()?.remove(0);
        assert_eq!(
            pool.status_snapshot(&snapshot.id)?.as_ref(),
            Some(&snapshot)
        );
        assert_eq!(
            snapshot.session_key,
            AppSessionId::new(id).map(SessionKey::App)
        );
        assert_eq!(
            snapshot.session_locator.as_deref(),
            Some("/sessions/restored-child.jsonl")
        );
    }
    assert_eq!(factory.creates.load(std::sync::atomic::Ordering::SeqCst), 0);
    Ok(())
}
