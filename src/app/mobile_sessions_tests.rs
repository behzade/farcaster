use super::*;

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

#[gpui::test]
fn desktop_opens_one_shared_session_browser(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(module_path!(), "::desktop_opens_one_shared_session_browser"),
        cx,
        |cx, app, _, _| {
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.open_remote_sessions(cx);
                    let first = app.mobile_sessions.browser.unwrap();
                    app.open_remote_sessions(cx);
                    assert_eq!(
                        first.window_id(),
                        app.mobile_sessions.browser.unwrap().window_id()
                    );
                })
            });
        },
    );
}
