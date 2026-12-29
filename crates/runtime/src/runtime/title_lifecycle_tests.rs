use super::*;
use crate::agents::Backend;
use crate::runtime::tests::owner_without_process;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

#[path = "title_native_tests.rs"]
mod title_native_tests;

#[path = "close_lifecycle_tests.rs"]
mod close_lifecycle_tests;

#[path = "idle_lifecycle_tests.rs"]
mod idle_lifecycle_tests;

#[path = "selection_lifecycle_tests.rs"]
mod selection_lifecycle_tests;

const GENERATED: &str = "Inspect archive contents";

fn isolated_title(name: &str, run: impl FnOnce()) {
    isolated_with_env(
        &format!("title_lifecycle_tests::{name}"),
        &["pi", "codex", "opencode", "cursor-cli", "antigravity-acp"],
        &[("FARCASTER_FIXTURE_REPORT_MODE", "1")],
        run,
    );
}

#[derive(Default)]
struct BackendState {
    name: Option<String>,
    messages: usize,
    title_requests: usize,
    release_title: bool,
    empty_title: bool,
    reject_rename: bool,
    fail_turn: bool,
    requests: Vec<Value>,
    main: Option<UnixStream>,
    event_stream: Option<std::net::TcpStream>,
}

struct ProtocolPeer {
    state: Arc<Mutex<BackendState>>,
    stop: Arc<AtomicBool>,
    server: Option<thread::JoinHandle<()>>,
}

impl ProtocolPeer {
    fn start() -> Self {
        let project = std::env::current_dir().expect("fixture directory");
        let socket = project.join("control.sock");
        if socket.exists() {
            fs::remove_file(&socket).expect("remove old socket");
        }
        let listener = UnixListener::bind(socket).expect("bind fixture socket");
        listener.set_nonblocking(true).expect("configure listener");
        let state = Arc::new(Mutex::new(BackendState::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let shared = state.clone();
        let stopped = stop.clone();
        let server = thread::spawn(move || {
            let mut peers = Vec::new();
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let state = shared.clone();
                        let stop = stopped.clone();
                        let project = project.clone();
                        peers.push(thread::spawn(move || serve(stream, state, stop, project)));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(error) => panic!("accept fixture: {error}"),
                }
            }
            for peer in peers {
                peer.join().expect("fixture peer should finish");
            }
        });
        Self {
            state,
            stop,
            server: Some(server),
        }
    }

    fn rename_requests(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("test lock should not be poisoned")
            .requests
            .iter()
            .filter_map(|request| {
                match request["method"].as_str().or(request["type"].as_str()) {
                    Some("thread/name/set") => request["params"]["name"].as_str(),
                    Some("set_session_name") => request["name"].as_str(),
                    Some("RenameAgent") => request["params"]["name"].as_str(),
                    _ => None,
                }
                .map(str::to_owned)
            })
            .collect()
    }
}

impl Drop for ProtocolPeer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let result = self.server.take().expect("fixture server").join();
        if !thread::panicking() {
            result.expect("fixture server should finish");
        }
    }
}

fn write(peer: &mut UnixStream, value: Value) {
    if let Err(error) = writeln!(peer, "{value}") {
        assert!(
            matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
            ),
            "fixture write: {error}"
        );
    }
}

fn title_output(state: &Mutex<BackendState>, stop: &AtomicBool) -> Option<String> {
    state
        .lock()
        .expect("test lock should not be poisoned")
        .title_requests += 1;
    while !stop.load(Ordering::Relaxed) {
        let state = state.lock().expect("test lock should not be poisoned");
        if state.release_title {
            return Some(if state.empty_title { "" } else { GENERATED }.into());
        }
        drop(state);
        thread::sleep(Duration::from_millis(2));
    }
    None
}

fn read_request(peer: &mut Peer, stop: &AtomicBool) -> Option<Value> {
    while !stop.load(Ordering::Relaxed) {
        let mut line = String::new();
        match peer.reader.read_line(&mut line) {
            Ok(0) => return None,
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => return None,
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(error) => panic!("read fixture: {error}"),
        }
        return Some(serde_json::from_str(&line).expect("decode fixture request"));
    }
    None
}

