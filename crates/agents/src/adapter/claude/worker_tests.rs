use super::*;
use crate::Backend;
use std::thread;
use std::time::{Duration, Instant};

const FIXTURES: &str =
    include_str!("../../../../../crates/claude-sdk-types/fixtures/protocol.json");
const TEST_SESSION_ID: &str = "00000000-0000-4000-8000-000000000001";

fn mcp_confirmation_frame() -> Value {
    json!({"type":"control_request","request_id":"mcp-confirmation","request":{
        "subtype":"elicitation","mcp_server_name":"desktop-tools",
        "message":"Allow Computer Use to use Farcaster?", "mode":"form",
        "requested_schema":{"type":"object","properties":{}},
        "_meta":{"persist":["session","always"]}
    }})
}

#[test]
fn mcp_confirmation_round_trip_requires_the_user_and_keeps_each_outcome() {
    for (value, cancel, action, persistence) in [
        (
            Some("Allow for this session"),
            false,
            "accept",
            Some("session"),
        ),
        (Some("Always allow"), false, "accept", Some("always")),
        (Some("Decline"), false, "decline", None),
        (Some("Always allow"), true, "cancel", None),
    ] {
        let (directory, command) = setup();
        let mut session = session(&command, directory.path());
        session
            .receive(decode(mcp_confirmation_frame()).expect("native elicitation"))
            .expect("receive");
        let events = until(&mut session, |event| {
            matches!(event, WorkerEvent::NeedsInput(_))
        });
        let Some(WorkerEvent::NeedsInput(input)) = events.last() else {
            panic!("missing MCP approval")
        };
        assert!(
            input
                .prompt
                .contains("Allow Computer Use to use Farcaster?")
        );
        assert!(input.prompt.contains("desktop-tools"));
        assert_eq!(
            input.options,
            ["Decline", "Allow for this session", "Always allow"]
        );
        let path = directory.path().join("claude-fixture.requests");
        assert!(
            !std::fs::read_to_string(&path)
                .expect("requests")
                .contains("mcp-confirmation")
        );
        session
            .respond(WorkerInputResponse {
                id: input.id.clone(),
                value: value.map(str::to_owned),
                cancel,
            })
            .expect("user reply");
        let requests = requests_until(&path, "mcp-confirmation");
        let reply = requests
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .find(|frame| frame["response"]["request_id"] == "mcp-confirmation")
            .expect("native response");
        let mut expected = json!({
            "action":action,"content":if action == "accept" { json!({}) } else { Value::Null }
        });
        if let Some(persistence) = persistence {
            expected["_meta"] = json!({"persist":persistence});
        }
        assert_eq!(reply["response"]["response"], expected);
        assert!(session.permissions.is_empty());
        session.close().expect("close fixture");
    }
}

#[test]
fn mcp_confirmation_cancellation_removes_the_dialog_and_ignores_late_answers() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .receive(decode(mcp_confirmation_frame()).expect("native elicitation"))
        .expect("receive");
    until(&mut session, |event| {
        matches!(event, WorkerEvent::NeedsInput(_))
    });
    session
        .receive(
            decode(json!({"type":"control_cancel_request","request_id":"mcp-confirmation"}))
                .expect("native cancel"),
        )
        .expect("cancel");
    assert!(
        matches!(session.poll(),Some(WorkerEvent::InputResolved {id}) if id == "mcp-confirmation")
    );
    session.process.close().expect("close transport");
    session
        .respond(WorkerInputResponse {
            id: "mcp-confirmation".into(),
            value: Some("Allow".into()),
            cancel: false,
        })
        .expect("ignore stale answer");
    session.close().expect("close fixture");
}

#[test]
fn closed_session_still_observes_native_process_exit() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session.closed = true;
    assert!(session.poll().is_none());
    assert!(!session.has_exited());
    session.process.close().expect("close fixture process");
    assert!(session.poll().is_none());
    assert!(session.has_exited());
}

#[test]
fn cancellation_receipt_settles_only_the_named_active_prompt() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .send("hold".into(), WorkerSendMode::Prompt)
        .expect("test operation should succeed");
    let active = session
        .active_uuid
        .clone()
        .expect("test operation should succeed");
    for (request, cancelled, settled) in [
        ("wrong", "another-prompt", false),
        ("right", active.as_str(), true),
    ] {
        session.interrupts.insert(
            request.into(),
            Interrupt {
                prompt_uuid: active.clone(),
                purpose: InterruptPurpose::Abort,
            },
        );
        session
            .receive(
                decode(json!({"type":"control_response","response":{
                    "subtype":"success","request_id":request,
                    "response":{"still_queued":[],"cancelled":[cancelled]}
                }}))
                .expect("test operation should succeed"),
            )
            .expect("test operation should succeed");
        assert_eq!(!session.active, settled);
    }
    assert_eq!(
        session
            .events
            .pending
            .iter()
            .filter(|event| matches!(event, WorkerEvent::Settled { .. }))
            .count(),
        1
    );
    session.close().expect("test operation should succeed");
}

