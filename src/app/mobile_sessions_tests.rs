use super::*;

pub(super) fn chat(project: &Path, id: i64, archived: bool) -> SessionSummary {
    let title = format!("Thread {id}");
    let mut row = SessionSummary::from_cached(
        title.clone(),
        project.join(&title),
        project.to_owned(),
        title,
        String::new(),
        String::new(),
        None,
        std::time::UNIX_EPOCH + Duration::from_secs(id as u64),
        1,
        Default::default(),
        archived,
        false,
        String::new(),
    );
    row.app_session_id = id;
    row
}

#[gpui::test]
fn incompatible_peer_notices_are_scoped_and_do_not_repeat(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::incompatible_peer_notices_are_scoped_and_do_not_repeat"
        ),
        cx,
        |cx, app, _, _| {
            let device = DeviceKey::generate().public();
            let base = directory().unwrap();
            save_peer(
                &base,
                &Peer::new(device, "127.0.0.1:12345".parse().unwrap()).unwrap(),
            )
            .unwrap();
            save_device_name(&format!("name-{device}"), "My phone").unwrap();
            let requests = cx.update(|_, cx| app.update(cx, |app, cx| app.session_requests(cx)));
            let notify = update_notice(requests.clone());
            let notices = |cx: &mut gpui::VisualTestContext| {
                cx.run_until_parked();
                cx.update(|_, cx| {
                    app.read(cx)
                        .extensions
                        .active
                        .notifications
                        .iter()
                        .filter(|item| item.id.starts_with("session-update-"))
                        .map(|item| item.message.clone())
                        .collect::<Vec<_>>()
                })
            };
            notify(DeviceKey::generate().public(), Update::Client);
            assert!(notices(cx).is_empty());
            for _ in 0..3 {
                notify(device, Update::Client);
            }
            assert_eq!(
                notices(cx),
                ["Update Farcaster on My phone to reconnect to this desktop."]
            );

            let (reply, result) = async_channel::bounded(1);
            requests
                .try_send(Envelope::request(
                    device,
                    RequestOrigin::Lan,
                    Request::Identify {
                        name: "My phone".into(),
                    },
                    reply,
                ))
                .unwrap();
            assert!(notices(cx).is_empty());
            assert!(matches!(result.try_recv(), Ok(Response::Identified)));
            notify(device, Update::ServerForFeature);
            notify(device, Update::ServerForFeature);
            assert_eq!(
                notices(cx),
                ["Update Farcaster on this desktop to handle requests from My phone."]
            );
        },
    );
}

