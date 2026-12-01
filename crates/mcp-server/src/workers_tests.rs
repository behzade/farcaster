use super::*;

fn configured_profiles() -> crate::agents::WorkerProfiles {
    crate::agents::WorkerProfiles::from_saved(
        serde_json::from_str(include_str!("../../../tests/fixtures/worker_profiles.json"))
            .expect("configured test profiles"),
    )
    .expect("migrated test profiles")
}
use crate::agents::Backend;
use crate::agents::{CallerIdentity, CallerProfile};
use crate::agents::{WorkerEvent, WorkerLaunch, WorkerSession, WorkerSessionFactory};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};

struct Factory {
    launches: Arc<Mutex<Vec<WorkerLaunch>>>,
}
struct Session(CallerIdentity);
impl WorkerSessionFactory for Factory {
    fn create(&self, launch: WorkerLaunch) -> Result<Box<dyn WorkerSession>, String> {
        let identity = CallerRegistry::shared().issue_as_with_access(
            &launch.project,
            CallerProfile {
                backend: Backend::Codex,
                provider: launch.provider.clone(),
                model: launch.model.clone(),
                effort: launch.effort.clone(),
            },
            None,
            launch.worker_id.clone(),
            launch.worker_name.clone(),
            launch.parent_worker_id.clone(),
            launch.access_mode,
        )?;
        identity.set_harness_profile_id(launch.harness_profile_id.clone());
        identity.bind(format!("session-{}", launch.worker_id));
        self.launches
            .lock()
            .expect("test operation should succeed")
            .push(launch);
        Ok(Box::new(Session(identity)))
    }
}
impl WorkerSession for Session {
    fn send(&mut self, _: String, _: crate::agents::WorkerSendMode) -> Result<(), String> {
        Ok(())
    }
    fn respond(&mut self, _: crate::agents::WorkerInputResponse) -> Result<(), String> {
        Ok(())
    }
    fn abort(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn poll(&mut self) -> Option<WorkerEvent> {
        let _ = self.0.token();
        None
    }
    fn close(&mut self) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn preset_creation_uses_production_configuration_and_admission() -> Result<(), String> {
    use crate::agents::{HarnessAccessMode, WorkerExecution, WorkerProfile, WorkerProfiles};

    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let launches = Arc::new(Mutex::new(Vec::new()));
    let factory: Arc<dyn WorkerSessionFactory> = Arc::new(Factory {
        launches: launches.clone(),
    });
    let pool = WorkerPool::new(
        std::collections::BTreeMap::from([(Backend::Codex, factory)]),
        Backend::Codex,
        temp.path().to_owned(),
        4,
    )?;
    let parent = CallerRegistry::shared().issue_with_access(
        temp.path(),
        CallerProfile {
            backend: Backend::Codex,
            provider: Some("openai".into()),
            model: Some("parent".into()),
            effort: None,
        },
        None,
        HarnessAccessMode::Auto,
    );
    parent.bind("preset-parent");
    let execution = |harness, model: &str| WorkerExecution {
        harness,
        provider: "openai".into(),
        model: model.into(),
        effort: None,
        service_tier: None,
    };
    for (name, enabled, saved, choice, expected_calls, expected_error) in [
        (
            "disabled",
            false,
            Some("selected"),
            "chosen",
            0,
            Some("disabled"),
        ),
        ("empty", true, None, "chosen", 1, None),
        ("unavailable", true, Some("unavailable"), "chosen", 1, None),
        ("configured", true, Some("selected"), "chosen", 0, None),
        (
            "invalid-choice",
            true,
            None,
            "unavailable",
            1,
            Some("selected worker model is unavailable"),
        ),
        (
            "unsandboxed-pi",
            true,
            Some("selected"),
            "chosen",
            1,
            Some("selected worker model is unavailable"),
        ),
    ] {
        let harness = if name == "unsandboxed-pi" {
            Backend::Pi
        } else {
            Backend::Codex
        };
        let mut profile = WorkerProfile::new("review".into());
        profile.enabled = enabled;
        profile.models = saved
            .map(|model| execution(harness, model))
            .into_iter()
            .collect();
        let profiles = WorkerProfiles {
            profiles: vec![profile],
            ..Default::default()
        };
        let configured = std::cell::Cell::new(0);
        let result = send_configurable(
            &pool,
            SendParams {
                to: Some(name.into()),
                message: "inspect".into(),
                profile: Some("review".into()),
            },
            Some(parent.token().into()),
            &profiles,
            |model, _, project, mode| {
                if model.model == "unavailable" {
                    return None;
                }
                child_access_mode(model, project, mode, &[Backend::Codex, Backend::Pi], &[])
            },
            |profile, caller| {
                assert_eq!(profile, "review");
                assert_eq!(caller.access_mode, HarnessAccessMode::Auto);
                configured.set(configured.get() + 1);
                Ok(execution(harness, choice))
            },
        );
        assert_eq!(configured.get(), expected_calls, "{name}");
        if let Some(expected) = expected_error {
            let error = result.expect_err(name);
            assert!(error.contains(expected), "{name}: {error}");
        } else {
            let result = result?;
            assert_eq!(result["created"], true, "{name}");
            assert_eq!(
                result["assignment"]["execution"]["model"],
                if expected_calls == 0 {
                    "selected"
                } else {
                    choice
                }
            );
        }
    }
    wait_for_launches(&launches, 3)?;
    assert_eq!(launches.lock().unwrap().len(), 3);
    Ok(())
}

#[test]
fn inherit_carries_harness_profile_but_explicit_presets_use_base_configuration()
-> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let launches = Arc::new(Mutex::new(Vec::new()));
    let factory: Arc<dyn WorkerSessionFactory> = Arc::new(Factory {
        launches: launches.clone(),
    });
    let pool = WorkerPool::new(
        std::collections::BTreeMap::from([(Backend::Codex, factory)]),
        Backend::Codex,
        temp.path().to_owned(),
        2,
    )?;
    let parent = CallerRegistry::shared().issue_with_access(
        temp.path(),
        CallerProfile {
            backend: Backend::Codex,
            provider: Some("openai".into()),
            model: Some("parent-model".into()),
            effort: Some("high".into()),
        },
        None,
        crate::agents::HarnessAccessMode::Full,
    );
    parent.set_harness_profile_id(Some("custom-harness".into()));
    parent.bind("profile-parent");
    for (index, preset, expected) in [(0, None, Some("custom-harness")), (1, Some("oracle"), None)]
    {
        let result = super::send(
            &pool,
            SendParams {
                to: Some(format!("child-{index}")),
                message: "inspect".into(),
                profile: preset.map(str::to_owned),
            },
            Some(parent.token().into()),
            &configured_profiles(),
            |_, profile_id, _, mode| {
                assert_eq!(profile_id, expected);
                Some(mode)
            },
        )?;
        assert_eq!(
            result["assignment"]["harness_profile_id"].as_str(),
            expected
        );
        wait_until("worker launch", || launches.lock().unwrap().len() > index)?;
        assert_eq!(
            launches.lock().unwrap()[index]
                .harness_profile_id
                .as_deref(),
            expected
        );
    }
    Ok(())
}

#[test]
fn worker_send_routes_across_harnesses_and_reuses_the_original_assignment() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let launches = Arc::new(Mutex::new(Vec::new()));
    let factory: Arc<dyn WorkerSessionFactory> = Arc::new(Factory {
        launches: launches.clone(),
    });
    let pool = WorkerPool::new(
        std::collections::BTreeMap::from([(Backend::Codex, factory)]),
        Backend::Codex,
        temp.path().to_owned(),
        1,
    )?;
    let registry = CallerRegistry::shared();
    let parent = registry.issue_with_access(
        temp.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: Some("parent-provider".into()),
            model: Some("expensive-parent".into()),
            effort: Some("max".into()),
        },
        None,
        crate::agents::HarnessAccessMode::Sandboxed,
    );
    parent.bind("/sessions/parent.jsonl");
    let token = Some(parent.token().to_owned());
    let send = |pool, params, token, profiles: &crate::agents::WorkerProfiles| {
        super::send(pool, params, token, profiles, |model, _, _, mode| {
            (model.harness == Backend::Codex).then_some(mode)
        })
    };
    let mut tasks = configured_profiles();
    let params = |profile| SendParams {
        to: Some("inspect".into()),
        message: "inspect these files".into(),
        profile,
    };
    assert!(send(&pool, params(None), token.clone(), &tasks).is_err());
    assert!(send(&pool, params(Some("missing".into())), token.clone(), &tasks).is_err());
    assert!(
        launches
            .lock()
            .expect("test operation should succeed")
            .is_empty()
    );
    let result = send(&pool, params(Some("oracle".into())), token.clone(), &tasks)?;
    assert_eq!(result["created"], true);
    assert_eq!(result["pending"], true);
    assert_eq!(result["assignment"]["execution"]["harness"], "codex-cli");
    wait_for_launches(&launches, 1)?;
    assert_eq!(
        launches.lock().expect("test operation should succeed")[0]
            .model
            .as_deref(),
        Some("gpt-6-astra")
    );
    {
        let launches = launches.lock().expect("test operation should succeed");
        let launch = &launches[0];
        assert_eq!(launch.context, WorkerContext::Fresh);
        assert_eq!(launch.provider.as_deref(), Some("openai"));
        assert_eq!(launch.effort.as_deref(), Some("medium"));
        assert_eq!(launch.access_mode, crate::agents::HarnessAccessMode::Auto);
        assert_eq!(launch.parent_session, "/sessions/parent.jsonl");
        assert_eq!(
            launch.project,
            temp.path()
                .canonicalize()
                .expect("test operation should succeed")
        );
    }
    tasks.profiles[0].models[0].model = "changed-model".into();
    assert!(send(&pool, params(Some("oracle".into())), token.clone(), &tasks).is_ok());
    assert!(
        send(
            &pool,
            params(Some("thorough".into())),
            token.clone(),
            &tasks
        )
        .is_err()
    );
    tasks.profiles.clear();
    let result = send(&pool, params(None), token.clone(), &tasks)?;
    assert_eq!(result["created"], false);
    assert_eq!(result["assignment"]["profile"], "oracle");
    assert_eq!(result["assignment"]["execution"]["model"], "gpt-6-astra");
    assert!(send(&pool, params(Some("thorough".into())), token, &tasks).is_err());
    assert_eq!(
        launches
            .lock()
            .expect("test operation should succeed")
            .len(),
        1
    );
    Ok(())
}

