use super::*;

#[gpui::test]
fn drawer_archive_acknowledges_the_saved_session(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::drawer_archive_acknowledges_the_saved_session"
        ),
        cx,
        |cx, app, runtime, project| {
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let rows = [41, 42].map(|id| {
                        let name = format!("chat-{id}");
                        let mut row = SessionSummary::from_cached(
                            name.clone(), project.join(&name), project.into(), name,
                            String::new(), String::new(), None, std::time::SystemTime::now(),
                            1, Default::default(), false, id == 42, String::new(),
                        );
                        row.app_session_id = id;
                        row
                    });
                    app.sessions.all = rows.to_vec().into();
                    let device = farcaster_pairing::DeviceKey::generate().public();
                    let Work::Ready(Response::Catalog { sessions, .. }) = app.prepare_mobile_request(
                        device, Request::Catalog { query: String::new(), offset: 0 }, cx,
                    ) else { panic!("expected catalog") };
                    assert_eq!(sessions.iter().find(|row| row.id == 42).unwrap().status,
                        Some(farcaster_conversation::RunStatus::Working));
                    assert!(matches!(app.prepare_mobile_request(device, Request::Archive { session: 42 }, cx),
                        Work::Ready(Response::Rejected(_))));
                    while runtime.try_recv_command().is_some() {}
                    for persisted in [Err("disk full".to_owned()), Ok(())] {
                        let Work::Controls(receipt, Response::Archived) = app.prepare_mobile_request(
                            device, Request::Archive { session: 41 }, cx,
                        ) else { panic!("expected a pending archive") };
                        let Some(RuntimeCommand::SetSessionArchived { request, .. }) = runtime.try_recv_command() else {
                            panic!("expected a write");
                        };
                        assert!(matches!(request.target, crate::runtime::ArchiveTarget::App(id) if id.get() == 41));
                        assert!(request.archived && receipt.is_empty());
                        app.finish_archive(request, persisted.clone().map(|_| Vec::new()), cx);
                        assert_eq!(receipt.try_recv().unwrap(), persisted);
                        assert_eq!(app.sessions.all.by_app_id(41).unwrap().archived, persisted.is_ok());
                        assert!(!app.sessions.all.by_app_id(42).unwrap().archived);
                    }
                });
            });
        },
    );
}

#[test]
fn model_selection_preserves_session_effort_and_explicit_reset_clears_it() {
    let model: Model = serde_json::from_value(serde_json::json!({
        "provider": "test", "id": "model", "name": "Model"
    }))
    .unwrap();
    let mut selections = vec![SessionControlSelection::Model(model)];
    let session_effort = Some("high".to_owned());
    assert_eq!(
        resolve_controls(selections.clone(), session_effort.clone()).1,
        session_effort
    );
    selections.push(SessionControlSelection::Effort(None));
    assert_eq!(resolve_controls(selections, session_effort).1, None);
}

#[gpui::test]
fn mobile_project_draft_uses_chosen_registered_folder(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::mobile_project_draft_uses_chosen_registered_folder"
        ),
        cx,
        |cx, app, runtime, workspace| {
            let first = workspace.join("first/shared");
            let second = workspace.join("second/shared");
            fs::create_dir_all(&first).unwrap();
            fs::create_dir_all(&second).unwrap();
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.all.clear();
                    app.project.registered = vec![first.clone(), second.clone()];
                    app.sessions.preferred_harness = Some(Backend::Codex);
                    let trust_file = crate::app::paths::data_dir()
                        .unwrap()
                        .join("project-trust.json");
                    crate::projects::apply(
                        &trust_file,
                        &second,
                        crate::projects::TrustChoice::TrustProject,
                    )
                    .unwrap();
                    let device = farcaster_pairing::DeviceKey::generate().public();
                    let Work::Ready(Response::Projects { projects }) =
                        app.prepare_mobile_request(device, Request::Projects, cx)
                    else {
                        panic!("expected projects");
                    };
                    assert_eq!(projects.len(), 2);
                    assert_eq!(projects[0].label, "first/shared");
                    assert_eq!(projects[1].label, "second/shared");
                    assert!(matches!(
                        app.prepare_mobile_request(
                            device,
                            Request::NewProjectDraft {
                                project: mobile_project_id(workspace),
                            },
                            cx
                        ),
                        Work::Ready(Response::Rejected(_))
                    ));
                    let Work::Ready(Response::SessionInfo { session, .. }) = app
                        .prepare_mobile_request(
                            device,
                            Request::NewProjectDraft {
                                project: projects[1].id,
                            },
                            cx,
                        )
                    else {
                        panic!("expected project draft");
                    };
                    assert_eq!(app.mobile_draft(-session.id).unwrap().project, second);
                    while runtime.try_recv_command().is_some() {}
                    assert!(matches!(
                        app.prepare_mobile_request(
                            device,
                            Request::StartChat {
                                from: session.id,
                                id: [3; 16],
                                text: "First message".into(),
                            },
                            cx
                        ),
                        Work::Prompt(_)
                    ));
                    let Some(RuntimeCommand::StartTask { settings, .. }) =
                        runtime.try_recv_command()
                    else {
                        panic!("expected this machine's runtime to start the task");
                    };
                    assert_eq!(settings.project, second);
                });
            });
        },
    );
}

