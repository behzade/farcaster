use super::*;

#[tokio::test]
async fn discovery_recovers_when_its_port_becomes_available() {
    let occupied = tokio::net::UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("occupy discovery port");
    let SocketAddr::V4(address) = occupied.local_addr().expect("occupied socket address") else {
        unreachable!();
    };
    let phone = tokio::net::UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("bind discovery client socket");
    let id = crate::DeviceKey::generate().public();
    let discovery =
        tokio_util::task::AbortOnDropHandle::new(tokio::spawn(serve_discovery(address, id)));
    let mut packet = [0; 48];
    packet[..8].copy_from_slice(DISCOVERY_TAG);
    packet[8..40].copy_from_slice(id.as_bytes());
    phone
        .send_to(&packet, address)
        .await
        .expect("probe occupied port");
    let mut received = [0; 48];
    occupied
        .recv_from(&mut received)
        .await
        .expect("receive probe on occupied port");
    // Let the first bind fail before freeing the discovery port.
    tokio::time::sleep(Duration::from_millis(50)).await;
    drop(occupied);
    timeout(Duration::from_secs(4), async {
        loop {
            phone
                .send_to(&packet, address)
                .await
                .expect("send discovery probe");
            if let Ok(Ok((length, sender))) =
                timeout(Duration::from_millis(50), phone.recv_from(&mut received)).await
            {
                assert_eq!(sender, SocketAddr::V4(address));
                assert_eq!(length, packet.len());
                assert_eq!(received, packet);
                break;
            }
        }
    })
    .await
    .expect("discovery responds after the port is released");
    drop(discovery);
}
use std::sync::atomic::{AtomicBool, Ordering};

#[tokio::test]
async fn dial_skips_off_network_addresses_and_races_eligible_routes() {
    let phone = DeviceKey::generate();
    let phone_id = phone.public();
    let desktop = DeviceKey::generate();
    let desktop_id = desktop.public();
    let (ready, address) = tokio::sync::oneshot::channel();
    let host = tokio::spawn(serve(
        desktop,
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        |address| {
            let _ = ready.send(address);
        },
        move |device| device == phone_id,
        |_, _| {},
        |_, _| async { Response::Identified },
    ));
    let live = address.await.expect("receive live host address");
    let silent = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind silent route");
    let SocketAddr::V4(stale) = silent.local_addr().expect("silent route address") else {
        unreachable!()
    };
    let routes =
        [stale, live].map(|address| Peer::new(desktop_id, address).expect("construct peer route"));
    let other_network =
        [Ipv4Subnet::new(Ipv4Addr::new(192, 168, 250, 1), 24)
            .expect("construct off-network subnet")];
    assert!(matches!(
        Client::connect_routes(phone.clone(), &routes, &[], Some(&other_network)).await,
        Err(Error::Connection)
    ));

    let subnet = [Ipv4Subnet::new(Ipv4Addr::LOCALHOST, 32).expect("construct loopback subnet")];
    let client = timeout(
        Duration::from_secs(2),
        with_relay_fallback(
            Client::connect_routes(phone, &routes, &[], Some(&subnet)),
            async { panic!("relay tried while a direct LAN address was reachable") },
        ),
    )
    .await
    .expect("the silent eligible address blocked a working address")
    .expect("dial live LAN route");
    assert_eq!(client.lan_address(), Some(live));
    assert!(matches!(
        client
            .request(RemoteRequest::Identify {
                name: "Phone".into()
            })
            .await
            .expect("identify paired client"),
        RemoteResponse::Identified
    ));
    client.retire();
    assert!(matches!(
        client.request(RemoteRequest::Projects).await,
        Err(Error::Connection)
    ));
    host.abort();
}

#[test]
fn subnet_matching_uses_the_actual_prefix_length() {
    let subnet =
        Ipv4Subnet::new(Ipv4Addr::new(10, 22, 10, 41), 23).expect("construct fixture subnet");
    assert!(subnet.contains(Ipv4Addr::new(10, 22, 11, 99)));
    assert!(!subnet.contains(Ipv4Addr::new(10, 22, 12, 1)));
    assert!(!subnet.contains(Ipv4Addr::new(192, 168, 1, 166)));
    assert!(Ipv4Subnet::new(Ipv4Addr::UNSPECIFIED, 0).is_none());
}

pub(super) fn jpeg_payload(length: usize) -> Vec<u8> {
    let mut bytes = vec![42; length];
    bytes[..2].copy_from_slice(&[0xff, 0xd8]);
    bytes[length - 2..].copy_from_slice(&[0xff, 0xd9]);
    bytes
}