#[gpui::test]
fn paired_relay_dispatches_text_and_images_until_paused(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::paired_relay_dispatches_text_and_images_until_paused"
        ),
        cx,
        |cx, app, runtime, project| {
            let base = directory().unwrap();
            let url = link::parse_relay_url("https://relay.example.com/")
                .unwrap()
                .unwrap();
            fs::write(base.join("relay-url"), url.as_str()).unwrap();
            let control = relay_control::RelayControl::active(&base).unwrap();
            let device = DeviceKey::generate().public();
            let other_device = DeviceKey::generate().public();
            for peer in [device, other_device] {
                save_peer(
                    &base,
                    &Peer::new(peer, "127.0.0.1:12345".parse().unwrap()).unwrap(),
                )
                .unwrap();
            }
            let trust_file = crate::app::paths::data_dir()
                .unwrap()
                .join("project-trust.json");
            crate::projects::apply(
                &trust_file,
                project,
                crate::projects::TrustChoice::TrustProject,
            )
            .unwrap();

            let requests = cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let mut row = SessionSummary::from_cached(
                        "chat".into(),
                        project.join("chat"),
                        project.into(),
                        "Relay test".into(),
                        String::new(),
                        String::new(),
                        None,
                        std::time::SystemTime::now(),
                        1,
                        Default::default(),
                        false,
                        false,
                        String::new(),
                    );
                    row.app_session_id = 42;
                    app.sessions.all = vec![row].into();
                    app.session_requests(cx)
                })
            });
            while runtime.try_recv_command().is_some() {}

            let relay = RequestOrigin::Relay(url, control);
            let sync = |cx: &mut gpui::VisualTestContext, session, change| {
                let (reply, result) = async_channel::bounded(1);
                requests
                    .try_send(Envelope::request(
                        device,
                        relay.clone(),
                        match change {
                            Some(change) => Request::WriteDraft { session, change },
                            None => Request::ReadDraft {
                                session,
                                revision: None,
                            },
                        },
                        reply,
                    ))
                    .unwrap();
                cx.run_until_parked();
                result.try_recv().expect("draft response")
            };
            assert!(matches!(sync(cx, -1, None), Response::Rejected(_)));
            let Response::ComposerDraft(draft_base) = sync(cx, 42, None) else {
                panic!("missing draft");
            };
            let Response::ComposerDraft(parked) = sync(
                cx,
                42,
                Some(link::DraftEdit {
                    revision: draft_base.revision.clone(),
                    text: "parked edit".into(),
                }),
            ) else {
                panic!("parked write failed");
            };
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let row = app.mobile_session(42).unwrap();
                    let buffer = crate::sessions::session_buffer(row.harness, &row.path);
                    app.switch_composer_target(buffer, window, cx);
                    assert_eq!(app.composer.input.read(cx).value().as_ref(), "parked edit");
                })
            });
            let Response::ComposerDraft(active) = sync(
                cx,
                42,
                Some(link::DraftEdit {
                    revision: parked.revision,
                    text: "active edit".into(),
                }),
            ) else {
                panic!("active write failed");
            };
            let Response::ComposerDraft(conflict) = sync(
                cx,
                42,
                Some(link::DraftEdit {
                    revision: draft_base.revision,
                    text: "stale".into(),
                }),
            ) else {
                panic!("expected conflict");
            };
            assert_eq!(conflict.revision, active.revision);
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx).composer.input.read(cx).value().as_ref(),
                    "active edit"
                )
            });

            let prompt = |nonce| Request::Submit {
                target: SubmitTarget::Session(42),
                attachments: vec![],
                id: [nonce; 16],
                mode: Delivery::Queue,
                text: "From the phone $skill:commit, please".into(),
            };
            let mut jpeg = io::Cursor::new(Vec::new());
            image::DynamicImage::new_rgb8(1, 1)
                .write_to(&mut jpeg, image::ImageFormat::Jpeg)
                .unwrap();
            let jpeg = jpeg.into_inner();
            let photo = link::ImageAttachment::jpeg(&jpeg).expect("JPEG");
            let linked = Request::Submit {
                target: SubmitTarget::Session(42),
                id: [2; 16],
                mode: Delivery::Queue,
                text: "With an image".into(),
                attachments: vec![Upload::Image(photo.clone())],
            };
            let mut image = Upload::Image(photo);
            let wav = link::pcm_wav(&[1, 2]);
            let audio = Upload::File(link::FileUpload::new("recording.wav", &wav).expect("audio"));
            let combined = |id, file, image| Request::Submit {
                target: SubmitTarget::Session(42),
                id: [id; 16],
                mode: Delivery::Queue,
                text: String::new(),
                attachments: vec![file, image],
            };
            let assert_submitted = |cx: &mut gpui::VisualTestContext,
                                    device,
                                    origin,
                                    request,
                                    check_message: &dyn Fn(&str),
                                    image_count| {
                let (reply, result) = async_channel::bounded(1);
                requests
                    .try_send(Envelope::request(device, origin, request, reply))
                    .unwrap();
                cx.run_until_parked();
                let Some(RuntimeCommand::SendToSession {
                    submission_id,
                    message,
                    images,
                    ..
                }) = runtime.try_recv_command()
                else {
                    if let Ok(Response::Rejected(reason)) = result.try_recv() {
                        panic!("desktop rejected the request: {reason}");
                    }
                    panic!("expected request to reach the runtime");
                };
                check_message(&message);
                assert_eq!(images.len(), image_count);
                cx.update(|_, cx| {
                    app.update(cx, |app, _| {
                        app.mobile_prompt_result(
                            Some(&submission_id),
                            crate::agents::PromptOutcome::Accepted,
                        );
                    })
                });
                cx.run_until_parked();
                assert!(matches!(result.try_recv(), Ok(Response::Submitted)));
            };

            let text_only = |text: &str| assert_eq!(text, "From the phone $skill:commit, please");
            let (reply, result) = async_channel::bounded(1);
            requests
                .try_send(Envelope::request(device, relay.clone(), prompt(1), reply))
                .unwrap();
            cx.run_until_parked();
            let Some(RuntimeCommand::SendToSession { submission_id, .. }) =
                runtime.try_recv_command()
            else {
                panic!("missing first attempt");
            };
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    app.mobile_prompt_result(
                        Some(&submission_id),
                        PromptOutcome::RejectedBeforeAcceptance,
                    );
                })
            });
            cx.run_until_parked();
            assert!(matches!(
                result.try_recv(),
                Ok(Response::Rejected(Rejection::Message(_)))
            ));
            assert_submitted(cx, device, relay.clone(), prompt(1), &text_only, 0);
            let (reply, result) = async_channel::bounded(1);
            requests
                .try_send(Envelope::request(device, relay.clone(), prompt(1), reply))
                .unwrap();
            cx.run_until_parked();
            assert!(matches!(result.try_recv(), Ok(Response::Submitted)));
            assert!(runtime.try_recv_command().is_none());
            let check_photo = |file: &crate::conversation::FileAttachment| {
                let info = file.metadata.as_ref().expect("photo description");
                assert_eq!(info.media_type, "image/jpeg");
                assert_eq!(fs::read(&file.path).expect("paired image"), jpeg);
            };
            assert_submitted(
                cx,
                device,
                relay.clone(),
                linked,
                &|text| {
                    let (body, files) = crate::conversation::split_prompt_files(text);
                    assert_eq!(body, "With an image");
                    assert_eq!(files.len(), 1);
                    check_photo(&files[0]);
                },
                0,
            );
            assert_submitted(
                cx,
                device,
                relay.clone(),
                combined(7, audio, image.clone()),
                &|text| {
                    let (body, files) = crate::conversation::split_prompt_files(text);
                    assert!(body.is_empty());
                    assert_eq!(files.len(), 2);
                    assert_eq!(files[0].name, "upload-recording.wav");
                    assert_eq!(fs::read(&files[0].path).expect("paired recording"), wav);
                    check_photo(&files[1]);
                },
                0,
            );
            let mut log =
                Upload::File(link::FileUpload::new("log.txt", b"sample text").expect("text file"));
            assert!(log.toggle_inline() && image.toggle_inline());
            assert_submitted(
                cx,
                device,
                relay.clone(),
                combined(8, log, image),
                &|text| {
                    let (body, files) = crate::conversation::split_prompt_files(text);
                    assert!(body.is_empty());
                    assert_eq!(files[0].name, "upload-log.txt");
                    assert!(text.contains("sample text"));
                },
                1,
            );
            assert_eq!(
                relay_control::recent_peer_route(&base, device),
                Some(DeviceRoute::Relay)
            );

            for per_device in [true, false] {
                if per_device {
                    relay_control::set_peer_paused(&base, device, true).unwrap();
                } else {
                    relay_control::set_peer_paused(&base, device, false).unwrap();
                    relay_control::set_paused(&base, true).unwrap();
                }
                let (reply, result) = async_channel::bounded(1);
                requests
                    .try_send(Envelope::request(device, relay.clone(), prompt(3), reply))
                    .unwrap();
                cx.run_until_parked();
                assert!(matches!(result.try_recv(), Ok(Response::Rejected(_))));
                assert!(runtime.try_recv_command().is_none());

                assert_submitted(
                    cx,
                    device,
                    RequestOrigin::Lan,
                    prompt(if per_device { 4 } else { 5 }),
                    &text_only,
                    0,
                );
                assert_eq!(
                    relay_control::recent_peer_route(&base, device),
                    Some(DeviceRoute::Direct)
                );
                if per_device {
                    assert_submitted(cx, other_device, relay.clone(), prompt(6), &text_only, 0);
                }
            }
        },
    );
}