#[test]
fn interrupted_result_settles_but_real_execution_errors_fail() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    for (reason, stopped) in [
        ("aborted_streaming", true),
        ("aborted_tools", true),
        ("api_error", false),
    ] {
        session
            .send("hold".into(), WorkerSendMode::Prompt)
            .expect("test operation should succeed");
        session.events.pending.clear();
        let mut result = fixture("SDKResultSuccess");
        result["subtype"] = json!("error_during_execution");
        result["is_error"] = json!(true);
        result["errors"] = json!(["execution stopped"]);
        result["terminal_reason"] = json!(reason);
        session
            .receive(decode(result).expect("test operation should succeed"))
            .expect("test operation should succeed");
        assert_eq!(
            session
                .events
                .pending
                .iter()
                .any(|event| matches!(event, WorkerEvent::Settled { .. })),
            stopped
        );
        assert_eq!(
            session
                .events
                .pending
                .iter()
                .any(|event| matches!(event, WorkerEvent::Failed(_))),
            !stopped
        );
    }
    session.close().expect("test operation should succeed");
}

fn fixture(name: &str) -> Value {
    serde_json::from_str::<Vec<Value>>(FIXTURES)
        .expect("test operation should succeed")
        .into_iter()
        .find(|fixture| fixture["rust_type"] == name)
        .expect("test operation should succeed")["value"]
        .clone()
}

const SCRIPT: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$0.args"
reply() { printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":%s}}\n' "$id" "$1"; }
turn() { sed "s/\"uuid\":\"[^\"]*\"/\"uuid\":\"$uuid\"/g" "$0.turn"; }
printf '%s\n' '{"type":"command_lifecycle"}'
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$0.requests"
  id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
  case "$line" in
    *'"subtype":"initialize"'*) reply '{"commands":[],"agents":[],"output_style":"default","available_output_styles":["default"],"models":[{"value":"fixture","displayName":"Fixture","description":"test","supportsEffort":true,"supportedEffortLevels":["low","high"]}],"account":{}}' ;;
    *'"subtype":"interrupt"'*) reply '{}'; cat "$0.result" ;;
    *'"type":"control_request"'*) reply '{}' ;;
    *'"type":"control_response"'*) printf '%s\n' '{"type":"command_lifecycle"}'; turn; cat "$0.result" ;;
    *'"type":"user"'*)
      uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
      case "$line" in
        *'hold'*) ;;
        *'crash'*) exit 7 ;;
        *) printf '%s\n' '{"type":"control_request","request_id":"permission","request":{"subtype":"can_use_tool","tool_name":"Read","input":{"file_path":905},"tool_use_id":"tool-1"}}' ;;
      esac ;;
    *) exit 2 ;;
  esac
done
"#;

fn setup() -> (tempfile::TempDir, AgentLaunchConfig) {
    let directory = tempfile::tempdir().expect("test operation should succeed");
    let script = directory.path().join("claude-fixture");
    std::fs::write(&script, SCRIPT).expect("test operation should succeed");
    let mut result = fixture("SDKResultSuccess");
    result["result"] = json!("fixture ok");
    result["session_id"] = json!(TEST_SESSION_ID);
    std::fs::write(script.with_extension("result"), format!("{result}\n"))
        .expect("test operation should succeed");
    let mut assistant = fixture("SDKAssistantMessage");
    assistant["session_id"] = json!(TEST_SESSION_ID);
    let tool = assistant["message"]["content"][0].clone();
    assistant["message"]["content"] =
        json!([{"type":"text","text":"fixture ok","citations":null},tool]);
    let delta = json!({"type":"stream_event", "event":{"type":"content_block_delta","index":0,
        "delta":{"type":"text_delta","text":"fixture "}}, "uuid":"delta", "session_id":TEST_SESSION_ID, "parent_tool_use_id":null});
    let mut replay = fixture("SDKUserMessageReplay");
    replay["session_id"] = json!(TEST_SESSION_ID);
    std::fs::write(
        script.with_extension("turn"),
        format!("{delta}\n{assistant}\n{replay}\n"),
    )
    .expect("test operation should succeed");
    let mut command = AgentLaunchConfig::test_script(&script, Vec::new());
    command.access_mode = HarnessAccessMode::Sandboxed;
    (directory, command)
}