#[tokio::test]
async fn session_rpc_rejects_unpaired_keys_and_carries_authenticated_actions() {
    let server = DeviceKey::generate();
    let server_id = server.public();
    let phone = DeviceKey::generate();
    let phone_id = phone.public();
    let approved = Arc::new(AtomicBool::new(true));
    let allow = approved.clone();
    let voice_entered = Arc::new(tokio::sync::Notify::new());
    let voice_release = Arc::new(tokio::sync::Notify::new());
    let entered = voice_entered.clone();
    let release = voice_release.clone();
    let prompt_entered = Arc::new(tokio::sync::Notify::new());
    let prompt_release = Arc::new(tokio::sync::Notify::new());
    let waiting_prompt = prompt_entered.clone();
    let finish_prompt = prompt_release.clone();
    let (ready, address) = tokio::sync::oneshot::channel();
    let host = tokio::spawn(serve(
        server,
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        move |address| {
            let _ = ready.send(address);
        },
        move |peer| peer == phone_id && allow.load(Ordering::Relaxed),
        |_, _| {},
        move |peer, request| {
            let entered = entered.clone();
            let release = release.clone();
            let waiting_prompt = waiting_prompt.clone();
            let finish_prompt = finish_prompt.clone();
            async move {
                assert_eq!(peer, phone_id);
                match request {
                    Request::Catalog { query, offset, .. } => {
                        assert_eq!((query.as_str(), offset), ("farcaster", 0));
                        Response::Catalog {
                            counts: SidebarCounts::default(),
                            machine_name: "Desktop".into(),
                            sessions: vec![],
                        }
                    }
                    Request::Transcript {
                        session: 9,
                        query:
                            TranscriptQuery::Refresh {
                                revision: 12,
                                edit_last: false,
                            },
                    } => Response::Current,
                    Request::Transcript {
                        session: 9,
                        query: TranscriptQuery::Before(1),
                    } => {
                        let mut conversation = farcaster_conversation::ConversationState::default();
                        conversation.push_extension_notice("Actual transcript row".to_owned());
                        Response::Transcript {
                            revision: 12,
                            page: Transcript {
                                question: None,
                                context_percent: None,
                                first: 0,
                                total: 2,
                                rows: vec![Arc::new(Row::from_item(0, &conversation.items[0]))],
                                running: true,
                                status: Some(RunStatus::Compacting),
                                steering: 0,
                                queued: 1,
                            },
                        }
                    }
                    Request::Submit {
                        target: SubmitTarget::Session(9),
                        attachments,
                        mode: Delivery::Queue | Delivery::Steer,
                        text,
                        ..
                    } if attachments.is_empty() => {
                        if text == "Wait for Stop" {
                            waiting_prompt.notify_one();
                            finish_prompt.notified().await;
                        } else {
                            assert!(matches!(
                                text.as_str(),
                                "Review this" | "Fixture transcription"
                            ));
                        }
                        Response::Submitted
                    }
                    Request::AnswerQuestions {
                        session: 9,
                        response,
                    } => {
                        assert_eq!(response.id, "batch");
                        assert_eq!(response.answers["choice"], ["Yes"]);
                        Response::Submitted
                    }
                    Request::Stop { session: 9 } => Response::StopRequested,
                    Request::CheckDictation => Response::DictationAvailable(true),
                    Request::SaveVoicePart { pcm: audio, .. } => {
                        assert_eq!(audio.len(), 80_000);
                        assert!(
                            audio
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .all(|chunk| *chunk == [1, 2, 3, 4])
                        );
                        Response::VoicePartSaved
                    }
                    Request::TranscribeVoicePart { .. } => {
                        entered.notify_one();
                        release.notified().await;
                        Response::Dictated {
                            text: "Fixture transcription".to_owned(),
                        }
                    }
                    Request::Submit {
                        target: SubmitTarget::Draft(from),
                        text,
                        ..
                    } => {
                        assert_eq!((from, text.as_str()), (-9, "Start a chat"));
                        Response::ChatStarted {
                            session: Session {
                                sidebar: None,
                                draft: false,
                                id: 12,
                                title: text,
                                project: "farcaster".to_owned(),
                                backend: "test".to_owned(),
                                preview: String::new(),
                                running: true,
                                project_uid: None,
                                status: None,
                                updated_ms: None,
                            },
                        }
                    }
                    Request::Submit {
                        target: SubmitTarget::Session(9),
                        mode: Delivery::Queue,
                        text,
                        attachments,
                        ..
                    } => {
                        assert!(text.is_empty());
                        match &attachments[..] {
                            [Upload::Image(image)] => {
                                assert_eq!(image.bytes(), jpeg_payload(320 * 1024))
                            }
                            [Upload::File(file)] => {
                                assert_eq!(file.name(), "trace.zip");
                                assert_eq!(file.bytes(), [0, 0xff].repeat(300 * 1024));
                            }
                            _ => panic!("one attachment expected"),
                        }
                        Response::Submitted
                    }
                    _ => panic!("unexpected test request"),
                }
            }
        },
    ));
    let address = address.await.expect("receive fixture server address");
    let peer = Peer::new(server_id, address).expect("construct fixture peer");
    let session_key = MachineSessionId::new(server_id, 9);
    let catalog = || RemoteRequest::catalog("farcaster".to_owned(), 0);
    let stranger = Client::connect(DeviceKey::generate(), &peer)
        .await
        .expect("connect unpaired client to transport");
    assert!(stranger.request(catalog()).await.is_err());
    let wrong_key = Peer::new(DeviceKey::generate().public(), address)
        .expect("construct peer with mismatched key");
    assert!(
        Client::connect_direct(phone.clone(), &wrong_key)
            .await
            .is_err()
    );
    let client = Client::connect_direct(phone, &peer)
        .await
        .expect("connect paired client directly");
    assert!(matches!(
        client
            .request(RemoteRequest::SessionInfo {
                session: MachineSessionId::new(DeviceKey::generate().public(), 9)
            })
            .await,
        Err(Error::Protocol)
    ));
    assert!(matches!(
        client
            .request(catalog())
            .await
            .expect("fetch session catalog"),
        RemoteResponse::Catalog { .. }
    ));
    assert!(matches!(
        client
            .request(RemoteRequest::Transcript {
                session: session_key,
                query: TranscriptQuery::Refresh {
                    revision: 12,
                    edit_last: false
                },
            })
            .await
            .expect("check current transcript revision"),
        RemoteResponse::Current
    ));
    let RemoteResponse::Transcript { revision, page } = client
        .request(RemoteRequest::Transcript {
            session: session_key,
            query: TranscriptQuery::Before(1),
        })
        .await
        .expect("fetch earlier transcript page")
    else {
        panic!("expected transcript page");
    };
    assert_eq!((revision, page.first, page.total), (12, 0, 2));
    assert_eq!(page.rows[0].text, "Actual transcript row");
    assert_eq!(page.queued, 1);
    assert_eq!(page.status, Some(RunStatus::Compacting));
    let answer = |session| RemoteRequest::AnswerQuestions {
        session,
        response: QuestionResponse {
            id: "batch".into(),
            answers: [("choice".into(), vec!["Yes".into()])].into(),
            cancelled: false,
        },
    };
    assert!(matches!(
        client
            .request(answer(MachineSessionId::new(phone_id, 9)))
            .await,
        Err(Error::Protocol)
    ));
    assert!(matches!(
        client
            .request(answer(session_key))
            .await
            .expect("answer pending questions"),
        RemoteResponse::Submitted
    ));
    for mode in [Delivery::Steer, Delivery::Queue] {
        assert!(matches!(
            client
                .request(RemoteRequest::Submit {
                    target: SubmitTarget::Session(session_key),
                    attachments: vec![],
                    mode,
                    id: submission_id().expect("generate prompt submission ID"),
                    text: "Review this".to_owned()
                })
                .await
                .expect("submit prompt in requested delivery mode"),
            RemoteResponse::Submitted
        ));
    }
    assert!(matches!(
        client
            .request(RemoteRequest::CheckDictation)
            .await
            .expect("probe dictation support"),
        RemoteResponse::DictationAvailable(true)
    ));
    assert!(matches!(
        client
            .request(RemoteRequest::Submit {
                target: SubmitTarget::Session(session_key),
                id: submission_id().expect("generate image prompt submission ID"),
                mode: Delivery::Queue,
                text: String::new(),
                attachments: vec![Upload::Image(
                    ImageAttachment::jpeg(&jpeg_payload(320 * 1024))
                        .expect("construct image prompt attachment")
                )],
            })
            .await
            .expect("submit image prompt"),
        RemoteResponse::Submitted
    ));
    assert!(matches!(
        client
            .request(RemoteRequest::Submit {
                target: SubmitTarget::Session(session_key),
                id: submission_id().expect("generate file prompt submission ID"),
                mode: Delivery::Queue,
                text: String::new(),
                attachments: vec![Upload::File(
                    FileUpload::new("trace.zip", &[0, 0xff].repeat(300 * 1024))
                        .expect("construct file prompt attachment")
                )],
            })
            .await
            .expect("submit file prompt"),
        RemoteResponse::Submitted
    ));
    let clip = [1, 2, 3, 4].repeat(20_000); // 2.5 seconds of 16 kHz mono PCM.
    assert!(matches!(
        client
            .request(RemoteRequest::voice_part([8; 16], 0, &clip).expect("create voice part"))
            .await,
        Ok(RemoteResponse::VoicePartSaved)
    ));
    let (voice, during_voice) = tokio::join!(
        client.request(RemoteRequest::TranscribeVoicePart {
            id: [8; 16],
            index: 0
        }),
        async {
            timeout(Duration::from_secs(5), voice_entered.notified())
                .await
                .expect("dictation begins before the timeout");
            let result = timeout(
                Duration::from_secs(5),
                client.request(RemoteRequest::Transcript {
                    session: session_key,
                    query: TranscriptQuery::Refresh {
                        revision: 12,
                        edit_last: false,
                    },
                }),
            )
            .await;
            voice_release.notify_one();
            result
        }
    );
    assert!(matches!(during_voice, Ok(Ok(RemoteResponse::Current))));
    let RemoteResponse::Dictated { text } = voice.expect("get dictation result") else {
        panic!("expected full-clip transcription");
    };
    assert_eq!(text, "Fixture transcription");
    assert!(matches!(
        client
            .request(RemoteRequest::Submit {
                target: SubmitTarget::Session(session_key),
                attachments: vec![],
                id: submission_id().expect("generate dictated prompt submission ID"),
                mode: Delivery::Queue,
                text,
            })
            .await
            .expect("submit dictated prompt"),
        RemoteResponse::Submitted
    ));
    assert!(matches!(
        client.request(RemoteRequest::Submit { target: SubmitTarget::Draft(session_key.with_local(-9)), mode: Delivery::Queue, attachments: vec![], id: submission_id().expect("generate start-chat submission ID"), text: "Start a chat".to_owned(),
        }).await.expect("start chat"),
        RemoteResponse::ChatStarted { session } if session.id == MachineSessionId::new(server_id, 12)
    ));

    let stop = || RemoteRequest::Stop {
        session: session_key,
    };
    let (prompt, interrupted) = tokio::join!(
        client.request(RemoteRequest::Submit {
            target: SubmitTarget::Session(session_key),
            attachments: vec![],
            id: submission_id().expect("generate interruptible prompt submission ID"),
            mode: Delivery::Queue,
            text: "Wait for Stop".into(),
        }),
        async {
            timeout(Duration::from_secs(5), prompt_entered.notified())
                .await
                .expect("prompt begins before the timeout");
            let result = timeout(Duration::from_secs(5), client.request(stop())).await;
            prompt_release.notify_one();
            result
        }
    );
    assert!(matches!(prompt, Ok(RemoteResponse::Submitted)));
    assert!(matches!(interrupted, Ok(Ok(RemoteResponse::StopRequested))));
    assert!(matches!(
        client
            .request(RemoteRequest::Stop {
                session: MachineSessionId::new(DeviceKey::generate().public(), 9),
            })
            .await,
        Err(Error::Protocol)
    ));
    approved.store(false, Ordering::Relaxed);
    assert!(client.request(stop()).await.is_err());
    assert!(client.request(catalog()).await.is_err());
    host.abort();
}