fn serve(
    stream: UnixStream,
    state: Arc<Mutex<BackendState>>,
    stop: Arc<AtomicBool>,
    project: PathBuf,
) {
    let mut peer = Peer::new(stream);
    let mut mode = String::new();
    peer.reader.read_line(&mut mode).expect("read fixture mode");
    if peer.backend == Backend::OpenCode {
        title_native_tests::serve_opencode(peer, state, stop, project);
        return;
    }
    if peer.backend == Backend::Cursor {
        title_native_tests::serve_cursor_sdk(peer, state, stop);
        return;
    }
    if peer.backend == Backend::Antigravity {
        title_native_tests::serve_acp(peer, state, stop);
        return;
    }
    if mode.trim() == "print" {
        if let Some(title) = title_output(&state, &stop) {
            writeln!(peer.reader.get_mut(), "{title}").expect("write title");
        }
        return;
    }
    peer.reader
        .get_mut()
        .set_read_timeout(Some(Duration::from_millis(50)))
        .expect("configure peer timeout");
    let mut ephemeral = false;
    while let Some(request) = read_request(&mut peer, &stop) {
        let method = request["method"]
            .as_str()
            .or(request["type"].as_str())
            .expect("request method");
        state
            .lock()
            .expect("test lock should not be poisoned")
            .requests
            .push(request.clone());
        if method == "initialized" {
            continue;
        }
        let mut failure = false;
        let result = match method {
            "initialize" => {
                json!({"userAgent":"fixture", "codexHome":project, "platformFamily":"unix", "platformOs":"linux"})
            }
            "model/list" => json!({"data":[{"id":"fixture-model", "modelProvider":"openai"}]}),
            "collaborationMode/list" | "skills/list" | "thread/list" => json!({"data":[]}),
            "thread/read" | "thread/resume" | "thread/fork" | "thread/start" => {
                ephemeral = request["params"]["ephemeral"].as_bool().unwrap_or(false);
                let mut state = state.lock().expect("test lock should not be poisoned");
                if method != "thread/read" && !ephemeral {
                    state.main = Some(
                        peer.reader
                            .get_ref()
                            .try_clone()
                            .expect("clone peer socket"),
                    );
                }
                json!({"thread":{"id":if ephemeral {"title-thread"} else {"main-thread"}, "cwd":project, "name":state.name, "turns":[]}})
            }
            "account/read" => json!({"account":null}),
            "thread/goal/get" => json!({"goal":null}),
            "turn/start" => json!({"turn":{"id":"turn-1", "status":"inProgress"}}),
            "thread/queue/add" => json!({"queuedSubmission": {
                "id":"queued-1", "clientUserMessageId":request["params"]["clientUserMessageId"],
                "input":request["params"]["input"]
            }}),
            "thread/name/set" | "set_session_name" => {
                let mut state = state.lock().expect("test lock should not be poisoned");
                failure = state.reject_rename;
                if !failure {
                    state.name = request["params"]["name"]
                        .as_str()
                        .or(request["name"].as_str())
                        .map(str::to_owned);
                }
                json!({})
            }
            "get_state" => {
                let state = state.lock().expect("test lock should not be poisoned");
                json!({"sessionId":"main-thread", "sessionFile":project.join("main.jsonl"),
                    "sessionName":state.name, "isStreaming":false, "isCompacting":false,
                    "autoCompactionEnabled":true, "messageCount":state.messages, "pendingMessageCount":0})
            }
            "get_entries" => json!({"entries":[], "leafId":null}),
            "get_messages" => json!({"messages":[]}),
            "get_available_models" => json!({"models":[]}),
            "get_available_thinking_levels" => json!({"levels":["off"]}),
            "get_commands" => json!({"commands":[]}),
            "get_modes" => json!({"modes":[]}),
            "set_follow_up_mode" => {
                assert_eq!(request["mode"], "all");
                json!({})
            }
            "set_steering_mode" | "prompt" | "abort" => json!({}),
            "get_session_stats" => {
                json!({"tokens":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0}})
            }
            _ => panic!("unhandled fixture request: {request}"),
        };
        if peer.backend == Backend::Pi {
            write(
                peer.reader.get_mut(),
                json!({"type":"response", "id":request["id"], "command":method,
                "success":!failure, "data":result, "error":if failure {Some("rename denied")} else {None}}),
            );
        } else if failure {
            write(
                peer.reader.get_mut(),
                json!({"id":request["id"], "error":{"code":-32000,"message":"rename denied"}}),
            );
        } else {
            peer.reply(&request, result);
        }
        if matches!(method, "turn/start" | "thread/queue/add") {
            let failed = state.lock().expect("fixture state").fail_turn;
            let text = if ephemeral {
                let Some(title) = title_output(&state, &stop) else {
                    return;
                };
                title
            } else {
                "Done".into()
            };
            let id = if ephemeral {
                "title-thread"
            } else {
                "main-thread"
            };
            for (method, params) in [
                (
                    "turn/started",
                    json!({"threadId":id,"turn":{"id":"turn-1","status":"inProgress"}}),
                ),
                (
                    "item/completed",
                    json!({"threadId":id,"item":{"id":"answer","type":"agentMessage","text":text}}),
                ),
                (
                    "turn/completed",
                    json!({"threadId":id,"turn":{"id":"turn-1",
                        "status":if failed {"failed"} else {"completed"}}}),
                ),
            ] {
                if method == "item/completed" {
                    write(
                        peer.reader.get_mut(),
                        json!({"method":"item/started", "params": {
                            "threadId":id, "item": {"id":"queued-user", "type":"userMessage",
                                "clientId":request["params"]["clientUserMessageId"],
                                "content":request["params"]["input"]}
                        }}),
                    );
                }
                write(
                    peer.reader.get_mut(),
                    json!({"method":method,"params":params}),
                );
            }
        } else if method == "prompt" {
            state
                .lock()
                .expect("test lock should not be poisoned")
                .messages += 2;
            let user = json!({"role":"user", "content":request["message"]});
            write(
                peer.reader.get_mut(),
                json!({"type":"message_start", "message":user}),
            );
            write(
                peer.reader.get_mut(),
                json!({"type":"message_end", "message":user}),
            );
            write(peer.reader.get_mut(), json!({"type":"agent_start"}));
            write(
                peer.reader.get_mut(),
                json!({"type":"agent_end","messages":[]}),
            );
            write(peer.reader.get_mut(), json!({"type":"agent_settled"}));
        }
    }
}