fn session(command: &AgentLaunchConfig, project: &Path) -> ClaudeSession {
    let caller = CallerRegistry::shared().issue(
        project,
        CallerProfile {
            backend: BACKEND,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    let id = TEST_SESSION_ID;
    let process = Process::spawn(command, project, id, SessionOptions::default(), None)
        .expect("test operation should succeed");
    attach(process, caller, id, command.access_mode, None, None)
        .expect("test operation should succeed")
        .0
}

#[test]
fn sandbox_startup_rejection_does_not_create_a_session() {
    let (directory, mut command) = setup();
    let script = &command.prefix_args[0];
    std::fs::write(script, r#"#!/bin/sh
IFS= read -r line
id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
printf '{"type":"control_response","response":{"subtype":"error","request_id":"%s","error":"Sandbox unavailable"}}\n' "$id"
exit 1
"#).unwrap();
    for access in [HarnessAccessMode::Sandboxed, HarnessAccessMode::Auto] {
        command.access_mode = access;
        let launch = SessionLaunch {
            harness: BACKEND,
            session_id: Some(TEST_SESSION_ID.into()),
            project: directory.path().to_owned(),
            start: SessionStart::New(None),
            wake: None,
            service_tier: None,
        };
        let error = spawn_main(&command, &launch)
            .err()
            .expect("startup must fail");
        assert!(error.contains("Sandbox unavailable"), "{error}");
    }
}

#[test]
fn worker_factory_resumes_the_saved_session_and_accepts_a_new_prompt() {
    let (directory, command) = setup();
    let script = command.prefix_args[0].clone();
    let factory = ClaudeWorkerFactory::new(command);
    let mut worker = factory
        .create(WorkerLaunch {
            harness_profile_id: None,
            slot: None,
            worker_id: "resumed-worker".into(),
            worker_name: "resumed".into(),
            project: directory.path().to_owned(),
            parent_session: "parent".into(),
            parent_worker_id: None,
            context: WorkerContext::Resume {
                session_locator: TEST_SESSION_ID.into(),
            },
            provider: None,
            model: None,
            effort: None,
            service_tier: None,
            access_mode: HarnessAccessMode::Sandboxed,
            app_proxy: None,
            ephemeral: false,
        })
        .expect("resume worker session");

    assert_eq!(
        worker.poll(),
        Some(WorkerEvent::SessionChanged {
            locator: TEST_SESSION_ID.into(),
        })
    );
    worker
        .send("after restart".into(), WorkerSendMode::Prompt)
        .expect("send after restart");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut prompt_started = false;
    while Instant::now() < deadline {
        if matches!(worker.poll(), Some(WorkerEvent::NeedsInput(_))) {
            prompt_started = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(
        prompt_started,
        "resumed worker did not execute the new prompt"
    );
    worker.close().expect("close resumed worker");

    let arguments =
        std::fs::read_to_string(format!("{script}.args")).expect("read resumed worker arguments");
    assert!(
        arguments
            .lines()
            .any(|argument| argument == format!("--resume={TEST_SESSION_ID}")),
        "{arguments}"
    );
    assert!(!arguments.lines().any(|argument| argument.contains("fork")));
    let requests = std::fs::read_to_string(format!("{script}.requests"))
        .expect("read resumed worker requests");
    assert!(requests.contains("after restart"), "{requests}");
}

fn until(
    session: &mut ClaudeSession,
    mut done: impl FnMut(&WorkerEvent) -> bool,
) -> Vec<WorkerEvent> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = Vec::new();
    while Instant::now() < deadline {
        if let Some(event) = session.poll() {
            let stop = done(&event);
            events.push(event);
            if stop {
                return events;
            }
        } else {
            thread::sleep(Duration::from_millis(5));
        }
    }
    panic!("Claude fixture did not reach expected state: {events:?}");
}

fn requests_until(path: &Path, needle: &str) -> String {
    requests_until_count(path, needle, 1)
}

fn requests_until_count(path: &Path, needle: &str, count: usize) -> String {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        let requests = std::fs::read_to_string(path).unwrap_or_default();
        if requests.matches(needle).count() >= count || Instant::now() >= deadline {
            return requests;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn cli_round_trip_streams_once_preserves_arguments_and_queues_turns() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .select_model(BACKEND.as_str(), "fixture")
        .expect("test operation should succeed");
    session
        .select_effort("high")
        .expect("test operation should succeed");
    assert!(session.select_effort("max").is_err());
    assert!(session.select_mode("bypassPermissions").is_err());
    session
        .select_mode("acceptEdits")
        .expect("test operation should succeed");
    session
        .send("hello".into(), WorkerSendMode::Prompt)
        .expect("test operation should succeed");
    session
        .send("second".into(), WorkerSendMode::Queue)
        .expect("test operation should succeed");
    for _ in 0..2 {
        let events = until(&mut session, |event| {
            matches!(event, WorkerEvent::NeedsInput(_))
        });
        let WorkerEvent::NeedsInput(input) = events.last().expect("test operation should succeed")
        else {
            unreachable!()
        };
        assert!(input.prompt.contains("905"));
        assert_eq!(input.options[0], "Deny");
        session
            .respond(WorkerInputResponse {
                id: input.id.clone(),
                value: Some("Allow".into()),
                cancel: false,
            })
            .expect("test operation should succeed");
        let events = until(&mut session, |event| {
            matches!(event, WorkerEvent::Settled { .. } | WorkerEvent::Failed(_))
        });
        assert!(
            matches!(events.last(),Some(WorkerEvent::Settled {output}) if output=="fixture ok"),
            "{events:?}"
        );
        let text = events
            .iter()
            .filter_map(|event| match event {
                WorkerEvent::Activity(WorkerActivity::TextDelta { delta, .. }) => {
                    Some(delta.as_str())
                }
                _ => None,
            })
            .collect::<String>();
        assert_eq!(text, "fixture ok");
        assert!(events.iter().any(|event|matches!(event,WorkerEvent::Activity(WorkerActivity::ToolStarted {args,metadata,..}) if args["file_path"]==905 && metadata.targets.is_empty())));
        assert!(events.iter().any(|event| matches!(
            event,
            WorkerEvent::Activity(WorkerActivity::ToolFinished { is_error: true, .. })
        )));
    }
    session.close().expect("test operation should succeed");
    let requests = std::fs::read_to_string(directory.path().join("claude-fixture.requests"))
        .expect("test operation should succeed");
    assert!(requests.contains("\"updatedInput\":{\"file_path\":905}"));
    assert!(requests.contains("\"effortLevel\":\"high\""));
}

#[test]
fn interrupt_drops_queue_and_process_exit_fails_once() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .send("hold".into(), WorkerSendMode::Prompt)
        .expect("test operation should succeed");
    session
        .send("not delivered".into(), WorkerSendMode::Queue)
        .expect("test operation should succeed");
    session.abort().expect("test operation should succeed");
    until(&mut session, |event| {
        matches!(event, WorkerEvent::Settled { .. })
    });
    assert!(session.queued.is_empty());
    session
        .send("crash".into(), WorkerSendMode::Prompt)
        .expect("test operation should succeed");
    until(&mut session, |event| {
        matches!(event, WorkerEvent::Failed(_))
    });
    assert!(session.closed);
    assert!(session.poll().is_none());
    assert!(
        session
            .send("retry".into(), WorkerSendMode::Prompt)
            .is_err()
    );
}

#[test]
fn cli_launch_and_image_envelopes_are_source_typed() {
    for (access, permission_mode) in [
        (HarnessAccessMode::Sandboxed, "--permission-mode=default"),
        (HarnessAccessMode::Auto, "--permission-mode=auto"),
        (
            HarnessAccessMode::Full,
            "--permission-mode=bypassPermissions",
        ),
    ] {
        let mut command = std::process::Command::new("claude");
        super::super::process::configure(
            &mut command,
            access,
            "id",
            SessionOptions {
                resume: true,
                ephemeral: true,
                ..Default::default()
            },
            None,
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_str().expect("test operation should succeed"))
            .collect::<Vec<_>>();
        assert!(args.contains(&"--resume=id"));
        assert!(args.contains(&"--no-session-persistence"));
        assert!(args.contains(&"--permission-prompt-tool"));
        assert!(args.contains(&permission_mode));
        let settings = args
            .windows(2)
            .find(|args| args[0] == "--settings")
            .unwrap()[1];
        let settings: serde_json::Value = serde_json::from_str(settings).unwrap();
        assert_eq!(
            settings["sandbox"]["enabled"],
            access != HarnessAccessMode::Full
        );
        assert_eq!(
            settings["sandbox"]["failIfUnavailable"],
            access != HarnessAccessMode::Full
        );
        assert!(!args.contains(&"--mcp-config"));
        assert_eq!(
            args.contains(&"--allow-dangerously-skip-permissions"),
            access == HarnessAccessMode::Full
        );
    }
    let message = prompt(
        "id",
        "see image",
        vec![crate::extensions::PromptImage::new(
            "YWJj".into(),
            "image/png".into(),
        )],
    )
    .expect("test operation should succeed");
    let value = serde_json::to_value(message).expect("test operation should succeed");
    assert_eq!(
        value["message"]["content"][1]["source"]["media_type"],
        "image/png"
    );
    assert!(
        prompt(
            "id",
            "image",
            vec![crate::extensions::PromptImage::new(
                "YWJj".into(),
                "image/svg+xml".into()
            )]
        )
        .is_err()
    );
    let (factories, _) = super::super::super::worker_factories(AgentLaunchConfig::default());
    assert!(factories.contains_key(&Backend::Claude));
    assert!("claude-acp".parse::<crate::Backend>().is_err());
}

#[test]
fn catalog_probe_and_main_resume_launch_without_sending_a_prompt() {
    let _mcp = crate::builtin_mcp::exclusive_for_test();
    let (directory, command) = setup();
    let metadata =
        load_configuration(&command, directory.path()).expect("test operation should succeed");
    assert_eq!(metadata.models[0]["id"], "fixture");
    let args = std::fs::read_to_string(directory.path().join("claude-fixture.args"))
        .expect("test operation should succeed");
    assert!(args.lines().any(|arg| arg == "--no-session-persistence"));
    assert!(!args.lines().any(|arg| arg == "--mcp-config"));
    let id = "00000000-0000-4000-8000-000000000001";
    let launch = SessionLaunch {
        harness: BACKEND,
        session_id: None,
        project: directory.path().into(),
        start: SessionStart::Resume(main_session::external_session_path(
            directory.path(),
            BACKEND,
            id,
        )),
        wake: None,
        service_tier: None,
    };
    let (mut worker, locator, _) =
        spawn_main(&command, &launch).expect("test operation should succeed");
    assert_eq!(locator, id);
    worker.close().expect("test operation should succeed");
    let args = std::fs::read_to_string(directory.path().join("claude-fixture.args"))
        .expect("test operation should succeed");
    assert!(args.lines().any(|arg| arg == format!("--resume={id}")));
    assert!(!args.lines().any(|arg| arg == "--no-session-persistence"));
    if super::super::super::farcaster_mcp::enabled() {
        assert!(args.lines().any(|arg| arg == "--mcp-config"));
        assert!(args.contains("farcaster-caller"));
    }
    let requests = std::fs::read_to_string(directory.path().join("claude-fixture.requests"))
        .expect("test operation should succeed");
    assert!(!requests.contains("\"type\":\"user\""));
}

#[test]
fn resumed_main_applies_saved_model_before_reporting_it() -> Result<(), String> {
    use crate::adapter::backend::BackendAdapter;
    use crate::{SessionCommand, SessionEvent, SessionResponsePayload};

    let (directory, mut command) = setup();
    let profile_id = uuid::Uuid::new_v4().to_string();
    command.profiles.replace(vec![crate::HarnessProfile {
        id: profile_id.clone(),
        name: "Resume fixture".into(),
        backend: BACKEND,
        executable: "sh".into(),
        data_directory: Some(directory.path().into()),
    }])?;
    command.profile_id = Some(profile_id);
    command.session_locator_root = Some(directory.path().join("locators"));
    let transcripts = directory.path().join("projects/workspace");
    std::fs::create_dir_all(&transcripts).map_err(|error| error.to_string())?;
    std::fs::write(
        transcripts.join(format!("{TEST_SESSION_ID}.jsonl")),
        format!(
            "{}\n",
            json!({
                "type":"assistant", "uuid":"saved-answer", "parentUuid":null,
                "message":{"role":"assistant", "model":"saved-model", "content":"Previous answer"}
            })
        ),
    )
    .map_err(|error| error.to_string())?;
    let launch = SessionLaunch {
        harness: BACKEND,
        session_id: None,
        project: directory.path().into(),
        start: SessionStart::Resume(main_session::external_session_path(
            &command.locator_root().unwrap(),
            BACKEND,
            TEST_SESSION_ID,
        )),
        wake: None,
        service_tier: None,
    };
    let mut transport = super::super::backend::ClaudeAdapter.spawn(&command, launch)?;
    transport.send(SessionCommand::LoadState)?;
    let Some(SessionEvent::Response(response)) = transport.poll() else {
        return Err("missing state response".into());
    };
    let SessionResponsePayload::LoadState(state) =
        response.result.map_err(|error| format!("{error:?}"))?
    else {
        return Err("unexpected state response".into());
    };
    assert_eq!(
        state.model.as_ref().map(|model| model.id.as_str()),
        Some("saved-model")
    );
    assert_eq!(
        state.thinking_level, None,
        "unknown effort must not become the first advertised effort"
    );
    transport.close()?;
    let requests = std::fs::read_to_string(directory.path().join("claude-fixture.requests"))
        .map_err(|error| error.to_string())?;
    let requests: Vec<Value> = requests
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()
        .map_err(|error| error.to_string())?;
    assert!(
        requests
            .iter()
            .any(|request| request["request"]["subtype"] == "set_model"
                && request["request"]["model"] == "saved-model")
    );
    assert!(!requests.iter().any(|request| request["type"] == "user"));
    Ok(())
}

#[test]
fn main_new_session_applies_selected_service_tier_at_launch() {
    let (directory, command) = setup();
    let launch = SessionLaunch {
        harness: BACKEND,
        session_id: None,
        project: directory.path().into(),
        start: SessionStart::New(None),
        wake: None,
        service_tier: Some("fast".into()),
    };
    let (mut worker, _, metadata) = spawn_main(&command, &launch).expect("launch Claude");
    assert_eq!(metadata.service_tier.as_deref(), Some("fast"));
    worker.close().expect("close Claude");
    let args = std::fs::read_to_string(directory.path().join("claude-fixture.args"))
        .expect("read launch args");
    let values = args.lines().collect::<Vec<_>>();
    let settings = values
        .windows(2)
        .find(|pair| pair[0] == "--settings")
        .expect("settings argument");
    let settings: Value = serde_json::from_str(settings[1]).expect("decode settings");
    assert_eq!(settings["fastMode"], true);
}

#[test]
fn cancelling_an_approval_denies_without_changing_tool_input() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .send("hello".into(), WorkerSendMode::Prompt)
        .expect("test operation should succeed");
    let events = until(&mut session, |event| {
        matches!(event, WorkerEvent::NeedsInput(_))
    });
    let WorkerEvent::NeedsInput(input) = events.last().expect("test operation should succeed")
    else {
        unreachable!()
    };
    session
        .respond(WorkerInputResponse {
            id: input.id.clone(),
            value: Some("Allow".into()),
            cancel: true,
        })
        .expect("test operation should succeed");
    until(&mut session, |event| {
        matches!(event, WorkerEvent::Settled { .. } | WorkerEvent::Failed(_))
    });
    session.close().expect("test operation should succeed");
    let requests = std::fs::read_to_string(directory.path().join("claude-fixture.requests"))
        .expect("test operation should succeed");
    assert!(requests.contains("\"behavior\":\"deny\""));
    assert!(!requests.contains("\"behavior\":\"allow\""));
}

#[test]
fn permission_modes_match_launch_access_and_exclude_plan() {
    for (access, initial) in [
        (HarnessAccessMode::Sandboxed, "default"),
        (HarnessAccessMode::Auto, "auto"),
        (HarnessAccessMode::Full, "bypassPermissions"),
    ] {
        let (directory, mut command) = setup();
        command.access_mode = access;
        let mut session = session(&command, directory.path());
        assert_eq!(session.modes[0]["id"], initial);
        assert!(session.select_mode("plan").is_err());
        let expected = if access == HarnessAccessMode::Auto {
            session.select_mode("default").expect("ask permissions");
            session.select_mode("auto").expect("restore auto mode");
            vec![json!("default"), json!("auto")]
        } else {
            assert!(session.select_mode("auto").is_err());
            Vec::new()
        };
        session.close().expect("close fixture session");
        let requests = std::fs::read_to_string(directory.path().join("claude-fixture.requests"))
            .expect("read fixture requests");
        let modes: Vec<Value> = requests
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).expect("parse fixture request"))
            .filter(|frame| frame["request"]["subtype"] == "set_permission_mode")
            .map(|frame| frame["request"]["mode"].clone())
            .collect();
        assert_eq!(modes, expected);
    }
}

#[test]
fn access_modes_preserve_claude_model_auto_support() {
    for support in [None, Some(false), Some(true)] {
        let (directory, command) = setup();
        let field = support
            .map(|value| format!(",\"supportsAutoMode\":{value}"))
            .unwrap_or_default();
        let script = SCRIPT.replace(
            "\"supportsEffort\":true",
            &format!("\"supportsEffort\":true{field}"),
        );
        std::fs::write(directory.path().join("claude-fixture"), script)
            .expect("test operation should succeed");
        let mut session = session(&command, directory.path());
        let model: crate::extensions::Model = serde_json::from_value(session.models[0].clone())
            .expect("test operation should succeed");
        let modes = crate::available_access_modes(BACKEND, Some(&model), None);
        assert_eq!(
            modes.contains(&HarnessAccessMode::Auto),
            support == Some(true)
        );
        assert!(modes.contains(&HarnessAccessMode::Sandboxed));
        assert!(modes.contains(&HarnessAccessMode::Full));
        session.close().expect("test operation should succeed");
    }
}

#[test]
fn only_fast_capable_claude_models_advertise_worker_tiers() {
    for (id, expected) in [
        ("claude-opus-5-5", vec!["standard", "fast"]),
        ("claude-sonnet-5", vec![]),
    ] {
        let (directory, command) = setup();
        let script = SCRIPT.replace("\"value\":\"fixture\"", &format!("\"value\":\"{id}\""));
        std::fs::write(directory.path().join("claude-fixture"), script).unwrap();
        let mut session = session(&command, directory.path());
        let model: crate::extensions::Model =
            serde_json::from_value(session.models[0].clone()).unwrap();
        assert_eq!(model.service_tiers, expected);
        session.close().unwrap();
    }
}

#[test]
fn claude_ack_uses_the_echoed_uuid_and_survives_queued_delivery() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .submit_prompt(
            "first".into(),
            "hold".into(),
            WorkerSendMode::Prompt,
            Vec::new(),
        )
        .expect("submit first prompt");
    let first = session.active_uuid.clone().expect("active prompt UUID");
    session
        .submit_prompt(
            "queued".into(),
            "hold".into(),
            WorkerSendMode::Queue,
            Vec::new(),
        )
        .expect("submit queued prompt");
    session.events.pending.clear();
    assert!(session.poll_prompt_ack().is_none());
    let mut echo = fixture("SDKUserMessageReplay");
    echo["session_id"] = json!(session.id);
    echo["uuid"] = json!("unrelated");
    session
        .receive(decode(echo.clone()).expect("decode echo"))
        .expect("receive echo");
    assert!(session.poll_prompt_ack().is_none());
    echo["uuid"] = json!(first);
    session
        .receive(decode(echo).expect("decode echo"))
        .expect("receive echo");
    assert_eq!(session.poll_prompt_ack(), Some(("first".into(), Ok(()))));
    assert!(matches!(
        session.events.pending.pop_front(),
        Some(WorkerEvent::Activity(
            WorkerActivity::InputDelivered { submission_id: Some(submission_id), .. }
        )) if submission_id == "first"
    ));
    assert!(session.poll_prompt_ack().is_none());
    session.abort().expect("abort session");
    assert!(matches!(session.poll_prompt_ack(), Some((id, Err(_))) if id == "queued"));
}