#[tokio::test]
async fn discovery_answers_only_for_its_own_machine_identity() {
    let id = DeviceKey::generate().public();
    let socket = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind discovery responder");
    let SocketAddr::V4(address) = socket.local_addr().expect("discovery responder address") else {
        unreachable!()
    };
    let server = tokio::spawn(answer_discovery(socket, id));
    assert_eq!(
        discover_address(id, address, &[], None)
            .await
            .expect("discover paired device address"),
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, SESSION_PORT)
    );
    assert!(
        timeout(
            Duration::from_millis(150),
            discover_address(id, address, &[Ipv4Addr::LOCALHOST], None)
        )
        .await
        .is_err()
    );
    assert!(
        timeout(
            Duration::from_millis(150),
            discover_address(DeviceKey::generate().public(), address, &[], None)
        )
        .await
        .is_err()
    );
    server.abort();
}

#[tokio::test]
async fn two_paired_hosts_receive_only_their_own_project_drafts_and_prompts() {
    const PROJECT: ProjectId = ProjectId([8; 16]);
    let phone = DeviceKey::generate();
    let allowed = phone.public();
    let mut hosts = Vec::new();
    let mut clients = Vec::new();
    for title in ["Laptop", "Desktop"] {
        let key = DeviceKey::generate();
        let machine = key.public();
        let (ready, address) = tokio::sync::oneshot::channel();
        let (received, prompts) = tokio::sync::mpsc::unbounded_channel();
        hosts.push(tokio::spawn(serve(
            key,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |addr| {
                let _ = ready.send(addr);
            },
            move |id| id == allowed,
            |_, _| {},
            move |_, req| {
                let received = received.clone();
                async move {
                    match req {
                        Request::Projects => Response::Projects {
                            projects: vec![Project {
                                locations: ProjectLocations {
                                    previous_ids: vec![],
                                    uid: ProjectId([23; 16]),
                                    new_directory: false,
                                    mode_revision: 0,
                                    directories: vec![],
                                },
                                id: PROJECT,
                                label: "Shared project".into(),
                                updated_ms: Some(42),
                            }],
                        },
                        Request::ProjectCheckouts => Response::ProjectCheckouts(CheckoutCatalog {
                            machine_name: title.into(),
                            projects: vec![ProjectCheckouts {
                                uid: ProjectId([23; 16]),
                                name: "Shared project".into(),
                                default_path: format!("/{title}/shared"),
                                paths: vec![format!("/{title}/shared"), format!("/{title}/other")],
                            }],
                        }),
                        Request::ProjectGitStatus { project } if project == ProjectId([23; 16]) => {
                            Response::ProjectGitStatus(ProjectGitStatus {
                                observed_at: 20,
                                checkouts: vec![CheckoutGitStatus {
                                    path: format!("/{title}/shared"),
                                    branch: Some("main".into()),
                                    comparison: Some(CheckoutComparison {
                                        reference: "origin/main".into(),
                                        commit: "a1b2c3d4".into(),
                                        ahead: 0,
                                        behind: 1,
                                    }),
                                    tracks_upstream: true,
                                    dirty: false,
                                    operation_in_progress: false,
                                    checked_at: Some(19),
                                    fetch_failed: false,
                                    worktree_of: None,
                                    linked_worktree: false,
                                    managed_worktree: false,
                                    unavailable: None,
                                }],
                            })
                        }
                        Request::SetupChat {
                            project: PROJECT,
                            setup: ChatSetup::Harnesses,
                        } => Response::Harnesses {
                            choices: vec![HarnessChoice {
                                backend: "opencode".into(),
                                profile: None,
                                label: title.into(),
                            }],
                            preferred: Some(0),
                        },
                        Request::SetupChat {
                            project: PROJECT,
                            setup:
                                ChatSetup::Launch {
                                    expected_project, ..
                                },
                        } if expected_project == ProjectId([23; 16]) => Response::SessionInfo {
                            session: Session {
                                sidebar: None,
                                id: -7,
                                draft: true,
                                title: "New chat".into(),
                                project: "Shared project".into(),
                                backend: String::new(),
                                preview: String::new(),
                                running: false,
                                project_uid: None,
                                status: None,
                                updated_ms: None,
                            },
                            controls: Default::default(),
                        },
                        Request::Submit {
                            target: SubmitTarget::Draft(-7),
                            text,
                            ..
                        } => {
                            received.send(text).expect("record new chat text");
                            Response::Submitted
                        }
                        Request::SessionInfo { session: 7 } => Response::SessionInfo {
                            session: Session {
                                sidebar: None,
                                id: 7,
                                draft: false,
                                title: title.into(),
                                project: String::new(),
                                backend: String::new(),
                                preview: String::new(),
                                running: false,
                                project_uid: None,
                                status: None,
                                updated_ms: None,
                            },
                            controls: Default::default(),
                        },
                        Request::Submit {
                            target: SubmitTarget::Session(7),
                            text,
                            ..
                        } => {
                            received.send(text).expect("record prompt text");
                            Response::Submitted
                        }
                        _ => panic!("unexpected session request"),
                    }
                }
            },
        )));
        let peer = Peer::new(machine, address.await.expect("receive host address"))
            .expect("construct peer for host");
        let client = Client::connect(phone.clone(), &peer)
            .await
            .expect("connect to host");
        let RemoteResponse::SessionInfo { session, .. } = client
            .request(RemoteRequest::SessionInfo {
                session: MachineSessionId::new(machine, 7),
            })
            .await
            .expect("fetch host session")
        else {
            panic!("missing session")
        };
        let RemoteResponse::Projects { projects } = client
            .request(RemoteRequest::Projects)
            .await
            .expect("fetch host projects")
        else {
            panic!("missing projects");
        };
        assert_eq!(projects[0].locations.uid, ProjectId([23; 16]));
        assert_eq!(projects[0].id.local, PROJECT);
        assert_eq!(projects[0].id.machine, machine);
        assert_eq!(projects[0].updated_ms, Some(42));
        let RemoteResponse::ProjectCheckouts(catalog) = client
            .request(RemoteRequest::ProjectCheckouts)
            .await
            .expect("fetch project checkouts")
        else {
            panic!("missing project checkouts");
        };
        assert_eq!(catalog.machine_name, title);
        assert_eq!(catalog.projects[0].uid, ProjectId([23; 16]));
        assert_eq!(catalog.projects[0].default_path, format!("/{title}/shared"));
        let RemoteResponse::ProjectGitStatus(status) = client
            .request(RemoteRequest::ProjectGitStatus {
                project: catalog.projects[0].uid,
            })
            .await
            .expect("fetch project Git status")
        else {
            panic!("missing Git status");
        };
        assert_eq!(status.checkouts[0].path, format!("/{title}/shared"));
        assert_eq!(
            status.checkouts[0]
                .comparison
                .as_ref()
                .expect("checkout comparison")
                .behind,
            1
        );
        clients.push((client, session.id, projects[0].id, prompts));
    }
    let keys = [clients[0].1, clients[1].1];
    assert_ne!(keys[0], keys[1]);
    let project_keys = [clients[0].2, clients[1].2];
    for (i, (client, own, project, incoming)) in clients.iter_mut().enumerate() {
        let prompt = |session, text: &str| RemoteRequest::Submit {
            target: SubmitTarget::Session(session),
            attachments: vec![],
            mode: Delivery::Queue,
            id: [0; 16],
            text: text.into(),
        };
        assert!(matches!(
            client.request(prompt(keys[1 - i], "wrong host")).await,
            Err(Error::Protocol)
        ));
        assert!(matches!(
            client
                .request(prompt(*own, "right host"))
                .await
                .expect("submit prompt to its host"),
            RemoteResponse::Submitted
        ));
        assert_eq!(
            incoming.try_recv().expect("receive host prompt"),
            "right host"
        );
        let launch = |project| RemoteRequest::SetupChat {
            project,
            setup: ChatSetup::Launch {
                expected_project: ProjectId([23; 16]),
                settings: LaunchSettings {
                    key: [4; 16],
                    new_directory: false,
                    mode_revision: 0,
                    directory: None,
                    backend: "opencode".into(),
                    profile: None,
                    provider: "example".into(),
                    model: "model".into(),
                    effort: None,
                },
            },
        };
        assert!(matches!(
            client.request(launch(project_keys[1 - i])).await,
            Err(Error::Protocol)
        ));
        let harnesses = |project| RemoteRequest::SetupChat {
            project,
            setup: ChatSetup::Harnesses,
        };
        assert!(matches!(
            client.request(harnesses(project_keys[1 - i])).await,
            Err(Error::Protocol)
        ));
        let RemoteResponse::Harnesses { choices, preferred } = client
            .request(harnesses(*project))
            .await
            .expect("fetch project harnesses")
        else {
            panic!("missing harnesses")
        };
        assert_eq!(
            choices[preferred.expect("preferred project harness")].label,
            ["Laptop", "Desktop"][i]
        );
        let RemoteResponse::SessionInfo { session: draft, .. } = client
            .request(launch(*project))
            .await
            .expect("create project draft")
        else {
            panic!("missing project draft");
        };
        assert_eq!(draft.id, own.with_local(-7));
        assert!(matches!(
            client
                .request(RemoteRequest::Submit {
                    target: SubmitTarget::Draft(draft.id),
                    mode: Delivery::Queue,
                    attachments: vec![],
                    id: [1; 16],
                    text: "first message on this host".into(),
                })
                .await
                .expect("start chat on the draft host"),
            RemoteResponse::Submitted
        ));
        assert_eq!(
            incoming
                .try_recv()
                .expect("receive first message on the draft host"),
            "first message on this host"
        );
        assert!(incoming.try_recv().is_err());
    }
    for host in hosts {
        host.abort();
    }
}