struct BlockingFactory {
    creates: Arc<AtomicUsize>,
    gate: Arc<(Mutex<bool>, Condvar)>,
    messages: Arc<Mutex<Vec<(String, crate::agents::WorkerSendMode)>>>,
}

struct BlockingSession {
    identity: CallerIdentity,
    messages: Arc<Mutex<Vec<(String, crate::agents::WorkerSendMode)>>>,
}

impl WorkerSessionFactory for BlockingFactory {
    fn create(&self, launch: WorkerLaunch) -> Result<Box<dyn WorkerSession>, String> {
        self.creates.fetch_add(1, Ordering::SeqCst);
        let (blocked, changed) = &*self.gate;
        let mut blocked = blocked.lock().map_err(|_| "setup gate")?;
        while *blocked {
            blocked = changed.wait(blocked).map_err(|_| "setup gate")?;
        }
        let identity = CallerRegistry::shared().issue_as_with_access(
            &launch.project,
            CallerProfile {
                backend: Backend::Codex,
                provider: launch.provider.clone(),
                model: launch.model.clone(),
                effort: launch.effort.clone(),
            },
            None,
            launch.worker_id.clone(),
            launch.worker_name,
            launch.parent_worker_id,
            launch.access_mode,
        )?;
        identity.bind(format!("session-{}", launch.worker_id));
        Ok(Box::new(BlockingSession {
            identity,
            messages: self.messages.clone(),
        }))
    }
}