#[test]
fn handoff_and_completion_batch_equal_text_and_images_with_original_receipts() {
    queued_batch_round_trip(true);
    queued_batch_round_trip(false);
}

fn queued_batch_round_trip(interrupt: bool) {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .send(
            if interrupt { "hold" } else { "original" }.into(),
            WorkerSendMode::Prompt,
        )
        .expect("start original turn");
    let png = crate::extensions::PromptImage::new("YWJj".into(), "image/png".into());
    let jpeg = crate::extensions::PromptImage::new("ZGVm".into(), "image/jpeg".into());
    session
        .submit_prompt(
            "steer-1".into(),
            "same".into(),
            WorkerSendMode::Steer,
            vec![png.clone()],
        )
        .expect("queue steer");
    session
        .submit_prompt(
            "queue-1".into(),
            "same".into(),
            WorkerSendMode::Queue,
            vec![jpeg.clone()],
        )
        .expect("queue follow-up");
    if interrupt {
        session.apply_steering().expect("apply handoff");
    } else {
        let events = until(&mut session, |event| {
            matches!(event, WorkerEvent::NeedsInput(_))
        });
        let WorkerEvent::NeedsInput(input) = events.last().expect("input event") else {
            unreachable!()
        };
        session
            .respond(WorkerInputResponse {
                id: input.id.clone(),
                value: Some("Allow".into()),
                cancel: false,
            })
            .expect("respond to input");
    }
    until(&mut session, |event| {
        matches!(event, WorkerEvent::Settled { .. })
    });
    let events = until(&mut session, |event| {
        matches!(event, WorkerEvent::NeedsInput(_))
    });
    let WorkerEvent::NeedsInput(input) = events.last().expect("fixture permission") else {
        unreachable!()
    };
    session
        .respond(WorkerInputResponse {
            id: input.id.clone(),
            value: Some("Allow".into()),
            cancel: false,
        })
        .expect("finish handoff fixture");

    let events = until(&mut session, |event| {
        matches!(event, WorkerEvent::Settled { .. })
    });
    let deliveries = events
        .iter()
        .filter_map(|event| match event {
            WorkerEvent::Activity(WorkerActivity::InputDelivered {
                submission_id: Some(submission_id),
                mode,
                message,
                images,
                ..
            }) => Some((
                submission_id.clone(),
                *mode,
                message.clone(),
                images.clone(),
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        deliveries,
        [
            (
                "steer-1".into(),
                WorkerSendMode::Steer,
                "same".into(),
                vec![png]
            ),
            (
                "queue-1".into(),
                WorkerSendMode::Queue,
                "same".into(),
                vec![jpeg]
            ),
        ]
    );
    assert!(matches!(session.poll_prompt_ack(), Some((id, Ok(()))) if id == "steer-1"));
    assert!(matches!(session.poll_prompt_ack(), Some((id, Ok(()))) if id == "queue-1"));
    assert_eq!(session.poll_prompt_ack(), None);

    session.close().expect("close fixture");
    let requests = std::fs::read_to_string(directory.path().join("claude-fixture.requests"))
        .expect("read fixture requests");
    assert_eq!(requests.matches("\"type\":\"user\"").count(), 2);
    assert!(requests.contains("\"media_type\":\"image/png\""));
    assert!(requests.contains("\"media_type\":\"image/jpeg\""));
}

#[test]
fn second_escape_rejects_only_undispatched_handoff_inputs() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .send("hold".into(), WorkerSendMode::Prompt)
        .expect("start original turn");
    session
        .submit_prompt(
            "steer-1".into(),
            "never dispatched".into(),
            WorkerSendMode::Steer,
            Vec::new(),
        )
        .expect("queue steer");
    session.apply_steering().expect("first escape");
    let request_path = directory.path().join("claude-fixture.requests");
    let requests = requests_until(&request_path, "\"subtype\":\"interrupt\"");
    assert!(requests.contains("\"subtype\":\"interrupt\""));
    assert!(!requests.contains("never dispatched"));
    session.abort().expect("second escape");
    assert!(matches!(session.poll_prompt_ack(), Some((id, Err(_))) if id == "steer-1"));
    assert!(!session.handoff_pending);
    assert!(session.queued.is_empty());
    until(&mut session, |event| {
        matches!(event, WorkerEvent::Settled { .. })
    });
    for _ in 0..10 {
        let _ = session.poll();
    }
    session.close().expect("close fixture");
    let requests = std::fs::read_to_string(request_path).expect("read fixture requests");
    assert!(!requests.contains("never dispatched"));
    assert_eq!(requests.matches("\"subtype\":\"interrupt\"").count(), 1);
}

#[test]
fn aborting_dispatched_handoff_is_unknown_and_session_accepts_later_input() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .send("hold".into(), WorkerSendMode::Prompt)
        .expect("start original turn");
    session
        .submit_prompt(
            "steer-1".into(),
            "started handoff".into(),
            WorkerSendMode::Steer,
            Vec::new(),
        )
        .expect("queue steer");

    let mut old_result = fixture("SDKResultSuccess");
    old_result["session_id"] = json!(session.id);
    session
        .receive(decode(old_result).expect("old result frame"))
        .expect("finish old turn");
    session.events.pending.clear();
    session.handoff_pending = true;
    session.dispatch_handoff();
    let handoff_uuid = session.handoff_uuid.clone().expect("started handoff UUID");
    session.abort().expect("interrupt started handoff");

    let events = until(&mut session, |event| {
        matches!(
            event,
            WorkerEvent::PromptDeliveryUnknown { submission_id, .. }
                if submission_id == "steer-1"
        )
    });
    assert!(events.iter().any(|event| matches!(
        event,
        WorkerEvent::PromptDeliveryUnknown { submission_id, .. }
            if submission_id == "steer-1"
    )));
    assert_eq!(
        session.poll_prompt_ack(),
        None,
        "dispatch uncertainty is not rejection"
    );
    assert!(
        session.dispatched.contains_key(&handoff_uuid),
        "unknown delivery keeps its UUID correlation tombstone"
    );

    until(&mut session, |event| {
        matches!(event, WorkerEvent::Settled { .. })
    });
    session
        .submit_prompt(
            "later".into(),
            "later prompt".into(),
            WorkerSendMode::Prompt,
            Vec::new(),
        )
        .expect("submit after uncertain cancellation");
    let later_uuid = session.active_uuid.clone().expect("later prompt UUID");
    let mut late_old_echo = fixture("SDKUserMessageReplay");
    late_old_echo["session_id"] = json!(session.id);
    late_old_echo["uuid"] = json!(handoff_uuid);
    session
        .receive(decode(late_old_echo).expect("late old receipt"))
        .expect("reconcile late old receipt");
    assert!(matches!(session.poll_prompt_ack(), Some((id, Ok(()))) if id == "steer-1"));
    assert!(
        session.dispatched.contains_key(&later_uuid),
        "late old receipt must not consume the new prompt"
    );
    let events = until(&mut session, |event| {
        matches!(event, WorkerEvent::NeedsInput(_))
    });
    let WorkerEvent::NeedsInput(input) = events.last().expect("later permission") else {
        unreachable!()
    };
    session
        .respond(WorkerInputResponse {
            id: input.id.clone(),
            value: Some("Allow".into()),
            cancel: false,
        })
        .expect("finish later prompt");
    until(&mut session, |event| {
        matches!(event, WorkerEvent::Settled { .. })
    });
    assert!(matches!(session.poll_prompt_ack(), Some((id, Ok(()))) if id == "later"));
    session.close().expect("close fixture");
}

#[test]
fn failed_handoff_interrupt_does_not_suppress_second_escape_interrupt() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .send("hold".into(), WorkerSendMode::Prompt)
        .expect("start original turn");
    session
        .submit_prompt(
            "steer-1".into(),
            "cancel after failed interrupt".into(),
            WorkerSendMode::Steer,
            Vec::new(),
        )
        .expect("queue steer");
    session.apply_steering().expect("first escape");
    let first_request = session
        .interrupts
        .keys()
        .next()
        .expect("first interrupt request")
        .clone();
    session
        .receive(
            decode(json!({"type":"control_response","response":{
                "subtype":"error", "request_id":first_request,
                "error":"interrupt rejected"
            }}))
            .expect("interrupt error frame"),
        )
        .expect("handle interrupt error");
    assert!(!session.handoff_interrupt_pending());

    session.abort().expect("second escape");
    assert!(session.interrupts.values().any(|interrupt| {
        interrupt.purpose == InterruptPurpose::Abort
            && session.active_uuid.as_deref() == Some(&interrupt.prompt_uuid)
    }));
    assert!(matches!(session.poll_prompt_ack(), Some((id, Err(_))) if id == "steer-1"));

    let request_path = directory.path().join("claude-fixture.requests");
    let requests = requests_until_count(&request_path, "\"subtype\":\"interrupt\"", 2);
    assert_eq!(requests.matches("\"subtype\":\"interrupt\"").count(), 2);
    session.close().expect("close fixture");
}