// Hold or split individual replies on a real paired connection.
async fn accept_connection(endpoint: &iroh::Endpoint) -> Connection {
    endpoint
        .accept()
        .await
        .expect("incoming")
        .await
        .expect("accept")
}

async fn rpc_pair() -> (Client, iroh::Endpoint, Connection) {
    let key = DeviceKey::generate();
    let host = key.public();
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0);
    let endpoint = bind_endpoint(key, address, Some(ALPN)).await.expect("bind");
    let SocketAddr::V4(address) = endpoint.bound_sockets()[0] else {
        unreachable!()
    };
    let peer = Peer::new(host, address).expect("paired desktop");
    let (client, initial) = tokio::join!(
        Client::connect_direct(DeviceKey::generate(), &peer),
        accept_connection(&endpoint)
    );
    (client.expect("connect"), endpoint, initial)
}

async fn next_request(connection: &Connection) -> (Request, SendStream) {
    let (send, mut receive) = connection.accept_bi().await.expect("request stream");
    let bytes = receive
        .read_to_end(MAX_REQUEST_BYTES)
        .await
        .expect("request");
    (wire::decode_request(&bytes).expect("decode request"), send)
}

#[tokio::test]
async fn unsupported_operations_do_not_retire_a_compatible_connection() {
    let (client, _endpoint, connection) = rpc_pair().await;
    let server = async {
        let (_, send) = next_request(&connection).await;
        send_response(send, Response::Rejected(Rejection::Unsupported)).await;
        let (_, send) = next_request(&connection).await;
        // A later peer added an operation with a new response variant.
        send_frame(send, vec![0x82, 0x18, 99, 0x80]).await;
        let (request, send) = next_request(&connection).await;
        assert!(matches!(request, Request::Identify { .. }));
        send_response(send, Response::Identified).await;
    };
    let caller = async {
        for expected in [Update::ServerForFeature, Update::ClientForFeature] {
            let result = client.request(RemoteRequest::Projects).await;
            assert!(matches!(result, Err(Error::Incompatible(update)) if update == expected));
            assert!(!expected.blocks_connection());
        }
        let result = client
            .request(RemoteRequest::Identify {
                name: "Phone".into(),
            })
            .await;
        assert!(matches!(result, Ok(RemoteResponse::Identified)));
    };
    timeout(IO_TIMEOUT, async { tokio::join!(server, caller) })
        .await
        .expect("reuse one connection");
}