#[tokio::test]
async fn paired_device_connects_after_desktop_lan_port_becomes_available() {
    let occupied = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let std::net::SocketAddr::V4(address) = occupied.local_addr().unwrap() else {
        unreachable!();
    };
    let directory = tempfile::tempdir().unwrap();
    let identity =
        farcaster_pairing::load_or_create_identity(&directory.path().join("device.key")).unwrap();
    let desktop = identity.public();
    let phone = farcaster_pairing::DeviceKey::generate();
    let phone_id = phone.public();
    fs::write(
        directory.path().join(format!("peer-{phone_id}")),
        "127.0.0.1:12345",
    )
    .unwrap();
    let (requests, incoming) = async_channel::bounded(1);
    let mut listener = tokio::spawn(serve_lan(
        directory.path().to_owned(),
        address,
        identity,
        requests,
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut listener)
            .await
            .is_err(),
        "the listener stopped after the first bind failure",
    );
    drop(occupied);

    let client = tokio::time::timeout(Duration::from_secs(12), async {
        let peer = Peer::new(desktop, address).unwrap();
        loop {
            if let Ok(client) = link::Client::connect_direct(phone.clone(), &peer).await {
                break client;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("desktop LAN endpoint did not recover");
    let request = link::RemoteRequest::Identify {
        name: "Phone".into(),
    };
    let answer = async {
        let Envelope::Request(device, origin, request, reply) = incoming.recv().await.unwrap()
        else {
            panic!("expected request")
        };
        assert_eq!(device, phone_id);
        assert_eq!(origin, RequestOrigin::Lan);
        assert!(matches!(*request, Request::Identify { name } if name == "Phone"));
        reply.send(Response::Identified).await.unwrap();
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(8), async {
        tokio::join!(client.request(request), answer)
    })
    .await
    .expect("desktop LAN endpoint did not handle the request");
    assert!(matches!(result.unwrap(), link::RemoteResponse::Identified));
    incoming.close();
    tokio::time::timeout(Duration::from_secs(3), listener)
        .await
        .expect("desktop LAN listener did not stop on dispatcher shutdown")
        .unwrap()
        .unwrap();
}

fn finish_submission(
    app: &mut FarcasterApp,
    device: DeviceId,
    request: Request,
    cx: &mut Context<FarcasterApp>,
) -> Work {
    match app.prepare_mobile_request(device, request, cx) {
        Work::Upload(pending) => pending.prepare(device).unwrap()(app),
        work => work,
    }
}

pub(super) fn finish_setup(
    app: &mut FarcasterApp,
    device: DeviceId,
    request: Request,
    cx: &mut Context<FarcasterApp>,
) -> Work {
    let Request::SetupChat { project, setup } = request else {
        panic!("expected chat setup")
    };
    let result = app
        .mobile_setup_request(device, project, setup)
        .and_then(|r| r.run())
        .and_then(|answer| app.apply_mobile_setup(answer, cx));
    Work::Ready(result.unwrap_or_else(|message| Response::Rejected(message.into())))
}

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
                    let Response::Catalog { sessions, .. } = futures::executor::block_on(app.prepare_mobile_request(
                        device, Request::catalog(String::new(), 0), cx,
                    ).finish()) else { panic!("expected catalog") };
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
    let mut selections = vec![SessionControlSelection::Model(Box::new(model))];
    let session_effort = Some("high".to_owned());
    assert_eq!(
        resolve_controls(selections.clone(), session_effort.clone()).1,
        session_effort
    );
    selections.push(SessionControlSelection::Effort(None));
    assert_eq!(resolve_controls(selections, session_effort).1, None);
}

const LAUNCH_MODEL: &str = "reasoner";
const LAUNCH_PROFILE: &str = "88c06323-e80e-42ed-801d-4c362c738530";

fn configure_launch(app: &mut FarcasterApp, path: &Path) {
    app.settings
        .harness_profiles
        .replace(vec![crate::agents::HarnessProfile {
            id: LAUNCH_PROFILE.into(),
            name: "Fixture".into(),
            backend: Backend::OpenCode,
            executable: "/bin/sh".into(),
            data_directory: None,
        }])
        .unwrap();
    let snapshot = Arc::make_mut(&mut app.snapshot);
    snapshot.project = path.into();
    snapshot.harness = Some(Backend::OpenCode);
    snapshot.profile_id = Some(LAUNCH_PROFILE.into());
    snapshot.models = vec![Model {
        id: LAUNCH_MODEL.into(),
        name: "Reasoner".into(),
        provider: "example".into(),
        reasoning: true,
        efforts: Some(vec!["high".into()]),
        adapter_data: None,
        context_window: 0,
        service_tiers: Vec::new(),
        resolved_model: None,
        access_modes: None,
    }];
}

fn launch_settings(key: [u8; 16]) -> link::LaunchSettings {
    link::LaunchSettings {
        key,
        new_directory: false,
        mode_revision: 0,
        directory: None,
        backend: "opencode".into(),
        profile: Some(LAUNCH_PROFILE.into()),
        provider: "example".into(),
        model: LAUNCH_MODEL.into(),
        effort: None,
    }
}

fn project_uid(path: &Path) -> link::ProjectId {
    link::ProjectId(
        persistence::open()
            .unwrap()
            .project_location(path)
            .unwrap()
            .uid,
    )
}

fn launch_fixture(
    app: &mut FarcasterApp,
    device: DeviceId,
    path: &Path,
    cx: &mut Context<FarcasterApp>,
) -> (link::Session, link::Controls) {
    configure_launch(app, path);
    let request = Request::SetupChat {
        project: mobile_project_id(path),
        setup: link::ChatSetup::Launch {
            expected_project: project_uid(path),
            settings: launch_settings([51; 16]),
        },
    };
    match finish_setup(app, device, request, cx) {
        Work::Ready(Response::SessionInfo { session, controls }) => (session, controls),
        Work::Ready(Response::Rejected(e)) => panic!("{e}"),
        Work::Ready(Response::ApprovalRequired(e)) => panic!("{e}"),
        _ => panic!("missing project draft"),
    }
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
            let workspace = workspace.canonicalize().unwrap();
            let workspace = workspace.as_path();
            let first = workspace.join("first/shared");
            let second = workspace.join("second/shared");
            fs::create_dir_all(&first).unwrap();
            fs::create_dir_all(&second).unwrap();
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let updated = std::time::UNIX_EPOCH + std::time::Duration::from_secs(2);
                    let mut row = SessionSummary::from_cached(
                        "chat".into(),
                        first.join("chat"),
                        first.clone(),
                        "Recent chat".into(),
                        String::new(),
                        String::new(),
                        None,
                        updated,
                        1,
                        Default::default(),
                        false,
                        false,
                        String::new(),
                    );
                    row.app_session_id = 42;
                    app.sessions.all = vec![row].into();
                    app.project.registered = vec![second.clone(), first.clone()];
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
                    let Response::Projects { projects } = futures::executor::block_on(
                        app.prepare_mobile_request(device, Request::Projects, cx)
                            .finish(),
                    ) else {
                        panic!("expected projects");
                    };
                    assert_eq!(projects.len(), 2);
                    assert_eq!(projects[0].label, "first/shared");
                    assert_eq!(projects[1].label, "second/shared");
                    assert_eq!(projects[0].updated_ms, Some(2_000));
                    assert_eq!(projects[1].updated_ms, None);
                    assert!(matches!(
                        finish_setup(
                            app,
                            device,
                            Request::SetupChat {
                                project: mobile_project_id(workspace),
                                setup: link::ChatSetup::Harnesses,
                            },
                            cx
                        ),
                        Work::Ready(Response::Rejected(_))
                    ));
                    let (session, _) = launch_fixture(app, device, &second, cx);
                    assert_eq!(app.mobile_draft(-session.id).unwrap().project, second);
                    while runtime.try_recv_command().is_some() {}
                    assert!(matches!(
                        finish_submission(
                            app,
                            device,
                            Request::Submit {
                                target: SubmitTarget::Draft(session.id),
                                mode: Delivery::Queue,
                                attachments: vec![],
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
            let project = project.canonicalize().unwrap();
            let project = project.as_path();
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.all.clear();
                    app.sessions.selected_draft = None;
                    app.project.registered = vec![project.into()];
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
                    let (session, controls) = launch_fixture(app, device, project, cx);
                    assert!(session.id < 0);
                    assert_eq!(controls.models.len(), 1);
                    let catalog = Request::catalog(String::new(), 0);
                    let Response::Catalog { sessions, .. } = futures::executor::block_on(
                        app.prepare_mobile_request(device, catalog, cx).finish(),
                    ) else {
                        panic!("expected a catalog")
                    };
                    assert!(sessions.iter().any(|row| row.id == session.id));
                    let select = Request::SetControls {
                        session: session.id,
                        provider: "example".into(),
                        model: LAUNCH_MODEL.into(),
                        effort: Some("high".into()),
                    };
                    assert!(matches!(
                        app.prepare_mobile_request(device, select, cx),
                        Work::Ready(Response::SessionInfo { .. })
                    ));
                    while runtime.try_recv_command().is_some() {}
                    let first_message = Request::Submit {
                        target: SubmitTarget::Draft(session.id),
                        mode: Delivery::Queue,
                        attachments: vec![],
                        id: [1; 16],
                        text: "First message".into(),
                    };
                    assert!(matches!(
                        finish_submission(app, device, first_message, cx),
                        Work::Prompt(_)
                    ));
                    let Some(RuntimeCommand::StartTask { id, settings, .. }) =
                        runtime.try_recv_command()
                    else {
                        panic!("missing runtime command")
                    };
                    assert_eq!(app.mobile_draft(-session.id).unwrap().id, id);
                    assert_eq!(settings.project, project);
                    assert_eq!(settings.model.unwrap().id, LAUNCH_MODEL);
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
                    let profile = LAUNCH_PROFILE.to_owned();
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
                        finish_setup(app, device, setup(ChatSetup::Harnesses), cx)
                    else {
                        panic!("missing harnesses")
                    };
                    assert_eq!(choices[preferred.unwrap()].profile.as_ref(), Some(&profile));
                    let models = || {
                        setup(ChatSetup::Models {
                            directory: None,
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
                    let Work::Ready(Response::ChatModels(controls)) =
                        finish_setup(app, device, models(), cx)
                    else {
                        panic!("missing catalog")
                    };
                    assert_eq!(
                        controls.selected,
                        Some((model.provider.clone(), model.id.clone()))
                    );
                    assert_eq!(controls.effort.as_deref(), Some("max"));
                    store.save_session_control_defaults(&[]).unwrap();
                    let Work::Ready(Response::ChatModels(native)) =
                        finish_setup(app, device, models(), cx)
                    else {
                        panic!("missing catalog")
                    };
                    assert_eq!(
                        native.selected,
                        Some(("opencode-go".into(), "step-5".into()))
                    );
                    let uid = project_uid(project);
                    let create = |effort| {
                        setup(ChatSetup::Launch {
                            expected_project: uid,
                            settings: link::LaunchSettings {
                                key: [42; 16],
                                new_directory: false,
                                mode_revision: 0,
                                directory: None,
                                backend: "opencode".into(),
                                profile: Some(profile.clone()),
                                provider: model.provider.clone(),
                                model: model.id.clone(),
                                effort,
                            },
                        })
                    };
                    let before = app.sessions.drafts.len();
                    assert!(matches!(
                        finish_setup(app, device, create(Some("unknown".into())), cx),
                        Work::Ready(Response::Rejected(_))
                    ));
                    assert_eq!(app.sessions.drafts.len(), before);
                    let Work::Ready(Response::SessionInfo {
                        session,
                        controls: created,
                    }) = finish_setup(app, device, create(controls.effort.clone()), cx)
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
                        finish_submission(
                            app,
                            device,
                            Request::Submit {
                                target: SubmitTarget::Draft(session.id),
                                mode: Delivery::Queue,
                                attachments: vec![],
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

#[cfg(unix)]
#[gpui::test]
fn project_launch_creates_one_worktree_and_keeps_manual_directory_one_use(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_prepared_offline_app(
        concat!(
            module_path!(),
            "::project_launch_creates_one_worktree_and_keeps_manual_directory_one_use"
        ),
        cx,
        |path| {
            for args in [
                vec!["init", "-q"],
                vec![
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.org",
                    "commit",
                    "-qm",
                    "base",
                    "--allow-empty",
                ],
            ] {
                assert!(
                    std::process::Command::new("git")
                        .arg("-C")
                        .arg(path)
                        .args(args)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            crate::app::project::trust::apply(path, crate::projects::TrustChoice::TrustProject)
                .unwrap();
        },
        |cx, app, runtime, source| {
            let project = source.canonicalize().unwrap();
            let _shared = persistence::initialize().unwrap();
            let manual = tempfile::tempdir().unwrap();
            let linked = manual.path().join("existing");
            assert!(
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&project)
                    .args(["worktree", "add", "--detach"])
                    .arg(&linked)
                    .status()
                    .unwrap()
                    .success()
            );
            let linked = linked.canonicalize().unwrap();
            crate::app::project::trust::apply(&linked, crate::projects::TrustChoice::TrustProject)
                .unwrap();
            let device = farcaster_pairing::DeviceKey::generate().public();
            let uid = project_uid(&project);
            let launch =
                |expected_project, directory: Option<link::ProjectId>| Request::SetupChat {
                    project: mobile_project_id(&project),
                    setup: link::ChatSetup::Launch {
                        expected_project,
                        settings: link::LaunchSettings {
                            mode_revision: 1,
                            new_directory: directory.is_none(),
                            directory,
                            ..launch_settings(if directory.is_some() {
                                [9; 16]
                            } else {
                                [8; 16]
                            })
                        },
                    },
                };
            let managed = crate::app::paths::data_dir().unwrap().join("worktrees");
            let (rx, label) = cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.project.registered = vec![project.clone()];
                    configure_launch(app, &project);
                    let discovery = app.prepare_mobile_request(device, Request::Projects, cx);
                    let Response::Projects { projects } =
                        futures::executor::block_on(discovery.finish())
                    else {
                        panic!("missing project")
                    };
                    let location = &projects[0].locations;
                    assert!(!location.new_directory);
                    assert!(
                        location
                            .directories
                            .iter()
                            .any(|d| d.0 == mobile_project_id(&linked))
                    );
                    assert!(!managed.exists());
                    let work = app.prepare_mobile_request(device, launch(uid, None), cx);
                    match work {
                        Work::Launch(rx) => (rx, projects[0].label.clone()),
                        Work::Ready(Response::Rejected(e)) => panic!("{e}"),
                        _ => panic!("expected worktree creation"),
                    }
                })
            });
            cx.run_until_parked();
            let session = match rx.try_recv().unwrap() {
                Response::SessionInfo { session, .. } => session,
                Response::Rejected(e) => panic!("{e}"),
                _ => panic!("expected draft"),
            };
            assert_eq!(session.project, label);
            let (replay, moved) = cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    // A phone can reconnect before the desktop loads the checkout list.
                    app.project.clear_defaults();
                    let request = launch(uid, None);
                    let Work::Launch(replay) = app.prepare_mobile_request(device, request, cx)
                    else {
                        panic!("expected replay validation")
                    };
                    let request = launch(link::ProjectId([0; 16]), None);
                    let Work::Launch(moved) = app.prepare_mobile_request(device, request, cx)
                    else {
                        panic!("expected replay validation")
                    };
                    (replay, moved)
                })
            });
            cx.run_until_parked();
            let Response::SessionInfo { session: again, .. } = replay.try_recv().unwrap() else {
                panic!("expected the existing draft")
            };
            assert_eq!(again.id, session.id);
            assert_eq!(again.project, label);
            assert!(matches!(moved.try_recv().unwrap(), Response::Rejected(_)));
            let second = cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let dir = app.mobile_draft(-session.id).unwrap().project.clone();
                    assert!(dir.starts_with(managed.canonicalize().unwrap()));
                    assert!(dir.join(".git").is_file());
                    let query = project.file_name().unwrap().to_string_lossy().to_string();
                    let catalog =
                        app.prepare_mobile_request(device, Request::catalog(query, 0), cx);
                    let Response::Catalog { sessions, .. } =
                        futures::executor::block_on(catalog.finish())
                    else {
                        panic!("missing catalog")
                    };
                    assert!(
                        sessions
                            .iter()
                            .any(|row| row.id == session.id && row.project_uid.is_some())
                    );
                    // The manual checkout advertises its own model catalog.
                    persistence::open()
                        .unwrap()
                        .save_configuration_catalogs(&[
                            crate::storage::CachedConfigurationCatalog {
                                harness: Backend::OpenCode,
                                profile_id: Some(LAUNCH_PROFILE.into()),
                                project: linked.clone(),
                                catalog: crate::agents::ConfigurationCatalog {
                                    models: app.snapshot.models.clone(),
                                    ..Default::default()
                                },
                            },
                        ])
                        .unwrap();
                    let Work::Ready(Response::SessionInfo {
                        session: manual, ..
                    }) = finish_setup(
                        app,
                        device,
                        launch(uid, Some(mobile_project_id(&linked))),
                        cx,
                    )
                    else {
                        panic!("manual launch failed")
                    };
                    assert_eq!(manual.project, session.project);
                    assert_eq!(app.mobile_draft(-manual.id).unwrap().project, linked);
                    assert!(
                        persistence::open()
                            .unwrap()
                            .project_location(&project)
                            .unwrap()
                            .new_directory
                    );
                    while runtime.try_recv_command().is_some() {}
                    assert!(matches!(
                        finish_submission(
                            app,
                            device,
                            Request::Submit {
                                target: SubmitTarget::Draft(session.id),
                                mode: Delivery::Queue,
                                attachments: vec![],
                                id: [4; 16],
                                text: "hello".into()
                            },
                            cx
                        ),
                        Work::Prompt(_)
                    ));
                    let Some(RuntimeCommand::StartTask { settings, .. }) =
                        runtime.try_recv_command()
                    else {
                        panic!("runtime did not get first message")
                    };
                    assert_eq!(settings.project, dir);
                    assert_eq!(settings.model.unwrap().id, LAUNCH_MODEL);
                    dir
                })
            });
            assert!(second.is_dir());
        },
    );
}

#[gpui::test]
fn mobile_retry_replays_promoted_draft_after_rejection_and_restart(cx: &mut gpui::TestAppContext) {
    use crate::storage::{PromptSubmission, SessionRepository};
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::mobile_retry_replays_promoted_draft_after_rejection_and_restart"
        ),
        cx,
        |cx, app, runtime, project| {
            let project = project.canonicalize().unwrap();
            let project = project.as_path();
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.all.clear();
                    app.project.registered = vec![project.into()];
                    crate::projects::apply(
                        &crate::app::paths::data_dir().unwrap().join("project-trust.json"),
                        project,
                        crate::projects::TrustChoice::TrustProject,
                    ).unwrap();
                    let device = DeviceKey::generate().public();
                    let (session, _) = launch_fixture(app, device, project, cx);
                    let id = -session.id;
                    let draft = app.mobile_draft(id).unwrap().clone();
                    let target = crate::sessions::draft_target(&draft.id);
                    let request = |target| Request::Submit {
                        target,
                        mode: Delivery::Queue,
                        attachments: vec![],
                        id: [7; 16],
                        text: "Send once".into(),
                    };
                    let start = || request(SubmitTarget::Draft(-id));
                    while runtime.try_recv_command().is_some() {}
                    let enqueue = |submission_id: &str| persistence::shared().unwrap()
                        .submit_prompt(PromptSubmission {
                            client_submission_id: Some(submission_id),
                            target: &target,
                            harness: draft.harness.unwrap(),
                            project,
                            session: None,
                            profile_id: draft.profile_id.as_deref(),
                            provisional_title: None,
                            mode: PromptMode::Normal,
                            message: "Send once",
                            display_message: None,
                            invocation: None,
                            images: &[],
                        }).unwrap().outbox_id;
                    let Work::Upload(duplicate) = app.prepare_mobile_request(device, start(), cx) else {
                        panic!("missing pending submission");
                    };
                    let duplicate = duplicate.prepare(device).unwrap();
                    let first = finish_submission(app, device, start(), cx);
                    assert!(matches!(duplicate(app),
                        Work::Ready(Response::Rejected(Rejection::DeliveryUnknown))));
                    let Some(RuntimeCommand::StartTask { submission_id, .. }) = runtime.try_recv_command() else {
                        panic!("missing first start");
                    };
                    let rejected = enqueue(&submission_id);
                    app.confirm_draft_submission(&draft.id, None);
                    assert!(matches!(finish_submission(app, device, start(), cx),
                        Work::Ready(Response::Rejected(Rejection::DeliveryUnknown))));
                    persistence::open().unwrap().reject_queued_prompt(rejected).unwrap();
                    app.mobile_prompt_result(Some(&submission_id), PromptOutcome::RejectedBeforeAcceptance);
                    assert!(matches!(futures::executor::block_on(first.finish()),
                        Response::Rejected(Rejection::Message(_))));
                    let retry = finish_submission(app, device, start(), cx);
                    let Some(RuntimeCommand::StartTask { submission_id: retried, .. }) = runtime.try_recv_command() else {
                        panic!("desktop blocked a rejected prompt");
                    };
                    assert_eq!(submission_id, retried);
                    let sent = enqueue(&retried);
                    assert_ne!(sent, rejected);
                    app.mobile_prompt_result(Some(&retried), PromptOutcome::DeliveryUnknown);
                    assert!(matches!(futures::executor::block_on(retry.finish()),
                        Response::Rejected(Rejection::DeliveryUnknown)));
                    app.mobile_sessions.recent.clear();
                    assert!(matches!(finish_submission(app, device, start(), cx),
                        Work::Ready(Response::Rejected(Rejection::DeliveryUnknown))));
                    let Work::Upload(stale) = app.prepare_mobile_request(device, start(), cx) else {
                        panic!("missing replay");
                    };
                    let stale = stale.prepare(device).unwrap();
                    let mut row = chat(project, id, false);
                    row.harness = draft.harness.unwrap();
                    persistence::open().unwrap().complete_delivered_prompt(
                        sent, &target, Some(&row.path), "late", true,
                    ).unwrap();
                    app.sessions.drafts.clear();
                    app.sessions.all = vec![row].into();
                    app.mobile_prompt_result(Some(&retried), PromptOutcome::Accepted);
                    assert!(matches!(stale(app),
                        Work::Ready(Response::ChatStarted { session }) if session.id == id && !session.draft));
                    app.mobile_sessions.recent.clear();
                    assert!(matches!(finish_submission(app, device, start(), cx),
                        Work::Ready(Response::ChatStarted { session }) if session.id == id && !session.draft));
                    // A fresh nonce cannot send to a promoted draft. Reject it
                    // before writing the attachment snapshot.
                    let stale = Request::Submit {
                        target: SubmitTarget::Draft(-id),
                        mode: Delivery::Queue,
                        text: String::new(),
                        id: [4; 16],
                        attachments: vec![Upload::File(
                            link::FileUpload::new("stale.txt", b"stale").unwrap(),
                        )],
                    };
                    assert!(matches!(finish_submission(app, device, stale, cx),
                        Work::Ready(Response::Rejected(Rejection::SessionMissing))));
                    assert!(!crate::app::composer::files::directory().unwrap().exists());
                    let existing = || request(SubmitTarget::Session(id));
                    assert!(matches!(finish_submission(app, device, existing(), cx),
                        Work::Ready(Response::Submitted)));
                    assert!(runtime.try_recv_command().is_none());
                    let other = DeviceKey::generate().public();
                    assert!(matches!(finish_submission(app, other, existing(), cx), Work::Prompt(_)));
                    assert!(matches!(runtime.try_recv_command(),
                        Some(RuntimeCommand::SendToSession { submission_id: other_id, .. }) if other_id != submission_id));
                });
            });
        },
    );
}