#[test]
fn second_escape_retries_after_pending_handoff_interrupt_fails() {
    let (directory, command) = setup();
    let mut session = session(&command, directory.path());
    session
        .send("hold".into(), WorkerSendMode::Prompt)
        .expect("start original turn");
    session
        .submit_prompt(
            "steer-1".into(),
            "cancel while interrupt is pending".into(),
            WorkerSendMode::Steer,
            Vec::new(),
        )
        .expect("queue steer");
    session.apply_steering().expect("first escape");
    let first_request = session
        .interrupts
        .keys()
        .next()
        .expect("pending handoff interrupt")
        .clone();

    session.abort().expect("second escape before reply");
    assert_eq!(
        session.abort_waiting_on_handoff_interrupt.as_deref(),
        session.active_uuid.as_deref(),
        "abort intent must remain tied to the interrupted prompt"
    );
    assert!(matches!(session.poll_prompt_ack(), Some((id, Err(_))) if id == "steer-1"));
    assert_eq!(
        session.interrupts.len(),
        1,
        "first interrupt is still pending"
    );

    session
        .receive(
            decode(json!({"type":"control_response","response":{
                "subtype":"error", "request_id":first_request,
                "error":"interrupt rejected"
            }}))
            .expect("late interrupt error frame"),
        )
        .expect("retry deferred abort");
    assert!(session.abort_waiting_on_handoff_interrupt.is_none());
    assert!(session.interrupts.values().any(|interrupt| {
        interrupt.purpose == InterruptPurpose::Abort
            && session.active_uuid.as_deref() == Some(&interrupt.prompt_uuid)
    }));
    assert!(
        !session
            .events
            .pending
            .iter()
            .any(|event| matches!(event, WorkerEvent::RequestFailed { .. })),
        "a successful deferred abort supersedes the first interrupt error"
    );

    let request_path = directory.path().join("claude-fixture.requests");
    let requests = requests_until_count(&request_path, "\"subtype\":\"interrupt\"", 2);
    assert_eq!(requests.matches("\"subtype\":\"interrupt\"").count(), 2);
    session.close().expect("close fixture");
}