#[gpui::test]
fn mobile_draft_starts_in_an_empty_catalog_with_its_selected_controls(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::mobile_draft_starts_in_an_empty_catalog_with_its_selected_controls"
        ),
        cx,
        |cx, app, runtime, project| {
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.all.clear();
                    app.sessions.selected_draft = None;
                    app.sessions.preferred_harness = Some(Backend::Codex);
                    let snapshot = Arc::make_mut(&mut app.snapshot);
                    snapshot.project = project.into();
                    snapshot.harness = Some(Backend::Codex);
                    let model = serde_json::json!({
                        "provider": "example", "id": "reasoner", "name": "Reasoner",
                        "reasoning": true, "efforts": ["high"]
                    });
                    snapshot.models = vec![serde_json::from_value(model).unwrap()];
                    let trust_file = crate::app::paths::data_dir()
                        .unwrap()
                        .join("project-trust.json");
                    crate::projects::apply(
                        &trust_file,
                        project,
                        crate::projects::TrustChoice::TrustProject,
                    )
                    .unwrap();

                    let device = farcaster_pairing::DeviceKey::generate().public();
                    let request = Request::NewDraft { from: None };
                    let Work::Ready(Response::SessionInfo { session, controls }) =
                        app.prepare_mobile_request(device, request, cx)
                    else {
                        panic!("expected a draft")
                    };
                    assert!(session.id < 0);
                    assert_eq!(controls.models.len(), 1);
                    let catalog = Request::Catalog {
                        query: String::new(),
                        offset: 0,
                    };
                    let Work::Ready(Response::Catalog { sessions, .. }) =
                        app.prepare_mobile_request(device, catalog, cx)
                    else {
                        panic!("expected a catalog")
                    };
                    assert!(sessions.iter().any(|row| row.id == session.id));
                    let select = Request::SetControls {
                        session: session.id,
                        provider: "example".into(),
                        model: "reasoner".into(),
                        effort: Some("high".into()),
                    };
                    assert!(matches!(
                        app.prepare_mobile_request(device, select, cx),
                        Work::Ready(Response::SessionInfo { .. })
                    ));
                    while runtime.try_recv_command().is_some() {}
                    let first_message = Request::StartChat {
                        from: session.submission_target(),
                        id: [1; 16],
                        text: "First message".into(),
                    };
                    assert!(matches!(
                        app.prepare_mobile_request(device, first_message, cx),
                        Work::Prompt(_)
                    ));
                    let Some(RuntimeCommand::StartTask { id, settings, .. }) =
                        runtime.try_recv_command()
                    else {
                        panic!("missing runtime command")
                    };
                    assert_eq!(app.mobile_draft(-session.id).unwrap().id, id);
                    assert_eq!(settings.project, project);
                    assert_eq!(settings.model.unwrap().id, "reasoner");
                    assert_eq!(settings.effort.as_deref(), Some("high"));
                });
            });
        },
    );
}

#[test]
fn voice_upload_retries_preserve_audio_and_resume_cached_transcription() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let upload = |index, bytes: &[u8]| {
        let Request::SaveVoicePart { pcm, .. } =
            Request::voice_part([8; 16], index, bytes).unwrap()
        else {
            unreachable!()
        };
        voice_part(dir, index, Some(pcm)).unwrap()
    };
    assert!(matches!(
        voice_part(dir, 2, None).unwrap(),
        Response::VoicePartMissing
    ));
    for _ in 0..2 {
        assert!(matches!(upload(2, &[1, 2, 3, 4]), Response::VoicePartSaved));
    }
    assert!(matches!(upload(2, &[0, 0]), Response::Rejected(_)));
    assert_eq!(
        fs::read(dir.join("2.wav")).unwrap(),
        link::pcm_wav(&[1, 2, 3, 4])
    );
    fs::write(dir.join("2.txt"), "already transcribed").unwrap();
    assert!(
        matches!(voice_part(dir, 2, None).unwrap(), Response::Dictated {text} if text == "already transcribed")
    );
}