async fn next_history_read(connection: &Connection) -> SendStream {
    let (request, send) = next_request(connection).await;
    assert!(matches!(
        request,
        Request::Transcript {
            session: 9,
            query: TranscriptQuery::Refresh {
                revision: 31,
                edit_last: false
            },
        }
    ));
    send
}

async fn refresh_history(client: &Client) -> Result<RemoteResponse, Error> {
    client
        .request(RemoteRequest::Transcript {
            session: MachineSessionId::new(client.machine(), 9),
            query: TranscriptQuery::Refresh {
                revision: 31,
                edit_last: false,
            },
        })
        .await
}

#[test]
fn alerts_accept_peers_with_and_without_previews() -> Result<(), Box<dyn std::error::Error>> {
    #[derive(Debug, PartialEq, Encode, Decode)]
    struct OldAlert(#[n(0)] u64, #[n(1)] i64, #[n(2)] AlertKind, #[n(3)] String);

    let old = OldAlert(21, 9, AlertKind::Completed, "Build".into());
    let mut current: SessionAlert<i64> = minicbor::decode(&minicbor::to_vec(&old)?)?;
    assert_eq!(current.preview, None);
    current.preview = Some("All tests passed.".into());
    assert_eq!(
        minicbor::decode::<OldAlert>(&minicbor::to_vec(current)?)?,
        old
    );
    Ok(())
}

#[test]
fn alert_wait_respects_bounded_request_deadlines() {
    let request = Request::Alerts(AlertWatch {
        revision: Some(5),
        wait_secs: u16::MAX,
    });
    let oversized = wire::decode_request(&minicbor::to_vec(&request).expect("encode alert wait"))
        .expect("decode alert wait");
    assert_eq!(
        oversized.handler_timeout(),
        Request::alerts(None).handler_timeout()
    );
}

#[tokio::test]
async fn waiting_for_alerts_leaves_chat_and_history_connections_free() {
    let (client, endpoint, alerts) = rpc_pair().await;
    let watch = client.request(RemoteRequest::alerts(Some(5)));
    let desktop = async {
        let (request, reply) = next_request(&alerts).await;
        let Request::Alerts(watch) = request else {
            panic!("expected an alert watch")
        };
        assert_eq!(watch.revision, Some(5));
        assert_eq!(watch.wait(), Duration::from_secs(120));

        // Either handshake may finish first. Both must finish before the alert.
        let respond = async || {
            let connection = accept_connection(&endpoint).await;
            let (request, send) = next_request(&connection).await;
            let response = match request {
                Request::Identify { .. } => Response::Identified,
                Request::Transcript { .. } => Response::Current,
                _ => panic!("unexpected concurrent request"),
            };
            send_response(send, response).await;
            connection
        };
        let (chat, history, _, _) = tokio::join!(
            client.request(RemoteRequest::Identify {
                name: "Phone".into()
            }),
            refresh_history(&client),
            respond(),
            respond()
        );
        assert!(matches!(chat, Ok(RemoteResponse::Identified)));
        assert!(matches!(history, Ok(RemoteResponse::Current)));
        send_response(
            reply,
            Response::Alerts {
                revision: 6,
                items: vec![SessionAlert {
                    id: 21,
                    session: 9,
                    title: "Build".into(),
                    preview: Some("Which branch?".into()),
                    kind: AlertKind::Question,
                }],
            },
        )
        .await;
        alerts
    };
    let (response, _) = timeout(HISTORY_STALL, async { tokio::join!(watch, desktop) })
        .await
        .expect("an alert watch blocked a chat request");
    let Ok(RemoteResponse::Alerts { revision: 6, items }) = response else {
        panic!("missing alert update")
    };
    assert_eq!(items[0].session, MachineSessionId::new(client.machine(), 9));
    assert_eq!(items[0].preview.as_deref(), Some("Which branch?"));
}

#[tokio::test]
async fn cancelled_alert_watch_does_not_block_the_next_watch() {
    let (client, _endpoint, alerts) = rpc_pair().await;
    let started = Arc::new(tokio::sync::Notify::new());
    let waiting = started.clone();
    let desktop = serve_connection(
        alerts,
        |_| true,
        |_, _| {},
        move |_, request| {
            let started = started.clone();
            async move {
                if matches!(request, Request::Alerts(watch) if watch.revision.is_some()) {
                    started.notify_one();
                    return std::future::pending().await;
                }
                Response::Current
            }
        },
    );
    let watch = |revision| client.request(RemoteRequest::alerts(revision));
    let phone = async {
        tokio::select! {
            _ = watch(Some(1)) => panic!("watch ended before cancellation"),
            _ = waiting.notified() => {}
        }
        assert!(matches!(watch(None).await, Ok(RemoteResponse::Current)));
    };
    tokio::select! {
        _ = desktop => panic!("connection closed"),
        _ = tokio::time::sleep(HISTORY_STALL) => panic!("watch blocked its replacement"),
        _ = phone => {}
    }
}

#[tokio::test]
async fn latest_history_replaces_a_stalled_connection() {
    let (client, endpoint, old) = rpc_pair().await;
    let desktop = async {
        let _held = next_history_read(&old).await;
        let fresh = accept_connection(&endpoint).await;
        // The next poll must reuse the connection that answered the retry.
        for _ in 0..2 {
            send_response(next_history_read(&fresh).await, Response::Current).await;
        }
        fresh
    };
    let phone = async {
        for _ in 0..2 {
            assert!(matches!(
                refresh_history(&client).await,
                Ok(RemoteResponse::Current)
            ));
        }
    };
    timeout(HISTORY_STALL * 3, async { tokio::join!(phone, desktop) })
        .await
        .expect("history stayed on the stalled connection");
}

// Keep the stream open until the phone returns, even if the desktop goes silent.
async fn refresh_with_reply<T>(
    client: &Client,
    history: impl Future<Output = Connection>,
    limit: Duration,
    reply: impl AsyncFnOnce(&mut SendStream) -> T,
) -> Result<RemoteResponse, Error> {
    let desktop = async {
        let history = history.await;
        let mut send = next_history_read(&history).await;
        (reply(&mut send).await, history, send)
    };
    timeout(limit, async {
        tokio::join!(refresh_history(client), desktop).0
    })
    .await
    .expect("history refresh blocked")
}

#[tokio::test]
async fn latest_history_does_not_repeat_a_progressing_download() {
    let (client, endpoint, history) = rpc_pair().await;
    let history = std::future::ready(history);
    let response = refresh_with_reply(&client, history, HISTORY_STALL * 3, async |send| {
        let frame = encode_response(&Response::Current);
        send.write_all(&frame[..1]).await.expect("first piece");
        let wait = HISTORY_STALL + Duration::from_millis(250);
        assert!(
            timeout(wait, endpoint.accept()).await.is_err(),
            "redundant connection"
        );
        send.write_all(&frame[1..]).await.expect("remaining bytes");
        send.finish().expect("finish response");
    })
    .await;
    assert!(matches!(response, Ok(RemoteResponse::Current)));
}

#[tokio::test]
async fn silent_history_returns_after_the_fresh_handshake_times_out() {
    let (client, endpoint, history) = rpc_pair().await;
    let limit = HISTORY_STALL + IO_TIMEOUT + Duration::from_secs(2);
    let result = refresh_with_reply(&client, std::future::ready(history), limit, async |_| {
        endpoint.accept().await.expect("fresh connection")
    })
    .await;
    assert!(matches!(result, Err(Error::Timeout)));
}

#[tokio::test]
async fn retiring_a_route_cancels_history_but_lets_a_single_submission_finish() {
    let (client, endpoint, ordinary) = rpc_pair().await;
    let started = AtomicBool::new(false);
    let send = client.request_tracked(
        RemoteRequest::Submit {
            target: SubmitTarget::Draft(MachineSessionId::new(client.machine(), -1)),
            mode: Delivery::Queue,
            attachments: vec![],
            id: [7; 16],
            text: "once".into(),
        },
        &started,
    );
    let desktop = async {
        let (prompt, reply) = next_request(&ordinary).await;
        assert!(matches!(
            prompt,
            Request::Submit {
                target: SubmitTarget::Draft(_),
                ..
            }
        ));
        assert!(started.load(Ordering::Acquire));
        tokio::select! {
            _ = endpoint.accept() => panic!("a second connection was opened for the prompt"),
            _ = ordinary.accept_bi() => panic!("a prompt was repeated"),
            _ = tokio::time::sleep(HISTORY_STALL + Duration::from_millis(250)) => {},
        }
        let history = accept_connection(&endpoint);
        let refresh = refresh_with_reply(&client, history, HISTORY_STALL, async |_| {
            client.retire();
        })
        .await;
        assert!(matches!(refresh, Err(Error::Connection)));
        send_response(reply, Response::Submitted).await;
    };
    let (result, _) = timeout(HISTORY_STALL * 3, async { tokio::join!(send, desktop) })
        .await
        .expect("prompt");
    assert!(matches!(result, Ok(RemoteResponse::Submitted)));
}

#[tokio::test]
async fn first_submission_after_an_idle_close_reconnects_once_for_concurrent_requests() {
    let identity = DeviceKey::generate();
    let host = identity.public();
    let phone = DeviceKey::generate();
    let allowed = phone.public();
    let (ready, address) = tokio::sync::oneshot::channel();
    let (receipts, mut received) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio::spawn(serve(
        identity,
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        move |addr| {
            ready.send(addr).expect("publish reconnect fixture address");
        },
        move |id| id == allowed,
        |_, _| {},
        move |_, message| {
            let receipts = receipts.clone();
            async move {
                match message {
                    Request::Submit { id, .. } => {
                        receipts.send(id).expect("record submission receipt");
                        Response::Submitted
                    }
                    _ => panic!("unexpected request"),
                }
            }
        },
    ));
    let peer = Peer::new(
        host,
        address.await.expect("receive reconnect fixture address"),
    )
    .expect("construct reconnect fixture peer");
    let client = Client::connect(phone, &peer)
        .await
        .expect("connect before simulating idle close");
    let send = |id| {
        client.request(RemoteRequest::Submit {
            target: SubmitTarget::Draft(MachineSessionId::new(host, -1)),
            mode: Delivery::Queue,
            attachments: vec![],
            id: [id; 16],
            text: "once".into(),
        })
    };
    let _ = send(1).await.expect("submit initial request");
    client
        .connection
        .lock()
        .await
        .as_ref()
        .expect("primary connection")
        .close(0u32.into(), b"idle");
    let (second, third) = tokio::join!(send(2), send(3));
    assert!(matches!(second, Ok(RemoteResponse::Submitted)));
    assert!(matches!(third, Ok(RemoteResponse::Submitted)));
    let mut ids = Vec::new();
    while let Ok(id) = received.try_recv() {
        ids.push(id[0]);
    }
    ids.sort();
    assert_eq!(ids, [1, 2, 3]);
    server.abort();
}
#[tokio::test]
#[ignore = "requires a local iroh relay at FARCASTER_TEST_RELAY_URL"]
async fn configured_relay_keeps_device_authorization_in_both_directions() {
    let url = parse_relay_url(
        &std::env::var("FARCASTER_TEST_RELAY_URL")
            .expect("FARCASTER_TEST_RELAY_URL environment variable"),
    )
    .expect("parse test relay URL")
    .expect("non-empty test relay URL");
    let first = DeviceKey::generate();
    let second = DeviceKey::generate();
    let first_id = first.public();
    let second_id = second.public();
    let a = RelaySession::bind(first, url.clone(), true)
        .await
        .expect("bind first relay session");
    let b = RelaySession::bind(second, url.clone(), true)
        .await
        .expect("bind second relay session");
    let other = RelaySession::bind(DeviceKey::generate(), url, false)
        .await
        .expect("bind unpaired relay session");
    for session in [&a, &b, &other] {
        assert!(session.transport.endpoint.bound_sockets().is_empty());
        timeout(Duration::from_secs(8), session.transport.endpoint.online())
            .await
            .expect("relay endpoint comes online");
    }

    let serve_a = tokio::spawn({
        let a = a.clone();
        async move {
            a.serve(
                move |device| device == second_id,
                |_, _| {},
                move |device, request| async move {
                    assert_eq!(device, second_id);
                    assert!(matches!(request, Request::Projects));
                    Response::Rejected("from first".into())
                },
            )
            .await
        }
    });
    let serve_b = tokio::spawn({
        let b = b.clone();
        async move {
            b.serve(
                move |device| device == first_id,
                |_, _| {},
                move |device, request| async move {
                    assert_eq!(device, first_id);
                    assert!(matches!(request, Request::Projects));
                    Response::Rejected("from second".into())
                },
            )
            .await
        }
    });
    let a_to_b = tokio::time::timeout(
        Duration::from_secs(3),
        with_relay_fallback(std::future::pending(), async {
            a.connect(second_id).await.map(Some)
        }),
    )
    .await
    .expect("relay must not wait for LAN discovery to finish")
    .expect("connect from first to second via relay fallback");
    let b_to_a = b
        .connect(first_id)
        .await
        .expect("connect from second to first via relay");
    for (client, expected) in [(a_to_b, "from second"), (b_to_a, "from first")] {
        let connection = client
            .initial
            .lock()
            .await
            .clone()
            .expect("active relay connection");
        assert!(connection.paths().iter().any(|path| !path.is_ip()));
        assert!(matches!(
            client.request(RemoteRequest::Projects).await.expect("request projects over relay"),
            RemoteResponse::Rejected(Rejection::Message(reason)) if reason == expected
        ));
    }
    assert!(matches!(
        other.connect(first_id).await,
        Err(Error::Connection | Error::Timeout)
    ));
    assert!(matches!(
        other.connect(DeviceKey::generate().public()).await,
        Err(Error::Connection | Error::Timeout)
    ));
    serve_a.abort();
    serve_b.abort();
    let _ = serve_a.await;
    let _ = serve_b.await;
    // Dropping the relay owner closes the endpoint even if a caller holds an iroh handle.
    let held_endpoint = a.transport.endpoint.clone();
    drop(a);
    timeout(Duration::from_secs(8), async {
        while !held_endpoint.is_closed() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("relay owner drop closes the endpoint");
    tokio::join!(b.close(), other.close());
}

#[test]
fn relay_url_parses_without_changing_lan_defaults() {
    assert!(
        parse_relay_url("  ")
            .expect("parse blank relay URL")
            .is_none()
    );
    assert_eq!(
        parse_relay_url(" https://relay.example.com ")
            .expect("parse relay URL with whitespace")
            .expect("non-empty relay URL with whitespace")
            .as_str(),
        "https://relay.example.com/",
    );
    assert_eq!(
        parse_relay_url("https://relay.example.com/prefix")
            .expect("parse relay URL with path prefix")
            .expect("non-empty relay URL with path prefix")
            .as_str(),
        "https://relay.example.com/prefix/",
    );
    for invalid in [
        "relay.example.com",
        "file:///tmp/relay",
        "http://relay.example.com",
        "https://name:password@relay.example.com/prefix",
        "https://relay.example.com/prefix?token=example",
        "https://relay.example.com/prefix#fragment",
    ] {
        assert!(matches!(
            parse_relay_url(invalid),
            Err(Error::InvalidRelayUrl)
        ));
    }
}