#[test]
fn main_session_applies_claude_steering_as_an_interrupting_handoff() {
    use crate::adapter::main_session::{MainSessionMetadata, WorkerSessionTransport};
    use crate::conversation::{ConversationState, TranscriptKind};
    use crate::extensions::{ExtensionUiResponse, PromptMode};
    use crate::{SessionCommand, SessionEvent, SessionTransport};

    let (directory, command) = setup();
    let mut claude = session(&command, directory.path());
    claude
        .send("hold".into(), WorkerSendMode::Prompt)
        .expect("start Claude turn");
    let mut transport = WorkerSessionTransport::new(
        std::path::Path::new("/locators"),
        BACKEND,
        "session-1".into(),
        Box::new(claude),
        MainSessionMetadata::default(),
        None,
    )
    .expect("Claude main-session bridge");

    let queued_id = transport
        .send(SessionCommand::Prompt {
            mode: PromptMode::Steer,
            message: "next task".into(),
            images: Vec::new(),
        })
        .expect("queue Claude steering");
    transport
        .send(SessionCommand::ApplySteering)
        .expect("apply Claude steering");

    let deadline = Instant::now() + Duration::from_secs(5);
    let mut settled = 0;
    let mut queue_accepted = false;
    let mut conversation = ConversationState::default();
    while (settled < 2 || !queue_accepted) && Instant::now() < deadline {
        match transport.poll() {
            Some(SessionEvent::Interaction(request)) => {
                let id = request.dialog_id().expect("fixture dialog id").to_owned();
                transport
                    .respond(ExtensionUiResponse::Value {
                        id,
                        value: "Allow".into(),
                    })
                    .expect("answer fixture permission");
            }
            Some(SessionEvent::Activity(event)) => {
                if event.value()["type"] == "agent_settled" {
                    settled += 1;
                }
                conversation.reduce(event.value());
            }
            Some(SessionEvent::Response(response))
                if response.id.as_deref() == Some(queued_id.as_str()) =>
            {
                queue_accepted = response.result.is_ok();
            }
            Some(SessionEvent::Failure(error)) => {
                panic!("Claude session failed after queued Enter: {error}")
            }
            Some(_) => {}
            None => thread::sleep(Duration::from_millis(5)),
        }
    }
    assert_eq!(settled, 2, "Claude should finish both queued turns");
    assert!(
        queue_accepted,
        "Claude should acknowledge the native handoff receipt"
    );
    assert!(conversation.queue.steering.is_empty());
    assert_eq!(
        conversation
            .items
            .iter()
            .filter(|item| item.kind == TranscriptKind::Assistant)
            .map(|item| item.complete_text())
            .collect::<Vec<_>>(),
        ["fixture ok", "fixture ok"],
        "the queued input must not split either assistant stream"
    );
    transport.close().expect("close Claude session");
    let requests = std::fs::read_to_string(directory.path().join("claude-fixture.requests"))
        .expect("read Claude fixture requests");
    assert!(requests.contains("next task"));
    assert!(requests.contains("\"subtype\":\"interrupt\""));
}