#[cfg(unix)]
#[gpui::test]
fn phone_opencode_profile_loads_a_cold_catalog_and_starts_with_the_displayed_model(
    cx: &mut gpui::TestAppContext,
) {
    use link::ChatSetup;
    use std::os::unix::fs::PermissionsExt;
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::phone_opencode_profile_loads_a_cold_catalog_and_starts_with_the_displayed_model"
        ),
        cx,
        |cx, app, runtime, project| {
            let executable = project.join("catalog-fixture");
            fs::write(&executable, r#"#!/usr/bin/env python3
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
class Catalog(BaseHTTPRequestHandler):
    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/api/model":
            result = [dict(providerID="opencode-go", id=id, variants=["low", "max"]) for id in ["step-5", "kimi-k3"]]
        elif path == "/api/model/default":
            result = dict(providerID="opencode-go", id="step-5")
        else:
            result = []
        data = json.dumps({"data": result}).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)
server = HTTPServer(("127.0.0.1", 0), Catalog)
print(json.dumps({"url": "http://127.0.0.1:%s" % server.server_port}), flush=True)
server.serve_forever()
"#).unwrap();
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let profile = "88c06323-e80e-42ed-801d-4c362c738530".to_owned();
                    app.settings
                        .harness_profiles
                        .replace(vec![crate::agents::HarnessProfile {
                            id: profile.clone(),
                            name: "Test OpenCode".into(),
                            backend: Backend::OpenCode,
                            executable,
                            data_directory: None,
                        }])
                        .unwrap();
                    app.project.registered = vec![project.to_owned()];
                    app.sessions.preferred_harness = Some(Backend::OpenCode);
                    app.sessions.preferred_profile_id = Some(profile.clone());
                    let project_id = mobile_project_id(project);
                    let setup = |setup| Request::SetupChat {
                        project: project_id,
                        setup,
                    };
                    let device = farcaster_pairing::DeviceKey::generate().public();
                    let Work::Ready(Response::Harnesses { choices, preferred }) =
                        app.prepare_mobile_request(device, setup(ChatSetup::Harnesses), cx)
                    else {
                        panic!("missing harnesses")
                    };
                    assert_eq!(choices[preferred.unwrap()].profile.as_ref(), Some(&profile));
                    let models = || {
                        setup(ChatSetup::Models {
                            backend: "opencode".into(),
                            profile: Some(profile.clone()),
                            refresh: false,
                        })
                    };
                    crate::projects::apply(
                        &crate::app::paths::data_dir()
                            .unwrap()
                            .join("project-trust.json"),
                        project,
                        crate::projects::TrustChoice::TrustProject,
                    )
                    .unwrap();
                    let model: Model = serde_json::from_value(
                    serde_json::json!({"provider":"opencode-go", "id":"kimi-k3", "name":"Kimi K3"}),
                )
                .unwrap();
                    let store = persistence::open().unwrap();
                    store
                        .save_session_control_defaults(&[
                            crate::storage::CachedSessionControlDefaults {
                                harness: Backend::OpenCode,
                                profile_id: Some(profile.clone()),
                                model: Some(model.clone()),
                                effort: Some("max".into()),
                                access_mode: None,
                            },
                        ])
                        .unwrap();
                    let Work::ChatModels(load) = app.prepare_mobile_request(device, models(), cx)
                    else {
                        panic!("missing model request")
                    };
                    let Response::ChatModels(controls) = load.load().unwrap() else {
                        panic!("missing catalog")
                    };
                    assert_eq!(
                        controls.selected,
                        Some((model.provider.clone(), model.id.clone()))
                    );
                    assert_eq!(controls.effort.as_deref(), Some("max"));
                    store.save_session_control_defaults(&[]).unwrap();
                    let Work::ChatModels(load) = app.prepare_mobile_request(device, models(), cx)
                    else {
                        panic!("missing model request")
                    };
                    let Response::ChatModels(native) = load.load().unwrap() else {
                        panic!("missing catalog")
                    };
                    assert_eq!(
                        native.selected,
                        Some(("opencode-go".into(), "step-5".into()))
                    );
                    let create = |effort| {
                        setup(ChatSetup::Create {
                            backend: "opencode".into(),
                            profile: Some(profile.clone()),
                            provider: model.provider.clone(),
                            model: model.id.clone(),
                            effort,
                        })
                    };
                    let before = app.sessions.drafts.len();
                    assert!(matches!(
                        app.prepare_mobile_request(device, create(Some("unknown".into())), cx),
                        Work::Ready(Response::Rejected(_))
                    ));
                    assert_eq!(app.sessions.drafts.len(), before);
                    let Work::Ready(Response::SessionInfo {
                        session,
                        controls: created,
                    }) = app.prepare_mobile_request(device, create(controls.effort.clone()), cx)
                    else {
                        panic!("missing draft")
                    };
                    assert_eq!(created.selected, controls.selected);
                    assert_eq!(
                        app.mobile_draft(-session.id).unwrap().profile_id.as_ref(),
                        Some(&profile)
                    );
                    while runtime.try_recv_command().is_some() {}
                    assert!(matches!(
                        app.prepare_mobile_request(
                            device,
                            Request::StartChat {
                                from: session.submission_target(),
                                id: [4; 16],
                                text: "First prompt".into()
                            },
                            cx
                        ),
                        Work::Prompt(_)
                    ));
                    let Some(RuntimeCommand::StartTask { settings, .. }) =
                        runtime.try_recv_command()
                    else {
                        panic!("missing first prompt")
                    };
                    assert_eq!(settings.harness, Some(Backend::OpenCode));
                    let started = settings.model.unwrap();
                    assert_eq!(Some((started.provider, started.id)), created.selected);
                    assert_eq!(settings.effort, created.effort);
                })
            });
        },
    );
}