struct Scenario {
    owner: RuntimeOwner,
    incoming_events: mpsc::Receiver<RuntimeEvent>,
    events: Vec<RuntimeEvent>,
    backend: ProtocolPeer,
}

impl Scenario {
    fn new(harness: Backend, name: Option<&str>, resume: bool) -> Self {
        let backend = ProtocolPeer::start();
        backend
            .state
            .lock()
            .expect("test lock should not be poisoned")
            .name = name.map(str::to_owned);
        let project = std::env::current_dir().expect("fixture directory");
        crate::agents::set_test_project_environment(&project, std::env::vars_os().collect());
        fs::write(project.join("main.jsonl"), "").expect("write fixture session");
        let (mut owner, incoming_events) = owner_without_process(project.clone());
        owner.harness = harness.into();
        owner.state = Some(owner.host.state_store().expect("open fixture store"));
        owner.process_command = AgentLaunchConfig {
            program: project.join("pi"),
            session_locator_root: Some(project.join("locators")),
            ..AgentLaunchConfig::default()
        };
        let path = if harness == Backend::Pi {
            project.join("main.jsonl")
        } else {
            project
                .join("locators")
                .join(harness.as_str())
                .join("main-thread")
        };
        owner.start_process(resume.then_some(path));
        let mut scenario = Self {
            owner,
            incoming_events,
            events: Vec::new(),
            backend,
        };
        scenario.until(|s| s.owner.startup_state_loaded && s.owner.startup_history_loaded);
        scenario
    }