impl WorkerSession for BlockingSession {
    fn send(&mut self, message: String, mode: crate::agents::WorkerSendMode) -> Result<(), String> {
        self.messages
            .lock()
            .map_err(|_| "messages")?
            .push((message, mode));
        Ok(())
    }
    fn respond(&mut self, _: crate::agents::WorkerInputResponse) -> Result<(), String> {
        Ok(())
    }
    fn abort(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn poll(&mut self) -> Option<WorkerEvent> {
        let _ = self.identity.token();
        None
    }
    fn close(&mut self) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn worker_send_retry_reuses_a_pending_named_child_reservation() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let creates = Arc::new(AtomicUsize::new(0));
    let gate = Arc::new((Mutex::new(true), Condvar::new()));
    let messages = Arc::new(Mutex::new(Vec::new()));
    let factory: Arc<dyn WorkerSessionFactory> = Arc::new(BlockingFactory {
        creates: creates.clone(),
        gate: gate.clone(),
        messages: messages.clone(),
    });
    let pool = WorkerPool::new(
        std::collections::BTreeMap::from([(Backend::Codex, factory)]),
        Backend::Codex,
        temp.path().to_owned(),
        1,
    )?;
    let parent = CallerRegistry::shared().issue(
        temp.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("pending-parent");
    let token = Some(parent.token().to_owned());
    let profiles = configured_profiles();
    let send = |message: &str, profile| {
        super::send(
            &pool,
            SendParams {
                to: Some("slow-child".into()),
                message: message.into(),
                profile,
            },
            token.clone(),
            &profiles,
            |model, _, _, mode| (model.harness == Backend::Codex).then_some(mode),
        )
    };

    let first = send("inspect", Some("oracle".into()))?;
    assert_eq!(first["created"], true);
    assert_eq!(first["pending"], true);
    wait_until("factory setup", || creates.load(Ordering::SeqCst) == 1)?;
    let retry = send("inspect", None)?;
    assert_eq!(retry["created"], false);
    assert_eq!(retry["pending"], true);
    assert_eq!(retry["assignment"]["profile"], "oracle");
    assert_eq!(creates.load(Ordering::SeqCst), 1);
    let follow_up = send("also inspect tests", None)?;
    assert_eq!(follow_up["pending"], true);

    let (blocked, changed) = &*gate;
    *blocked.lock().map_err(|_| "setup gate")? = false;
    changed.notify_all();
    wait_until("worker running", || {
        pool.snapshots().is_ok_and(|snapshots| {
            snapshots
                .iter()
                .any(|snapshot| snapshot.status == crate::agents::WorkerStatus::Running)
        })
    })?;
    assert_eq!(creates.load(Ordering::SeqCst), 1);
    let messages = messages.lock().map_err(|_| "messages")?;
    assert_eq!(
        messages.len(),
        3,
        "every acknowledged message must be delivered"
    );
    assert_eq!(messages[0].1, crate::agents::WorkerSendMode::Prompt);
    assert_eq!(messages[1].1, crate::agents::WorkerSendMode::Queue);
    assert!(messages[1].0.contains("inspect"));
    assert_eq!(messages[2].1, crate::agents::WorkerSendMode::Queue);
    assert!(messages[2].0.contains("also inspect tests"));
    Ok(())
}

#[test]
fn worker_send_rejects_old_routing_and_model_overrides() {
    for field in ["task", "judgment", "model", "effort"] {
        let mut value =
            serde_json::json!({"to": "inspect", "message": "review", "profile": "oracle"});
        value[field] = "override".into();
        assert!(serde_json::from_value::<SendParams>(value).is_err());
    }
}

#[test]
fn nested_parent_policy_reaches_the_grandchild_factory_launch() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let launches = Arc::new(Mutex::new(Vec::new()));
    let factory: Arc<dyn WorkerSessionFactory> = Arc::new(Factory {
        launches: launches.clone(),
    });
    let pool = WorkerPool::new(
        std::collections::BTreeMap::from([(Backend::Codex, factory)]),
        Backend::Codex,
        temp.path().to_owned(),
        1,
    )?;
    let registry = CallerRegistry::shared();
    let parent = registry.issue_with_access(
        temp.path(),
        CallerProfile {
            backend: Backend::Codex,
            provider: None,
            model: None,
            effort: None,
        },
        None,
        crate::agents::HarnessAccessMode::Full,
    );
    parent.bind("parent-session");
    let parent = registry.resolve(parent.token())?;
    let child = registry.issue_as_with_access(
        temp.path(),
        CallerProfile {
            backend: Backend::Codex,
            provider: None,
            model: None,
            effort: None,
        },
        None,
        "nested-parent-id".into(),
        "nested-parent".into(),
        Some(parent.worker_id),
        parent.access_mode,
    )?;
    child.bind("nested-parent-session");
    let child = registry.resolve(child.token())?;
    let assignment = crate::agents::WorkerAssignment {
        harness_profile_id: None,
        profile: "nested".into(),
        execution: crate::agents::WorkerExecution {
            harness: Backend::Codex,
            provider: "openai".into(),
            model: "test-model".into(),
            effort: None,
            service_tier: None,
        },
    };

    pool.start_assigned(
        new_worker(
            child,
            "grandchild".into(),
            "work".into(),
            &assignment,
            crate::agents::HarnessAccessMode::Full,
        ),
        Some(assignment),
    )?;
    assert_eq!(
        launches.lock().map_err(|_| "launches")?[0].access_mode,
        crate::agents::HarnessAccessMode::Full
    );
    Ok(())
}

#[test]
fn restricted_parent_cannot_reuse_a_running_full_child_after_session_rebind() -> Result<(), String>
{
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let launches = Arc::new(Mutex::new(Vec::new()));
    let factory: Arc<dyn WorkerSessionFactory> = Arc::new(Factory { launches });
    let pool = WorkerPool::new(
        std::collections::BTreeMap::from([(Backend::Codex, factory)]),
        Backend::Codex,
        temp.path().to_owned(),
        1,
    )?;
    let registry = CallerRegistry::shared();
    let profile = CallerProfile {
        backend: Backend::Codex,
        provider: None,
        model: None,
        effort: None,
    };
    let full_parent = registry.issue_with_access(
        temp.path(),
        profile.clone(),
        None,
        crate::agents::HarnessAccessMode::Full,
    );
    full_parent.bind("rebound-parent-session");
    let full_parent_context = registry.resolve(full_parent.token())?;
    let child = registry.issue_as_with_access(
        temp.path(),
        profile.clone(),
        None,
        "full-child-id".into(),
        "full-child".into(),
        Some(full_parent_context.worker_id),
        crate::agents::HarnessAccessMode::Full,
    )?;
    child.bind("full-child-session");
    registry.set_assignment(
        "full-child-id",
        crate::agents::WorkerAssignment {
            harness_profile_id: None,
            profile: "oracle".into(),
            execution: crate::agents::WorkerExecution {
                harness: Backend::Codex,
                provider: "openai".into(),
                model: "model".into(),
                effort: None,
                service_tier: None,
            },
        },
    )?;

    drop(full_parent);
    let restricted_parent = registry.issue_with_access(
        temp.path(),
        profile,
        None,
        crate::agents::HarnessAccessMode::Sandboxed,
    );
    restricted_parent.bind("rebound-parent-session");
    let error = super::send(
        &pool,
        SendParams {
            to: Some("full-child".into()),
            message: "do not deliver".into(),
            profile: None,
        },
        Some(restricted_parent.token().into()),
        &configured_profiles(),
        |model, _, _, mode| (model.harness == Backend::Codex).then_some(mode),
    )
    .expect_err("restricted parent must not reuse a Full child");
    assert!(error.contains("restricted parent cannot reuse"), "{error}");
    assert!(
        child.try_recv().is_none(),
        "message reached unrestricted child"
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn restrictive_cross_backend_launch_errors_instead_of_using_auto() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let script = temp.path().join("fake-pi.sh");
    std::fs::write(&script, include_str!("../../../tests/fixtures/fake-pi.sh"))
        .map_err(|error| error.to_string())?;
    let command = crate::agents::AgentLaunchConfig::test_script(&script, vec!["normal".into()]);
    let (mut factories, _) = crate::agents::worker_factories(command);
    let pi = factories.remove(&Backend::Pi).ok_or("Pi factory missing")?;
    let pool = WorkerPool::new(
        std::collections::BTreeMap::from([(Backend::Pi, pi)]),
        Backend::Pi,
        temp.path().to_owned(),
        1,
    )?;
    let parent = CallerRegistry::shared().issue_with_access(
        temp.path(),
        CallerProfile {
            backend: Backend::Codex,
            provider: None,
            model: None,
            effort: None,
        },
        None,
        crate::agents::HarnessAccessMode::Sandboxed,
    );
    parent.bind("codex-parent");
    let result = super::send(
        &pool,
        SendParams {
            to: Some("pi-child".into()),
            message: "work".into(),
            profile: Some("oracle_2".into()),
        },
        Some(parent.token().into()),
        &configured_profiles(),
        |model, _, _, mode| (model.harness == Backend::Pi).then_some(mode),
    )?;
    assert_eq!(result["pending"], true);
    let failure = wait_worker_failed(&pool)?;
    let error = failure.error.ok_or("worker failure missing error")?;
    assert!(
        error.contains("cannot confirm the requested access mode"),
        "{error}"
    );
    let report = parent
        .try_recv()
        .ok_or("missing async setup failure report")?;
    assert!(report.message.contains("Worker failed to start"));
    assert!(
        report
            .message
            .contains("cannot confirm the requested access mode")
    );
    Ok(())
}

struct RetiringFactory {
    launches: Arc<Mutex<Vec<WorkerLaunch>>>,
    events: Arc<Mutex<Vec<mpsc::Sender<WorkerEvent>>>>,
    closes: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
}

struct RetiringSession {
    identity: CallerIdentity,
    events: mpsc::Receiver<WorkerEvent>,
    closes: Arc<AtomicUsize>,
    drops: Arc<AtomicUsize>,
}

impl WorkerSessionFactory for RetiringFactory {
    fn create(&self, launch: WorkerLaunch) -> Result<Box<dyn WorkerSession>, String> {
        let identity = CallerRegistry::shared().issue_as_with_access(
            &launch.project,
            CallerProfile {
                backend: Backend::Codex,
                provider: launch.provider.clone(),
                model: launch.model.clone(),
                effort: launch.effort.clone(),
            },
            None,
            launch.worker_id.clone(),
            launch.worker_name.clone(),
            launch.parent_worker_id.clone(),
            launch.access_mode,
        )?;
        let locator = match &launch.context {
            WorkerContext::Fresh => format!("/sessions/{}.jsonl", launch.worker_name),
            WorkerContext::Session { session_locator }
            | WorkerContext::Resume { session_locator } => session_locator.clone(),
        };
        identity.bind(locator);
        let (events, receiver) = mpsc::channel();
        self.events.lock().map_err(|_| "events")?.push(events);
        self.launches.lock().map_err(|_| "launches")?.push(launch);
        Ok(Box::new(RetiringSession {
            identity,
            events: receiver,
            closes: self.closes.clone(),
            drops: self.drops.clone(),
        }))
    }
}

impl WorkerSession for RetiringSession {
    fn send(&mut self, _: String, _: crate::agents::WorkerSendMode) -> Result<(), String> {
        Ok(())
    }
    fn respond(&mut self, _: crate::agents::WorkerInputResponse) -> Result<(), String> {
        Ok(())
    }
    fn abort(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn poll(&mut self) -> Option<WorkerEvent> {
        let _ = self.identity.token();
        self.events.try_recv().ok()
    }
    fn close(&mut self) -> Result<(), String> {
        self.closes.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

impl Drop for RetiringSession {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn worker_send_resumes_a_named_child_after_idle_process_retirement() -> Result<(), String> {
    let temp = tempfile::tempdir().map_err(|error| error.to_string())?;
    let launches = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));
    let closes = Arc::new(AtomicUsize::new(0));
    let drops = Arc::new(AtomicUsize::new(0));
    let factory: Arc<dyn WorkerSessionFactory> = Arc::new(RetiringFactory {
        launches: launches.clone(),
        events: events.clone(),
        closes: closes.clone(),
        drops: drops.clone(),
    });
    let pool = WorkerPool::new(
        std::collections::BTreeMap::from([(Backend::Codex, factory)]),
        Backend::Codex,
        temp.path().to_owned(),
        1,
    )?;
    let registry = CallerRegistry::shared();
    let parent = registry.issue(
        temp.path(),
        CallerProfile {
            backend: Backend::Pi,
            provider: None,
            model: None,
            effort: None,
        },
        None,
    );
    parent.bind("/sessions/parent.jsonl");
    let token = Some(parent.token().to_owned());
    let tasks = configured_profiles();

    for index in 0..9 {
        let result = super::send(
            &pool,
            SendParams {
                to: Some(format!("child-{index}")),
                message: "first turn".into(),
                profile: Some("oracle".into()),
            },
            token.clone(),
            &tasks,
            |model, _, _, mode| (model.harness == Backend::Codex).then_some(mode),
        )?;
        assert_eq!(result["created"], true);
        wait_for_event_senders(&events, index + 1)?;
        let event = events.lock().map_err(|_| "events")?[index].clone();
        event
            .send(WorkerEvent::SessionChanged {
                locator: format!("/sessions/child-{index}.jsonl"),
            })
            .map_err(|_| "session")?;
        event
            .send(WorkerEvent::Settled {
                output: "done".into(),
            })
            .map_err(|_| "settle")?;
        wait_worker_idle(&pool)?;
    }
    assert_eq!(closes.load(Ordering::SeqCst), 8);
    assert_eq!(drops.load(Ordering::SeqCst), 8);

    let result = super::send(
        &pool,
        SendParams {
            to: Some("child-0".into()),
            message: "second turn".into(),
            profile: None,
        },
        token,
        &tasks,
        |model, _, _, mode| (model.harness == Backend::Codex).then_some(mode),
    )?;
    assert_eq!(result["created"], false);
    assert_eq!(result["pending"], true);
    wait_for_launches(&launches, 10)?;
    assert!(matches!(
        &launches.lock().map_err(|_| "launches")?.last().ok_or("resume launch")?.context,
        WorkerContext::Resume { session_locator }
            if session_locator == "/sessions/child-0.jsonl"
    ));
    Ok(())
}

fn wait_for_launches(launches: &Mutex<Vec<WorkerLaunch>>, expected: usize) -> Result<(), String> {
    wait_until("worker launch", || {
        launches
            .lock()
            .is_ok_and(|launches| launches.len() >= expected)
    })
}

fn wait_for_event_senders(
    events: &Mutex<Vec<mpsc::Sender<WorkerEvent>>>,
    expected: usize,
) -> Result<(), String> {
    wait_until("worker event sender", || {
        events.lock().is_ok_and(|events| events.len() >= expected)
    })
}

fn wait_worker_failed(pool: &WorkerPool) -> Result<crate::agents::WorkerSnapshot, String> {
    let mut failed = None;
    wait_until("worker failure", || {
        failed = pool.snapshots().ok().and_then(|snapshots| {
            snapshots
                .into_iter()
                .find(|snapshot| snapshot.status == crate::agents::WorkerStatus::Failed)
        });
        failed.is_some()
    })?;
    failed.ok_or("worker failure missing".into())
}

fn wait_until(label: &str, mut ready: impl FnMut() -> bool) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !ready() {
        if std::time::Instant::now() >= deadline {
            return Err(format!("timed out waiting for {label}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(())
}

fn wait_worker_idle(pool: &WorkerPool) -> Result<(), String> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        if pool
            .snapshots()?
            .last()
            .is_some_and(|snapshot| snapshot.status == crate::agents::WorkerStatus::Idle)
        {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            return Err("worker did not settle".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn inherited_models_are_validated_against_the_named_harness_catalog() {
    let project = std::path::Path::new("/profile-catalog");
    let model = crate::agents::WorkerExecution {
        harness: Backend::Codex,
        provider: "openai".into(),
        model: "custom-only".into(),
        effort: None,
        service_tier: None,
    };
    let catalogs = [None, Some("named".to_owned())].map(|profile_id| {
        let id = if profile_id.is_some() {
            "custom-only"
        } else {
            "base-only"
        };
        crate::storage::CachedConfigurationCatalog {
            harness: Backend::Codex,
            profile_id,
            project: project.into(),
            catalog: crate::agents::ConfigurationCatalog {
                models: vec![
                    serde_json::from_value(serde_json::json!({
                        "id": id, "name": id, "provider": "openai", "contextWindow": 1000,
                        "reasoning": false
                    }))
                    .unwrap(),
                ],
                ..Default::default()
            },
        }
    });
    assert!(
        child_access_mode_for_profile(
            &model,
            Some("named"),
            project,
            crate::agents::HarnessAccessMode::Full,
            &[Backend::Codex],
            &catalogs,
        )
        .is_some()
    );
    assert!(
        child_access_mode(
            &model,
            project,
            crate::agents::HarnessAccessMode::Full,
            &[Backend::Codex],
            &catalogs,
        )
        .is_none()
    );
    let mut builtin = model;
    builtin.model = "base-only".into();
    assert!(
        child_access_mode_for_profile(
            &builtin,
            Some("named"),
            project,
            crate::agents::HarnessAccessMode::Full,
            &[Backend::Codex],
            &catalogs,
        )
        .is_none()
    );
}

#[test]
fn worker_model_selection_uses_installed_harnesses_and_project_catalogs() {
    let profiles = configured_profiles();
    let project = std::path::Path::new("/project");
    let backends = vec![Backend::Pi];
    let catalog = crate::storage::CachedConfigurationCatalog {
        harness: Backend::Pi,
        profile_id: None,
        project: project.into(),
        catalog: crate::agents::ConfigurationCatalog {
            default_model: None,
            models: vec![crate::protocol::Model {
                id: "gpt-5.6-luna".into(),
                name: "Luna".into(),
                provider: "openai-codex".into(),
                adapter_data: None,
                context_window: 0,
                reasoning: true,
                resolved_model: None,
                service_tiers: Vec::new(),
                access_modes: None,
                efforts: Some(vec!["high".into()]),
            }],
            efforts: vec![],
            sandbox_adapter: None,
        },
    };
    let catalogs = [catalog];
    let selected = &profiles
        .profiles
        .iter()
        .find(|profile| profile.name == "cheap_4")
        .unwrap()
        .models[0];
    assert!(model_available_for_profile(
        selected, None, project, &backends, &catalogs
    ));
    assert!(!model_available_for_profile(
        selected,
        None,
        project,
        &[],
        &catalogs
    ));
    let preferred_pi = &profiles
        .profiles
        .iter()
        .find(|profile| profile.name == "cheap_2")
        .unwrap()
        .models[0];
    assert!(!model_available_for_profile(
        preferred_pi,
        None,
        project,
        &backends,
        &catalogs
    ));
    assert!(model_available_for_profile(
        preferred_pi,
        None,
        std::path::Path::new("/other"),
        &backends,
        &catalogs
    ));
    assert!(model_available_for_profile(
        preferred_pi,
        None,
        project,
        &backends,
        &[]
    ));
}

#[test]
fn restricted_parent_never_routes_to_unsandboxed_pi() {
    let project = std::path::Path::new("/project");
    let auto = crate::agents::HarnessAccessMode::Auto;
    let sandboxed = crate::agents::HarnessAccessMode::Sandboxed;
    let pi = crate::agents::WorkerExecution {
        harness: Backend::Pi,
        provider: "openai".into(),
        model: "model".into(),
        effort: None,
        service_tier: None,
    };
    let opencode = crate::agents::WorkerExecution {
        harness: Backend::OpenCode,
        provider: "openai".into(),
        model: "model".into(),
        effort: None,
        service_tier: None,
    };

    assert_eq!(
        child_access_mode(&pi, project, auto, &[Backend::Pi], &[]),
        None
    );
    assert_eq!(
        child_access_mode(&pi, project, sandboxed, &[Backend::Pi], &[]),
        None
    );
    assert_eq!(
        child_access_mode(&opencode, project, auto, &[Backend::OpenCode], &[]),
        Some(sandboxed)
    );
    assert_eq!(
        child_access_mode(
            &pi,
            project,
            crate::agents::HarnessAccessMode::Full,
            &[Backend::Pi],
            &[],
        ),
        Some(crate::agents::HarnessAccessMode::Full),
        "only a Full parent may route to an unsandboxed Pi child"
    );
}

#[test]
fn auto_parent_can_route_to_pi_when_its_sandbox_adapter_is_configured() {
    let project = std::path::Path::new("/project");
    let pi = crate::agents::WorkerExecution {
        harness: Backend::Pi,
        provider: "openai".into(),
        model: "model".into(),
        effort: None,
        service_tier: None,
    };
    let catalogs = [crate::storage::CachedConfigurationCatalog {
        harness: Backend::Pi,
        profile_id: None,
        project: project.into(),
        catalog: crate::agents::ConfigurationCatalog {
            default_model: None,
            models: vec![crate::protocol::Model {
                id: "model".into(),
                name: "Model".into(),
                provider: "openai".into(),
                adapter_data: None,
                context_window: 0,
                reasoning: false,
                resolved_model: None,
                service_tiers: Vec::new(),
                access_modes: None,
                efforts: None,
            }],
            efforts: Vec::new(),
            sandbox_adapter: Some("pi-nono".into()),
        },
    }];

    assert_eq!(
        child_access_mode(
            &pi,
            project,
            crate::agents::HarnessAccessMode::Auto,
            &[Backend::Pi],
            &catalogs,
        ),
        Some(crate::agents::HarnessAccessMode::Sandboxed)
    );
}

#[path = "workers_inherit_tests.rs"]
mod inherit;