    fn rename(&mut self, sequence: u64, name: &str) {
        let session = SessionSummary::from_cached_for_harness(
            "main-thread".into(),
            self.owner.harness.unwrap(),
            self.owner.active_session.clone().unwrap(),
            self.owner.project.clone(),
            self.name().unwrap_or_default().into(),
            String::new(),
            String::new(),
            None,
            SystemTime::now(),
            1,
            Default::default(),
            false,
            false,
            String::new(),
        );
        self.owner.owns_session_catalog = false;
        self.owner
            .apply_command(RuntimeCommand::RenameSession(RenameRequest {
                session: Box::new(session),
                sequence,
                name: name.into(),
            }));
    }

    fn pump(&mut self) {
        while let Some(event) = self.owner.process.as_mut().and_then(|p| p.poll()) {
            self.owner.apply_process_item(event);
        }
        self.owner.send_resumed_commands();
        self.events.extend(self.incoming_events.try_iter());
    }

    fn until(&mut self, matches: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + WAIT;
        loop {
            self.pump();
            if matches(self) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{} runtime did not reach expected state: {}; transcript: {:?}",
                self.owner.harness.map(Backend::as_str).unwrap_or(""),
                self.owner.snapshot.status,
                self.owner
                    .snapshot
                    .conversation
                    .items
                    .iter()
                    .map(|item| &item.text)
                    .collect::<Vec<_>>()
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn prompt(&mut self) {
        let submission = uuid::Uuid::new_v4().to_string();
        self.owner.send_prompt_for_submission(
            submission.clone(),
            format!(
                "session:{}",
                self.owner
                    .active_session
                    .as_ref()
                    .expect("active session")
                    .display()
            ),
            PromptMode::Normal,
            "Inspect this archive".into(),
            Vec::new(),
            false,
        );
        // Earlier CLI commands can still have results waiting in incoming_events.
        let outcome = |s: &Self| {
            s.events.iter().find_map(|event| match event {
                RuntimeEvent::PromptResult {
                    submission_id: Some(id),
                    outcome,
                    ..
                } if id == &submission => Some(*outcome),
                _ => None,
            })
        };
        self.until(|s| outcome(s).is_some());
        assert_eq!(
            outcome(self),
            Some(crate::agents::PromptOutcome::Accepted),
            "{} fixture prompt was rejected: {}",
            self.owner.harness.map(Backend::as_str).unwrap_or(""),
            self.owner.snapshot.status
        );
        self.until(|s| !s.owner.normal_prompt_in_flight && !s.owner.snapshot.conversation.running);
    }

    fn generate(&mut self) {
        self.prompt();
        self.until(|s| {
            s.backend
                .state
                .lock()
                .expect("test lock should not be poisoned")
                .title_requests
                == 1
        });
    }

    fn title_result(&mut self) -> SessionTitleResult {
        self.backend
            .state
            .lock()
            .expect("test lock should not be poisoned")
            .release_title = true;
        self.owner
            .title_generation
            .receiver
            .recv_timeout(WAIT)
            .expect("real title process must finish")
    }

    fn finish_title(&mut self) {
        let result = self.title_result();
        assert!(
            result.result.is_ok(),
            "title fixture failed: {:?}",
            result.result
        );
        self.owner.apply_generated_session_title(result);
        self.pump();
    }

    fn cached_titles(&mut self) -> Vec<String> {
        self.events
            .drain(..)
            .filter_map(|event| match event {
                RuntimeEvent::SessionMetadata(metadata) => Some(
                    self.owner
                        .state
                        .as_mut()
                        .expect("state store")
                        .with(|store| store.update_session_metadata(&metadata))
                        .expect("save session metadata")
                        .title,
                ),
                RuntimeEvent::SessionRenameConfirmed(request) => {
                    self.owner
                        .apply_command(RuntimeCommand::CommitSessionRename(request));
                    None
                }
                _ => None,
            })
            .collect()
    }

    fn name(&self) -> Option<&str> {
        self.owner
            .active_snapshot()
            .session
            .as_ref()
            .and_then(|s| s.session_name.as_deref())
    }
}

impl Drop for Scenario {
    fn drop(&mut self) {
        if let Some(mut process) = self.owner.process.take() {
            let _ = process.close();
        }
    }
}

#[test]
fn fresh_sessions_generate_and_persist_one_title() {
    isolated_title("fresh_sessions_generate_and_persist_one_title", || {
        for harness in [Backend::Pi, Backend::Codex, Backend::Cursor] {
            let mut s = Scenario::new(harness, None, false);
            s.generate();
            s.finish_title();
            s.until(|s| {
                s.backend
                    .state
                    .lock()
                    .expect("test lock should not be poisoned")
                    .name
                    .as_deref()
                    == Some(GENERATED)
                    && s.name() == Some(GENERATED)
            });
            assert_eq!(s.name(), Some(GENERATED), "{harness}");
            assert_eq!(s.backend.rename_requests(), [GENERATED]);
            assert_eq!(
                s.cached_titles().last().map(String::as_str),
                Some(GENERATED)
            );
            s.prompt();
            assert_eq!(
                s.backend
                    .state
                    .lock()
                    .expect("test lock should not be poisoned")
                    .title_requests,
                1
            );
            assert!(!s.owner.title_generation.in_flight);
        }
    });
}

#[test]
fn waking_existing_sessions_does_not_generate_titles() {
    isolated_title("waking_existing_sessions_does_not_generate_titles", || {
        for harness in [Backend::Pi, Backend::Codex, Backend::Cursor] {
            for name in [None, Some("Keep existing title")] {
                let mut s = Scenario::new(harness, name, true);
                s.prompt();
                assert!(
                    !s.owner.title_generation.in_flight,
                    "{harness} resumed session started generation"
                );
                assert_eq!(
                    s.backend
                        .state
                        .lock()
                        .expect("test lock should not be poisoned")
                        .title_requests,
                    0
                );
                assert!(s.backend.rename_requests().is_empty());
            }
        }
    });
}

#[test]
fn codex_resume_preserves_backend_title() {
    isolated_title("codex_resume_preserves_backend_title", || {
        let s = Scenario::new(Backend::Codex, Some("Keep existing title"), true);
        assert_eq!(
            s.name(),
            Some("Keep existing title"),
            "resume response name must reach runtime state"
        );
    });
}

#[test]
fn codex_native_title_wins_over_pending_generation() {
    isolated_title("codex_native_title_wins_over_pending_generation", || {
        let mut s = Scenario::new(Backend::Codex, None, false);
        s.generate();
        {
            let mut backend = s
                .backend
                .state
                .lock()
                .expect("test lock should not be poisoned");
            backend.name = Some("Native title".into());
            write(
                backend.main.as_mut().expect("main peer"),
                json!({"method":"thread/name/updated", "params":{"threadId":"main-thread","threadName":"Native title"}}),
            );
            write(
                backend.main.as_mut().expect("main peer"),
                json!({"method":"turn/started", "params":{"threadId":"main-thread","turn":{"id":"native-turn","status":"inProgress"}}}),
            );
        }
        s.until(|s| s.owner.snapshot.conversation.running);
        s.finish_title();
        assert!(
            s.backend.rename_requests().is_empty(),
            "generated title overwrote a native title: {:?}",
            s.backend.rename_requests()
        );
        assert_eq!(s.name(), Some("Native title"));
    });
}

fn rejected_rename(harness: Backend) {
    let mut s = Scenario::new(harness, None, false);
    s.generate();
    s.backend
        .state
        .lock()
        .expect("test lock should not be poisoned")
        .reject_rename = true;
    s.finish_title();
    s.until(|s| {
        s.owner
            .snapshot
            .conversation
            .items
            .iter()
            .any(|item| item.text.contains("rename denied"))
    });
    assert_eq!(s.backend.rename_requests(), [GENERATED]);
    assert_eq!(
        s.backend
            .state
            .lock()
            .expect("test lock should not be poisoned")
            .name,
        None
    );
    let cached_titles = s.cached_titles();
    assert!(
        !cached_titles.iter().any(|title| title == GENERATED),
        "{harness} cached a title the backend rejected: {cached_titles:?}"
    );
    assert_eq!(s.name(), None);
}

#[test]
fn pi_failed_rename_does_not_publish_generated_title() {
    isolated_title("pi_failed_rename_does_not_publish_generated_title", || {
        rejected_rename(Backend::Pi)
    });
}

#[test]
fn codex_failed_rename_does_not_publish_generated_title() {
    isolated_title(
        "codex_failed_rename_does_not_publish_generated_title",
        || rejected_rename(Backend::Codex),
    );
}

#[test]
fn manual_rename_wins_over_pending_generation() {
    isolated_title("manual_rename_wins_over_pending_generation", || {
        for harness in [Backend::Pi, Backend::Codex, Backend::Cursor] {
            let mut s = Scenario::new(harness, None, false);
            s.generate();
            s.rename(1, "My title");
            s.until(|s| {
                s.backend
                    .state
                    .lock()
                    .expect("test lock should not be poisoned")
                    .name
                    .as_deref()
                    == Some("My title")
            });
            s.finish_title();
            assert_eq!(s.backend.rename_requests(), ["My title"], "{harness}");
        }
    });
}

#[test]
fn replaced_process_rejects_late_generated_title() {
    isolated_title("replaced_process_rejects_late_generated_title", || {
        for harness in [Backend::Pi, Backend::Codex] {
            let mut s = Scenario::new(harness, None, false);
            s.generate();
            s.owner.reset_process_runtime();
            s.finish_title();
            assert!(s.backend.rename_requests().is_empty(), "{harness}");
        }
    });
}

#[test]
fn empty_generator_output_does_not_rename_session() {
    isolated_title("empty_generator_output_does_not_rename_session", || {
        for harness in [Backend::Pi, Backend::Codex] {
            let mut s = Scenario::new(harness, None, false);
            s.backend
                .state
                .lock()
                .expect("test lock should not be poisoned")
                .empty_title = true;
            s.generate();
            let result = s.title_result();
            assert!(result.result.is_err(), "empty title should fail validation");
            s.owner.apply_generated_session_title(result);
            assert!(s.backend.rename_requests().is_empty(), "{harness}");
            assert_eq!(s.name(), None);
        }
    });
}

#[test]
fn backend_named_new_codex_session_does_not_start_another_title() {
    isolated_title(
        "backend_named_new_codex_session_does_not_start_another_title",
        || {
            let mut s = Scenario::new(Backend::Codex, Some("Backend supplied title"), false);
            s.prompt();
            assert!(
                !s.owner.title_generation.in_flight,
                "thread/start already supplied a name, but Farcaster started another title request"
            );
            assert!(s.backend.rename_requests().is_empty());
        },
    );
}

#[test]
fn pi_backend_title_wins_over_pending_generation() {
    isolated_title("pi_backend_title_wins_over_pending_generation", || {
        let mut s = Scenario::new(Backend::Pi, None, false);
        s.generate();
        s.backend
            .state
            .lock()
            .expect("test lock should not be poisoned")
            .name = Some("Backend title".into());
        s.owner.send(SessionCommand::LoadState);
        s.until(|s| s.name() == Some("Backend title"));
        s.finish_title();
        assert!(s.backend.rename_requests().is_empty());
        assert_eq!(s.name(), Some("Backend title"));
    });
}

#[test]
fn forks_do_not_generate_replacement_titles() {
    isolated_title("forks_do_not_generate_replacement_titles", || {
        for harness in [Backend::Pi, Backend::Codex] {
            let mut s = Scenario::new(harness, None, true);
            let source = s.owner.active_session.clone().expect("active session");
            s.owner.start_process_from(None, Some(source), false);
            s.until(|s| s.owner.startup_state_loaded && s.owner.startup_history_loaded);
            s.prompt();
            assert!(
                !s.owner.title_generation.in_flight,
                "{harness} fork started title inference"
            );
            assert_eq!(
                s.backend
                    .state
                    .lock()
                    .expect("test lock should not be poisoned")
                    .title_requests,
                0
            );
            assert!(s.backend.rename_requests().is_empty());
        }
    });
}

#[test]
fn rejected_manual_rename_preserves_live_title() {
    isolated_title("rejected_manual_rename_preserves_live_title", || {
        for harness in [Backend::Pi, Backend::Codex] {
            let mut s = Scenario::new(harness, Some("Saved"), true);
            s.backend.state.lock().unwrap().reject_rename = true;
            s.rename(7, "Rejected");
            assert_eq!(s.name(), Some("Saved"));
            s.until(|s| {
                s.events.iter().any(|event| {
                    matches!(event,
                        RuntimeEvent::SessionRenameResult { sequence: 7, result: Err(message), .. }
                            if message.contains("rename denied")
                    )
                })
            });
            assert_eq!(s.name(), Some("Saved"));
            assert!(!s.cached_titles().iter().any(|title| title == "Rejected"));
            s.backend.state.lock().unwrap().reject_rename = false;
            s.rename(8, "Accepted");
            // A concurrent refresh failure must not discard the request ID.
            s.owner
                .apply_process_item(SessionEvent::Response(agents::SessionResponse::failure(
                    Some("refresh".into()),
                    agents::SessionOperation::LoadState,
                    "unrelated".into(),
                )));
            assert_eq!(s.owner.idle_retirement.renames.len(), 1);
            s.until(|s| {
                s.events.iter().any(|event| {
                    matches!(event, RuntimeEvent::SessionRenameConfirmed(request) if request.sequence == 8)
                })
            });
            s.cached_titles();
            assert!(s.incoming_events.try_iter().any(|event| matches!(event,
                RuntimeEvent::SessionRenameResult { sequence: 8, result: Ok(row), .. }
                    if row.title == "Accepted"
            )));
            assert_eq!(s.name(), Some("Accepted"));
        }
    });
}

#[test]
fn reverse_live_rename_replies_keep_the_latest_saved_title() {
    isolated_title(
        "reverse_live_rename_replies_keep_the_latest_saved_title",
        || {
            let mut s = Scenario::new(Backend::Pi, Some("Saved"), true);
            // A resume can publish the old name before the catalog actor
            // gets a chance to persist the metadata.
            s.owner.send_session_metadata();
            s.rename(1, "First");
            s.rename(2, "Second");
            for sequence in [2, 1] {
                let id = s
                    .owner
                    .idle_retirement
                    .renames
                    .iter()
                    .find(|(_, request)| request.sequence == sequence)
                    .unwrap()
                    .0
                    .clone();
                s.owner.apply_process_item(SessionEvent::Response(
                    agents::SessionResponse::success(
                        Some(id),
                        agents::SessionResponsePayload::Rename,
                    ),
                ));
            }
            assert_eq!(s.name(), Some("Second"));
            s.events.extend(s.incoming_events.try_iter());
            s.cached_titles();
            let rows = s
                .owner
                .state
                .as_ref()
                .unwrap()
                .with(|store| store.cached_sessions(""))
                .unwrap();
            assert_eq!(
                rows.iter()
                    .find(|row| row.id == "main-thread")
                    .unwrap()
                    .title,
                "Second"
            );
            assert!(s.owner.idle_retirement.renames.is_empty());
        },
    );
}

#[test]
fn live_renames_wait_together_for_pending_model_selection() {
    isolated_title(
        "live_renames_wait_together_for_pending_model_selection",
        || {
            let mut s = Scenario::new(Backend::Pi, Some("Saved"), true);
            s.owner.startup_history_loaded = false;
            s.rename(1, "First");
            s.owner.startup_history_loaded = true;
            s.owner
                .pending_session_controls
                .model_sent("selection".into(), ("test".into(), "model".into()));
            s.rename(2, "Second");
            assert!(s.owner.idle_retirement.renames.is_empty());
            s.owner.pending_session_controls = Default::default();
            s.until(|s| s.backend.rename_requests().len() == 2);
            assert_eq!(s.backend.rename_requests(), ["First", "Second"]);
        },
    );
}
