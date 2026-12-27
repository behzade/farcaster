use std::net::{Ipv4Addr, SocketAddrV4};
use std::{
    future::{Future, poll_fn},
    task::Poll,
    time::Duration,
};

use farcaster_pairing::{DeviceKey, Peer, RelayUrl, sessions::Request as HostRequest};

use super::*;

fn photo(data: Vec<u8>) -> AttachmentChange {
    AttachmentChange::Replace {
        name: "photo.jpg".into(),
        data,
        image: true,
    }
}

#[test]
fn draft_offsets_round_trip_persian_and_supplementary_characters() {
    let draft = Draft {
        text: "آ😀ب".into(),
        selection_start: 4,
        selection_end: 1,
    };
    let snapshot = ComposerSnapshot::from(draft);
    let restored_range = snapshot.restore_range();
    assert_eq!((restored_range.start, restored_range.end), (8, 2));
    let restored = Draft::from(snapshot);
    assert_eq!((restored.selection_start, restored.selection_end), (4, 1));
}

#[test]
fn loads_existing_pairing_and_drafts_without_overwriting_checkpoint() {
    let directory = tempfile::tempdir().unwrap();
    let owner = DeviceKey::generate().public();
    let peer =
        ConfirmedPeer::from_peer(&Peer::new(owner, "192.168.1.3:7433".parse().unwrap()).unwrap());
    let path = directory.path().join("replay.json");
    drafts::write(
        &path,
        &serde_json::json!({
            "authenticated_peer": peer,
            "remote_session_id": 9,
            "draft": "Saved on the old app",
        }),
    )
    .unwrap();
    let checkpoint = fs::read(&path).unwrap();
    let mobile = MobileClient::open(directory.path().display().to_string()).unwrap();
    assert_eq!(mobile.machines().unwrap()[0].id, owner.to_string());
    assert_eq!(
        mobile.draft(owner.to_string(), 9).unwrap().text,
        "Saved on the old app"
    );
    assert_eq!(fs::read(path).unwrap(), checkpoint);
}

fn paired_relay_devices(path: &Path) -> (RelayUrl, DeviceKey, DeviceKey) {
    let url = parse_relay_url(&std::env::var("FARCASTER_TEST_RELAY_URL").unwrap())
        .unwrap()
        .unwrap();
    let phone = load_or_create_identity(&path.join("pairing.key")).unwrap();
    let desktop = DeviceKey::generate();
    drafts::write(
        &path.join("compose-machines.json"),
        &serde_json::json!([{"peer_id": desktop.public().to_string(), "addresses": ["192.168.10.2"]}]),
    )
    .unwrap();
    (url, phone, desktop)
}

#[tokio::test]
#[ignore = "requires a local iroh relay at FARCASTER_TEST_RELAY_URL"]
async fn relay_stays_usable_during_direct_recovery_and_closes_on_forget() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (url, phone_key, desktop) = paired_relay_devices(path);
    let phone = phone_key.public();
    let desktop_id = desktop.public();
    let machine = desktop_id.to_string();
    let mut appearance = Appearance::legacy(&LegacyCheckpoint::default(), &[]);
    appearance.relay_url = Some(url.as_str().trim_end_matches('/').to_owned());
    drafts::write(&path.join("compose-settings.json"), &appearance).unwrap();
    let mobile = MobileClient::open(path.display().to_string()).unwrap();
    mobile
        .set_lan_network(LanNetwork {
            generation: 1,
            routes: vec![],
        })
        .await;

    let host = RelaySession::bind(desktop.clone(), url.clone(), true)
        .await
        .unwrap();
    let server = tokio::spawn({
        let host = host.clone();
        async move {
            host.serve(
                move |device| device == phone,
                |_, _| async { sessions::Response::Rejected("test".into()) },
            )
            .await
        }
    });
    let connection = mobile.connected(&machine).await.unwrap();
    assert_eq!(connection.relay_url(), Some(&url));
    let routes = mobile.connection_routes(None).await;
    assert_eq!(routes[&machine], ConnectionRoute::Relay);
    assert!(!mobile.prefer_direct(machine.clone()).await.unwrap());
    mobile.set_relay_url(url.to_string()).await.unwrap();
    assert!(Arc::ptr_eq(
        &connection,
        &mobile.connected(&machine).await.unwrap()
    ));

    // Use a private test port so the developer's desktop can keep running.
    let (ready, address) = tokio::sync::oneshot::channel();
    let lan = tokio::spawn(sessions::serve(
        desktop,
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        |address| {
            let _ = ready.send(address);
        },
        move |device| device == phone,
        |_, _| async { sessions::Response::Projects { projects: vec![] } },
    ));
    let peer = Peer::new(desktop_id, address.await.unwrap()).unwrap();
    let direct = Arc::new(Client::connect_direct(phone_key, &peer).await.unwrap());
    let upgrade = Dial::PreferDirect(connection.clone());
    let mut watching = std::pin::pin!(mobile.connection_routes(Some(routes)));
    assert!(
        futures_lite::future::poll_once(&mut watching)
            .await
            .is_none()
    );
    mobile
        .replace_client(direct.clone(), Some(1), &upgrade)
        .await
        .unwrap();
    let routes = tokio::time::timeout(Duration::from_secs(2), watching)
        .await
        .unwrap();
    assert_eq!(
        routes[&machine],
        ConnectionRoute::Direct {
            address: "127.0.0.1".into()
        }
    );
    assert!(
        mobile
            .replace_client(direct, Some(1), &upgrade)
            .await
            .is_err()
    );
    assert!(matches!(
        connection.request(Request::Projects).await.unwrap(),
        Response::Rejected(_)
    ));
    assert!(mobile.projects(machine.clone()).await.unwrap().is_empty());
    let held_relay = mobile.relay.lock().await.clone().unwrap();
    mobile.forget_machine(machine).await.unwrap();

    assert!(mobile.connection_routes(None).await.is_empty());
    assert!(mobile.relay.lock().await.is_none());
    assert!(matches!(
        held_relay.connect(desktop_id).await,
        Err(Error::Connection)
    ));
    server.abort();
    lan.abort();
    host.close().await;
}

#[tokio::test]
#[ignore = "requires a local iroh relay at FARCASTER_TEST_RELAY_URL"]
async fn shared_relay_is_only_saved_after_the_paired_host_confirms_it_over_the_relay() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let (url, phone, desktop) = paired_relay_devices(path);
    let phone = phone.public();
    let machine = desktop.public().to_string();
    let mobile = MobileClient::open(path.display().to_string()).unwrap();
    let accepting = Arc::new(AtomicBool::new(false));
    let host = RelaySession::bind(desktop, url.clone(), true)
        .await
        .unwrap();
    let server = tokio::spawn({
        let host = host.clone();
        let accepting = accepting.clone();
        let url = url.to_string();
        async move {
            host.serve(
                move |device| device == phone,
                move |_, request| {
                    let offer = accepting.load(Ordering::Acquire).then(|| url.clone());
                    async move {
                        assert!(matches!(request, sessions::Request::RelayOffer));
                        sessions::Response::RelayOffer(offer)
                    }
                },
            )
            .await
        }
    });
    assert!(
        matches!(mobile.use_shared_relay(machine.clone(), url.to_string()).await,
        Err(MobileError::Failed { reason }) if reason == Error::Denied.to_string())
    );
    assert!(mobile.appearance().unwrap().relay_url.is_none());
    accepting.store(true, Ordering::Release);
    mobile
        .use_shared_relay(machine, url.to_string())
        .await
        .unwrap();
    assert_eq!(
        mobile.appearance().unwrap().relay_url,
        Some(url.to_string())
    );
    server.abort();
    host.close().await;
}

#[tokio::test]
async fn project_tabs_park_and_restore_without_contacting_the_host() {
    let directory = tempfile::tempdir().unwrap();
    let machine = DeviceKey::generate().public().to_string();
    let other_machine = DeviceKey::generate().public().to_string();
    drafts::write(
        &directory.path().join("compose-machines.json"),
        &serde_json::json!([
            {"peer_id": machine, "addresses": ["192.168.10.2"]},
            {"peer_id": other_machine, "addresses": ["192.168.10.3"]},
        ]),
    )
    .unwrap();
    let open = || MobileClient::open(directory.path().display().to_string()).unwrap();
    let project = |id, uid| Project {
        id: vec![id; 16],
        name: "Test project".into(),
        locations: Some(ProjectLocations {
            uid: vec![uid; 16],
            new_directory: false,
            revision: 1,
            directories: Vec::new(),
        }),
        legacy: false,
        recent_session: None,
        updated_ms: None,
    };
    let client = open();
    let first_state = client
        .open_project_tab(machine.clone(), project(1, 4), None)
        .await
        .unwrap();
    let first = first_state.project_tabs[0].clone();
    let saved = Draft {
        text: "First draft".into(),
        selection_start: 11,
        selection_end: 11,
    };
    client
        .save_project_draft(machine.clone(), first.draft_buffer.clone(), saved)
        .unwrap();
    client
        .change_project_attachment(
            machine.clone(),
            first.draft_buffer.clone(),
            AttachmentChange::Replace {
                name: "note.txt".into(),
                data: b"draft attachment".to_vec(),
                image: false,
            },
        )
        .unwrap();
    client.select_chat(Some(machine.clone()), Some(9)).unwrap();
    drop(client);

    let client = open();
    let state = client.appearance().unwrap();
    assert_eq!(state.session, Some(9));
    assert_eq!(state.active_project_tab, None);
    assert_eq!(state.project_tabs.len(), 1);
    assert_eq!(state.project_tabs[0].project.id, vec![1; 16]);
    let state = client
        .open_project_tab(machine.clone(), project(1, 4), None)
        .await
        .unwrap();
    let second = state.project_tabs.last().unwrap().clone();
    assert_ne!(first.id, second.id);
    assert_ne!(first.draft_buffer, second.draft_buffer);
    assert_ne!(first.launch_buffer, second.launch_buffer);
    assert_eq!(
        client
            .project_draft(machine.clone(), second.draft_buffer)
            .unwrap()
            .text,
        ""
    );
    client
        .open_project_tab(other_machine.clone(), project(3, 4), Some(first.id.clone()))
        .await
        .unwrap();
    drop(client);

    let client = open();
    let state = client.appearance().unwrap();
    assert_eq!(state.machine.as_deref(), Some(other_machine.as_str()));
    assert_eq!(state.session, None);
    assert_eq!(state.active_project_tab.as_ref(), Some(&first.id));
    assert_eq!(state.project_tabs.len(), 2);
    assert_eq!(state.project_tabs[0].id, second.id);
    let active = state.project_tabs.last().unwrap();
    assert_eq!(active.machine, other_machine);
    assert_eq!(active.draft_machine, machine);
    assert_eq!(active.draft_buffer, first.draft_buffer);
    assert_eq!(
        client
            .project_attachment(active.draft_machine.clone(), active.draft_buffer.clone())
            .unwrap()
            .as_ref()
            .map(|file| file.name.as_str()),
        Some("note.txt"),
    );
    let state = client
        .open_project_tab(machine.clone(), project(1, 4), Some(first.id.clone()))
        .await
        .unwrap();
    assert_eq!(
        state.project_tabs.last().unwrap().draft_buffer,
        first.draft_buffer
    );
    assert_eq!(
        client
            .project_draft(machine.clone(), first.draft_buffer)
            .unwrap()
            .text,
        "First draft"
    );
    client
        .open_project_tab(other_machine.clone(), project(3, 4), Some(first.id))
        .await
        .unwrap();
    client.forget_machine(other_machine).await.unwrap();
    let state = client.appearance().unwrap();
    assert_eq!(state.machine.as_deref(), Some(machine.as_str()));
    assert_eq!(state.active_project_tab, None);
    assert_eq!(state.project_tabs.len(), 1);
    client.discard_project_tab(second.id).await.unwrap();
    assert!(open().appearance().unwrap().project_tabs.is_empty());
}

#[test]
fn sending_a_project_tab_stages_its_message_and_retires_only_that_tab() {
    let directory = tempfile::tempdir().unwrap();
    farcaster_pairing::runtime().unwrap().block_on(async {
        let host = DeviceKey::generate();
        let owner = host.public();
        let phone = DeviceKey::generate();
        let phone_id = phone.public();
        let project_id = sessions::ProjectId([4; 16]);
        let (ready, address) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(sessions::serve(
            host,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |address| {
                let _ = ready.send(address);
            },
            move |peer| peer == phone_id,
            move |_, request| async move {
                let HostRequest::NewProjectDraft { project } = request else {
                    panic!("unexpected request");
                };
                assert!(project == project_id);
                sessions::Response::SessionInfo {
                    session: sessions::Session {
                        sidebar: None,
                        id: 12,
                        title: "Test draft".into(),
                        project: "Test project".into(),
                        backend: "test".into(),
                        preview: String::new(),
                        draft: true,
                        project_uid: None,
                        running: false,
                        status: None,
                        updated_ms: None,
                    },
                    controls: sessions::Controls::default(),
                }
            },
        ));
        let peer = Peer::new(owner, address.await.unwrap()).unwrap();
        drafts::write(
            &directory.path().join("compose-machines.json"),
            &[ConfirmedPeer::from_peer(&peer)],
        )
        .unwrap();
        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        client.clients.lock().await.insert(
            owner,
            Arc::new(Client::connect_direct(phone, &peer).await.unwrap()),
        );
        let machine = owner.to_string();
        let project = Project {
            id: project_id.0.to_vec(),
            name: "Test project".into(),
            locations: None,
            legacy: false,
            recent_session: None,
            updated_ms: None,
        };
        let parked = client
            .open_project_tab(machine.clone(), project.clone(), None)
            .await
            .unwrap()
            .project_tabs
            .pop()
            .unwrap();
        let sending = client
            .open_project_tab(machine.clone(), project, None)
            .await
            .unwrap()
            .project_tabs
            .pop()
            .unwrap();
        let result = client
            .start_project_chat(
                machine,
                sending.project.id,
                sending.draft_buffer,
                Some(sending.id),
                None,
                Draft {
                    text: "First message".into(),
                    selection_start: 13,
                    selection_end: 13,
                },
            )
            .await
            .unwrap();
        assert!(result.tab_retired);
        assert_eq!(
            result.queued_message.unwrap(),
            client.waiting_messages().unwrap()[0].key
        );
        let state = client.appearance().unwrap();
        assert_eq!(state.session, Some(12));
        assert_eq!(state.active_project_tab, None);
        assert_eq!(state.project_tabs.len(), 1);
        assert_eq!(state.project_tabs[0].id, parked.id);
        assert_eq!(
            client.pending_send(owner, 12).unwrap().unwrap().1.text,
            "First message"
        );
        server.abort();
    });
}

#[test]
fn upgrades_saved_machine_routes_to_current_addresses() {
    let directory = tempfile::tempdir().unwrap();
    let id = DeviceKey::generate().public().to_string();
    let path = directory.path().join("compose-machines.json");
    drafts::write(
        &path,
        &serde_json::json!([
            {
                "peer_id": id,
                "alias": "My Mac",
                "host": "192.168.1.166:7434",
                "previous_addresses": ["10.22.10.81", "8.8.8.8", "192.168.1.166"],
            },
            { "peer_id": id, "host": "172.20.1.8:7434" },
        ]),
    )
    .unwrap();
    let expected = ["192.168.1.166", "10.22.10.81", "172.20.1.8"];
    for _ in 0..2 {
        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        let machines = client.machines().unwrap();
        assert_eq!(machines.len(), 1);
        assert_eq!(machines[0].id, id);
        assert_eq!(machines[0].label, "My Mac");
    }
    let saved: serde_json::Value = read_json(&path).unwrap().unwrap();
    assert_eq!(saved[0]["addresses"], serde_json::json!(expected));
    assert!(saved[0].get("host").is_none());
    assert!(saved[0].get("previous_addresses").is_none());
}

#[tokio::test]
async fn pairing_again_restores_disabled_routes_and_preserves_the_selected_chat() {
    let directory = tempfile::tempdir().unwrap();
    let location = directory.path().display().to_string();
    let desktop = PairingEndpoint::bind(
        DeviceKey::generate(),
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
    )
    .await
    .unwrap();
    let id = desktop.id().to_string();
    let path = directory.path().join("compose-machines.json");
    drafts::write(
        &path,
        &serde_json::json!([{
            "peer_id": id, "alias": "My Mac",
            "addresses": ["192.168.1.166", "127.0.0.1"],
            "disabled_addresses": ["127.0.0.1"]
        }]),
    )
    .unwrap();
    let client = MobileClient::open(location.clone()).unwrap();
    let saved: serde_json::Value = read_json(&path).unwrap().unwrap();
    assert!(saved[0].get("disabled_addresses").is_none());
    client.select_chat(Some(id.clone()), Some(9)).unwrap();
    let invite = desktop.invite().unwrap();
    let (approval, pending) = tokio::join!(
        desktop.accept_pairing(&invite),
        client.begin_pairing(invite.to_uri())
    );
    let approval = approval.unwrap();
    let (accepted, confirmed) =
        tokio::join!(approval.approve(), client.confirm_pairing(pending.unwrap()));
    accepted.unwrap();
    assert_eq!(confirmed.unwrap().label, "My Mac");
    drop(client);

    let restored = MobileClient::open(location).unwrap();
    assert_eq!(restored.appearance().unwrap().session, Some(9));
    let store = restored.store().unwrap();
    let [peer] = store.peers.as_slice() else {
        panic!("pairing again must keep a single device");
    };
    assert!(peer.manual_route("192.168.1.166").is_some());
    assert!(peer.manual_route("127.0.0.1").is_some());
}

#[test]
fn paired_catalog_history_and_retry_keep_the_original_submission_id() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let host_key = DeviceKey::generate();
        let host_id = host_key.public();
        let phone = DeviceKey::generate();
        let phone_id = phone.public();
        let observed = Arc::new(Mutex::new(Vec::new()));
        let requests = observed.clone();
        let received = Arc::new(tokio::sync::Notify::new());
        let release_receipt = Arc::new(tokio::sync::Notify::new());
        let host_received = received.clone();
        let host_release = release_receipt.clone();
        let catalog_entered = Arc::new(tokio::sync::Notify::new());
        let catalog_release = Arc::new(tokio::sync::Notify::new());
        let host_catalog_entered = catalog_entered.clone();
        let host_catalog_release = catalog_release.clone();
        let (ready, address) = tokio::sync::oneshot::channel();
        let host = tokio::spawn(sessions::serve(
            host_key,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |address| {
                let _ = ready.send(address);
            },
            move |peer| peer == phone_id,
            move |_, request| {
                let requests = requests.clone();
                let received = host_received.clone();
                let release_receipt = host_release.clone();
                let catalog_entered = host_catalog_entered.clone();
                let catalog_release = host_catalog_release.clone();
                async move {
                    match request {
                        HostRequest::ComposerDraft { session: 9, change } =>
                            sessions::Response::ComposerDraft(change.unwrap_or_else(|| sessions::DraftEdit {
                                revision: "base".into(), text: "host draft".into(),
                            })),
                        HostRequest::Catalog { query, .. } => {
                            if query == "hold catalog" {
                                catalog_entered.notify_one();
                                catalog_release.notified().await;
                            }
                            sessions::Response::Catalog {
                                counts: None,
                                sessions: vec![],
                                more: false,
                                machine_name: "Test desk".into(),
                            }
                        }
                        HostRequest::Transcript {
                            session: 9,
                            revision: None,
                            before: None,
                        } => {
                            let mut conversation =
                                farcaster_conversation::ConversationState::default();
                            conversation.push_extension_notice("History from the desktop".into());
                            conversation.reduce(&serde_json::json!({
                                "type": "tool_execution_start", "toolCallId": "command",
                                "toolName": "bash",
                                "args": {"command": "/bin/sh -lc \"echo hello\"", "timeout": 30},
                            }));
                            conversation.reduce(&serde_json::json!({
                                "type": "tool_execution_end", "toolCallId": "command",
                                "isError": true, "result": {"content": [{"type": "text", "text": "Timeout: 30"}]},
                            }));
                            conversation.reduce(&serde_json::json!({
                                "type": "tool_execution_start", "toolCallId": "read",
                                "toolName": "read", "args": {"path": "main.rs"},
                            }));
                            conversation.reduce(&serde_json::json!({
                                "type": "tool_execution_update", "toolCallId": "read",
                                "partialResult": {"content": [{"type": "text", "text": "Path: main.rs"}]},
                            }));
                            conversation.reduce(&serde_json::json!({
                                "type": "message_end", "message": {
                                    "role": "custom", "customType": "subagent-result", "content": "**Subagent findings**",
                                },
                            }));
                            conversation.reduce(&serde_json::json!({
                                "type": "peer_message", "from": "worker-1", "message": "**Peer report**",
                            }));
                            sessions::Response::Transcript {
                                revision: 31,
                                page: sessions::Transcript {
                                    first: 0,
                                    total: conversation.items.len(),
                                    rows: conversation.items.iter().enumerate()
                                        .map(|(index, item)| Arc::new(Row::from_item(index, item)))
                                        .collect(),
                                    question: None,
                                    context_percent: None,
                                    running: false,
                                    status: None,
                                    steering: 0,
                                    queued: 0,
                                },
                            }
                        }
                        HostRequest::Prompt {
                            session: 9,
                            id,
                            text,
                            ..
                        } => {
                            let first = {
                                let mut requests = requests.lock().unwrap();
                                requests.push((id, text));
                                requests.len() == 1
                            };
                            if first {
                                received.notify_one();
                                release_receipt.notified().await;
                                sessions::Response::Rejected(
                                    sessions::DESKTOP_REQUEST_TIMEOUT.into(),
                                )
                            } else {
                                sessions::Response::Submitted
                            }
                        }
                        _ => panic!("unexpected request"),
                    }
                }
            },
        ));
        let address = address.await.unwrap();
        let peer = Peer::new(host_id, address).unwrap();
        let link = Arc::new(Client::connect_direct(phone, &peer).await.unwrap());
        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        let confirmed = ConfirmedPeer::from_peer(&peer);
        client.save_peers(std::slice::from_ref(&confirmed)).unwrap();
        client.store().unwrap().peers.push(confirmed);
        client.clients.lock().await.insert(host_id, link.clone());
        let machine = host_id.to_string();

        let draft = client.sync_composer_text(machine.clone(), 9, None).await.unwrap();
        assert_eq!(draft.text, "host draft");
        let updated = client.sync_composer_text(machine.clone(), 9, Some(SharedComposerDraft {
            revision: draft.revision, text: "phone edit".into(),
        })).await.unwrap();
        assert_eq!(updated.text, "phone edit");
        assert!(client.pending_messages(machine.clone(), 9).unwrap().is_empty());

        // Keep a route open without answering its handshake. The cached host
        // must still serve both its drawer and its transcript during that dial.
        let silent = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let std::net::SocketAddr::V4(address) = silent.local_addr().unwrap() else {
            unreachable!();
        };
        let offline = DeviceKey::generate().public();
        let offline_peer = Peer::new(offline, address).unwrap();
        client
            .store()
            .unwrap()
            .peers
            .push(ConfirmedPeer::from_peer(&offline_peer));
        let offline = offline.to_string();
        let mut offline_dial = Box::pin(client.connected(&offline));
        poll_fn(|cx| {
            assert!(offline_dial.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;

        assert!(
            tokio::time::timeout(
                Duration::from_secs(2),
                client.catalog(machine.clone(), String::new(), 0),
            )
            .await
            .expect("offline desktop blocked the catalog")
            .unwrap()
            .chats
            .is_empty()
        );
        let (catalog, history) = tokio::join!(
            client.catalog(machine.clone(), "hold catalog".into(), 0),
            async {
                tokio::time::timeout(Duration::from_secs(2), catalog_entered.notified())
                    .await
                    .expect("desktop did not start the catalog request");
                let history = tokio::time::timeout(
                    Duration::from_secs(2),
                    client.history(machine.clone(), 9, None, None),
                )
                .await;
                catalog_release.notify_one();
                history
            }
        );
        catalog.unwrap();
        let HistoryUpdate::Page { page } = history
            .expect("the desktop's held catalog request blocked transcript history")
            .unwrap()
        else {
            panic!("expected history");
        };
        drop(offline_dial);
        assert_eq!(page.rows[0].text, "History from the desktop");
        assert!(page.rows[0].activity.is_none());
        assert!(page.rows[0].tool.is_none());
        let command = page.rows[1].tool.as_ref().unwrap();
        assert_eq!(command.status, Some(ActivityToolStatus::Failed));
        assert_eq!(command.command.as_deref(), Some("echo hello"));
        assert_eq!(page.rows[1].text, "Timeout: 30");
        assert!(page.rows[1].output.is_empty());
        let read = page.rows[2].tool.as_ref().unwrap();
        assert_eq!(read.status, Some(ActivityToolStatus::Running));
        assert_eq!(read.targets, ["main.rs"]);
        assert!(page.rows[2].text.is_empty());
        assert_eq!(page.rows[2].output, "Path: main.rs");
        for (row, label, content) in [
            (&page.rows[3], "Subagent result", "<strong>Subagent findings</strong>"),
            (&page.rows[4], "Worker · worker-1", "<strong>Peer report</strong>"),
        ] {
            assert!(matches!(row.kind, RowKind::Assistant));
            assert_eq!(row.label, label);
            assert!(row.html.as_ref().is_some_and(|html| html.contains(content)));
        }
        assert_eq!(
            activity_heading(
                page.rows
                    .into_iter()
                    .filter_map(|row| row.activity)
                    .collect()
            ),
            "1 read · 1 command · Reading…",
        );
        let draft = |text: &str| Draft {
            text: text.into(),
            selection_start: 0,
            selection_end: 0,
        };
        let key = client.stage_message(machine.clone(), 9, draft("First prompt"), false).await.unwrap();
        assert_eq!(client.waiting_messages().unwrap()[0].key, key);
        assert!(client.draft(machine.clone(), 9).unwrap().text.is_empty());
        let submission = client.resume_waiting_message(client.waiting_messages().unwrap().pop().unwrap());
        let check_before_receipt = async {
            tokio::time::timeout(Duration::from_secs(2), received.notified())
                .await
                .expect("desktop did not receive the prompt");
            assert_eq!(
                client.pending_messages(machine.clone(), 9).unwrap()[0].text,
                "First prompt"
            );
            assert!(matches!(
                client.discard_pending(machine.clone(), 9, key.clone()).await,
                Err(MobileError::MessageSending)
            ));
            let next = tokio::time::timeout(
                Duration::from_secs(1), client.stage_message(machine.clone(), 9, draft("Another prompt"), false),
            ).await.expect("enqueue cannot wait for the remote receipt").unwrap();
            tokio::time::timeout(Duration::from_secs(1), client.discard_pending(machine.clone(), 9, next))
                .await.expect("dismissing a different message cannot wait for the remote receipt").unwrap();
            client.save_draft(machine.clone(), 9, draft("Next draft")).unwrap();
            release_receipt.notify_one();
        };
        let (result, ()) = tokio::join!(submission, check_before_receipt);
        assert!(matches!(result.unwrap(), Some(SendResult::Unconfirmed { .. })));
        drop(client);

        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        client.clients.lock().await.insert(host_id, link.clone());
        let pending = client
            .pending_messages(machine.clone(), 9)
            .unwrap()
            .pop()
            .unwrap();
        assert_eq!(pending.text, "First prompt");
        assert_eq!(pending.key, key);
        assert!(client.waiting_messages().unwrap().is_empty());
        client.request_retry(machine.clone(), 9, pending.key).await.unwrap();
        drop(client);
        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        client.clients.lock().await.insert(host_id, link.clone());
        let retry = client.waiting_messages().unwrap().pop().unwrap();
        assert_eq!(retry.key, key);
        assert!(matches!(client.resume_waiting_message(retry).await.unwrap(),
            Some(SendResult::Submitted { .. })
        ));
        assert!(client.pending_messages(machine.clone(), 9).unwrap().is_empty());
        assert_eq!(client.draft(machine, 9).unwrap().text, "Next draft");
        client
            .set_lan_network(LanNetwork {
                generation: 2,
                routes: vec![],
            })
            .await;
        client
            .set_lan_network(LanNetwork {
                generation: 1,
                routes: vec![],
            })
            .await;
        assert_eq!(client.network.borrow().as_ref().unwrap().generation, 2);
        assert!(matches!(
            link.request(Request::Projects).await,
            Err(Error::Connection)
        ));
        assert!(client.replace_client(link, Some(1), &Dial::Automatic).await.is_err());
        assert!(client.clients.lock().await.is_empty());
        let observed = observed.lock().unwrap();
        assert_eq!(observed.len(), 2);
        assert_eq!(observed[0], observed[1]);
        host.abort();
    });
}

#[test]
fn restores_qualified_legacy_selection_and_each_queued_prompt_once() {
    let directory = tempfile::tempdir().unwrap();
    let desktop = DeviceKey::generate().public();
    let machine = desktop.to_string();
    let peer =
        ConfirmedPeer::from_peer(&Peer::new(desktop, "192.168.1.3:7433".parse().unwrap()).unwrap());
    let path = directory.path().join("replay.json");
    let session = MachineSessionId::new(desktop, 9);
    let first = serde_json::json!({ "id": vec![1u8; 16], "session": session, "text": "first" });
    let second = serde_json::json!({ "id": vec![2u8; 16], "session": session, "text": "second" });
    drafts::write(
        &path,
        &serde_json::json!({
            "authenticated_peer": peer,
            "remote_session_id": session,
            "theme": "Rosé Pine",
            "device_name": "Original phone",
            "group_sessions_by_project": true,
            "pending_prompts": [first.clone(), second],
            "machines": [{ "peer": peer, "selected": session, "pending": [first] }],
        }),
    )
    .unwrap();
    let bytes = fs::read(&path).unwrap();
    let open = || MobileClient::open(directory.path().display().to_string()).unwrap();
    let mobile = open();
    let state = mobile.appearance().unwrap();
    assert_eq!(state.machine.as_deref(), Some(machine.as_str()));
    assert_eq!(state.session, Some(9));
    assert_eq!(state.theme, "Rosé Pine");
    assert_eq!(state.device_name, "Original phone");
    assert!(state.group_by_project);
    for expected in ["first", "second"] {
        let mobile = open();
        let mut pending = mobile
            .pending_messages(machine.clone(), 9)
            .unwrap()
            .into_iter();
        let message = pending.next().unwrap();
        assert_eq!(message.text, expected);
        futures_lite::future::block_on(mobile.discard_pending(machine.clone(), 9, message.key))
            .unwrap();
    }
    assert!(open().pending_messages(machine, 9).unwrap().is_empty());
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn transcript_confirms_only_the_matching_send_and_keeps_a_new_draft() {
    let directory = tempfile::tempdir().unwrap();
    let owner = DeviceKey::generate().public();
    let machine = owner.to_string();
    let peer =
        ConfirmedPeer::from_peer(&Peer::new(owner, "192.168.1.3:7434".parse().unwrap()).unwrap());
    drafts::write(&directory.path().join("compose-machines.json"), &[peer]).unwrap();
    let client = MobileClient::open(directory.path().display().to_string()).unwrap();
    let path = client.pending_path(owner, 9);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = PendingSend {
        id: [4; 16],
        text: "Earlier prompt".into(),
        steer: false,
        attachment: None,
        composer_attachment: None,
        voice: false,
        voice_source: None,
        detached_draft: false,
        waiting_for_connection: false,
        retry_requested: false,
        failed: false,
        failure_reason: None,
    };
    drafts::write(&path, &original).unwrap();
    let replacement = Draft {
        text: "New draft".into(),
        selection_start: 9,
        selection_end: 9,
    };
    client.save_draft(machine.clone(), 9, replacement).unwrap();

    assert!(
        client
            .confirm_pending(machine.clone(), 9, vec![sessions::submission_key([5; 16])])
            .unwrap()
            .is_none()
    );
    assert!(path.exists());
    let receipt = client
        .confirm_pending(
            machine.clone(),
            9,
            vec![sessions::submission_key(original.id)],
        )
        .unwrap()
        .unwrap();
    assert!(receipt.cleared_draft.is_none());
    assert!(receipt.pending.is_empty());
    assert!(!path.exists());
    assert_eq!(client.draft(machine, 9).unwrap().text, "New draft");
}

#[test]
fn identical_staged_messages_reconcile_and_dismiss_by_id() {
    let directory = tempfile::tempdir().unwrap();
    let owner = DeviceKey::generate().public();
    let machine = owner.to_string();
    let peer =
        ConfirmedPeer::from_peer(&Peer::new(owner, "192.168.1.3:7434".parse().unwrap()).unwrap());
    drafts::write(&directory.path().join("compose-machines.json"), &[peer]).unwrap();
    let open = || MobileClient::open(directory.path().display().to_string()).unwrap();
    let client = open();
    let draft = |text: &str| Draft {
        text: text.into(),
        selection_start: 0,
        selection_end: 0,
    };
    let first = futures_lite::future::block_on(client.stage_message(
        machine.clone(),
        9,
        draft("same"),
        false,
    ))
    .unwrap();
    let second = futures_lite::future::block_on(client.stage_message(
        machine.clone(),
        9,
        draft("same"),
        true,
    ))
    .unwrap();
    assert_ne!(first, second);
    client
        .save_draft(machine.clone(), 9, draft("next draft"))
        .unwrap();
    drop(client);

    let client = open();
    assert_eq!(
        client
            .waiting_messages()
            .unwrap()
            .into_iter()
            .map(|message| message.key)
            .collect::<Vec<_>>(),
        [first.as_str(), second.as_str()],
    );
    let messages = client.pending_messages(machine.clone(), 9).unwrap();
    assert_eq!(
        messages
            .iter()
            .map(|message| &message.key)
            .collect::<Vec<_>>(),
        vec![&first, &second]
    );
    let receipt = client
        .confirm_pending(machine.clone(), 9, vec![second.clone()])
        .unwrap()
        .unwrap();
    assert!(receipt.cleared_draft.is_none());
    assert_eq!(receipt.pending[0].key, first);
    futures_lite::future::block_on(client.discard_pending(machine.clone(), 9, second)).unwrap();
    assert_eq!(
        client.pending_messages(machine.clone(), 9).unwrap()[0].key,
        first
    );
    assert_eq!(client.draft(machine, 9).unwrap().text, "next draft");
}

#[test]
fn retrying_a_project_launch_reuses_the_id_saved_by_gpui() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let host = DeviceKey::generate();
        let owner = host.public();
        let phone = DeviceKey::generate();
        let phone_id = phone.public();
        let project = [4; 16];
        let resume_id = [8; 16];
        let (ready, address) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(sessions::serve(
            host,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |address| {
                let _ = ready.send(address);
            },
            move |peer| peer == phone_id,
            move |_, request| async move {
                match request {
                    HostRequest::SetupChat {
                        setup: sessions::ChatSetup::Launch { key, .. },
                        ..
                    } => {
                        assert_eq!(key, resume_id);
                        sessions::Response::Rejected(
                            "Fixture stopped after checking the ID.".into(),
                        )
                    }
                    _ => panic!("unexpected request"),
                }
            },
        ));
        let peer = Peer::new(owner, address.await.unwrap()).unwrap();
        let replay = directory.path().join("replay.json");
        let setup = sessions::ChatSetup::Launch {
            expected_project: Some(sessions::ProjectId(project)),
            mode_revision: 3,
            new_directory: false,
            key: resume_id,
            directory: None,
            backend: "test".into(),
            profile: None,
            provider: "test".into(),
            model: "test".into(),
            effort: None,
        };
        drafts::write(
            &replay,
            &serde_json::json!({
                "authenticated_peer": ConfirmedPeer::from_peer(&peer),
                "project_preferences": {
                    (sessions::submission_key(project)): {
                        "draft": "Saved first message",
                        "attempt": resume_id,
                        "launch": { "machine": owner, "setup": setup },
                    },
                },
            }),
        )
        .unwrap();
        let before = fs::read(&replay).unwrap();
        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        client.clients.lock().await.insert(
            owner,
            Arc::new(Client::connect_direct(phone, &peer).await.unwrap()),
        );
        let machine = owner.to_string();
        assert!(
            client
                .pending_project_launch(machine.clone(), vec![7; 16], project.to_vec(), false)
                .unwrap()
                .is_none()
        );
        let recovered = client
            .pending_project_launch(machine.clone(), project.to_vec(), project.to_vec(), true)
            .unwrap()
            .unwrap();
        let draft = recovered.draft.unwrap();
        assert_eq!(draft.text, "Saved first message");
        let error = client
            .start_project_chat(
                machine.clone(),
                project.to_vec(),
                project.to_vec(),
                None,
                recovered.options,
                draft,
            )
            .await
            .err()
            .unwrap();
        assert_eq!(error.to_string(), "Fixture stopped after checking the ID.");
        client
            .edit_project_launch(machine.clone(), project.to_vec())
            .await
            .unwrap();
        assert!(
            client
                .pending_project_launch(machine, project.to_vec(), project.to_vec(), true)
                .unwrap()
                .is_none()
        );
        assert_eq!(fs::read(replay).unwrap(), before);
        server.abort();
    });
}

#[test]
fn old_host_synthetic_draft_sends_to_the_positive_source_after_restart() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let host = DeviceKey::generate();
        let owner = host.public();
        let phone = DeviceKey::generate();
        let phone_id = phone.public();
        let session = sessions::Session {
            sidebar: None,
            id: 9,
            title: "Existing chat".into(),
            project: "Test project".into(),
            backend: "test".into(),
            preview: String::new(),
            draft: false,
            project_uid: None,
            status: None,
            running: false,
            updated_ms: None,
        };
        let (ready, address) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(sessions::serve(
            host,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |address| {
                let _ = ready.send(address);
            },
            move |peer| peer == phone_id,
            move |_, request| {
                let session = session.clone();
                async move {
                    match request {
                        HostRequest::Catalog { .. } => sessions::Response::Catalog {
                            counts: None,
                            sessions: vec![session],
                            more: false,
                            machine_name: "Old host".into(),
                        },
                        HostRequest::NewDraft { from: Some(9) } => {
                            sessions::Response::Rejected("Invalid request.".into())
                        }
                        HostRequest::SessionInfo { session: -9 } => sessions::Response::Rejected(
                            "This session is no longer available.".into(),
                        ),
                        HostRequest::StartChat { from, text, .. } => {
                            assert_eq!(from, 9);
                            assert_eq!(text, "First message");
                            sessions::Response::ChatStarted {
                                session: sessions::Session { id: 22, ..session },
                            }
                        }
                        _ => panic!("unexpected request"),
                    }
                }
            },
        ));
        let peer = Peer::new(owner, address.await.unwrap()).unwrap();
        drafts::write(
            &directory.path().join("compose-machines.json"),
            &[ConfirmedPeer::from_peer(&peer)],
        )
        .unwrap();
        let open = || MobileClient::open(directory.path().display().to_string()).unwrap();
        let link = Arc::new(Client::connect_direct(phone, &peer).await.unwrap());
        let client = open();
        client.clients.lock().await.insert(owner, link.clone());
        let machine = owner.to_string();
        let draft = client
            .new_legacy_project_chat(machine.clone(), Some(9))
            .await
            .unwrap();
        assert_eq!(draft.id, -9);
        assert_eq!(client.appearance().unwrap().session, Some(-9));
        drop(client);

        let client = open();
        client.clients.lock().await.insert(owner, link.clone());
        assert_eq!(
            client
                .restore_chat_details(machine.clone(), -9)
                .await
                .unwrap()
                .chat
                .id,
            -9
        );
        client
            .stage_message(
                machine,
                -9,
                Draft {
                    text: "First message".into(),
                    selection_start: 0,
                    selection_end: 0,
                },
                false,
            )
            .await
            .unwrap();
        let queued = client.waiting_messages().unwrap().pop().unwrap();
        assert!(
            matches!(client.resume_waiting_message(queued).await.unwrap(),
            Some(SendResult::Started { chat }) if chat.id == 22)
        );
        assert_eq!(client.appearance().unwrap().session, Some(22));
        let migrated_directory = tempfile::tempdir().unwrap();
        let migration_checkpoint = migrated_directory.path().join("replay.json");
        drafts::write(
            &migration_checkpoint,
            &serde_json::json!({
                "authenticated_peer": ConfirmedPeer::from_peer(&peer),
                "remote_session_id": MachineSessionId::new(owner, -9),
                "desktop_draft": false,
            }),
        )
        .unwrap();
        let migrated = MobileClient::open(migrated_directory.path().display().to_string()).unwrap();
        migrated.clients.lock().await.insert(owner, link);
        let restored = migrated
            .restore_chat_details(owner.to_string(), -9)
            .await
            .unwrap();
        assert_eq!(restored.chat.id, -9);
        assert_eq!(migrated.appearance().unwrap().session, Some(-9));
        server.abort();
    });
}

#[test]
fn dismiss_pending_voice_interrupts_a_stalled_connection_and_releases_the_mic() {
    let directory = tempfile::tempdir().unwrap();
    let owner = DeviceKey::generate().public();
    let machine = owner.to_string();
    let peer = Peer::new(owner, "192.168.1.3:7434".parse().unwrap()).unwrap();
    drafts::write(
        &directory.path().join("compose-machines.json"),
        &[ConfirmedPeer::from_peer(&peer)],
    )
    .unwrap();
    let client = MobileClient::open(directory.path().display().to_string()).unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let capture = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&capture.path, vec![0; 3200]).unwrap();
        client.stage_voice(machine.clone(), 9).await.unwrap();
        let message = client.waiting_messages().unwrap().pop().unwrap();
        let key = message.key.clone();

        // Hold the dial gate to model an offline desktop without waiting for a real timeout.
        let dial = client.connection_gate(owner).await.unwrap();
        let mut delivery = Box::pin(client.resume_waiting_message(message));
        poll_fn(|cx| {
            assert!(delivery.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        let queue = client.send_queue(owner, 9).unwrap();
        assert!(queue.delivery.try_lock().is_err());
        assert!(queue.state.try_lock().is_ok());

        let (dismissed, delivered) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(
                client.discard_pending(machine.clone(), 9, key.clone()),
                delivery
            )
        })
        .await
        .expect("dismissal must finish while the dial is still blocked");
        dismissed.unwrap();
        assert!(delivered.unwrap().is_none());
        assert!(!Path::new(&capture.path).is_file());
        assert!(
            client
                .pending_messages(machine.clone(), 9)
                .unwrap()
                .is_empty()
        );
        assert!(!client.has_unqueued_voice(machine.clone(), 9).await.unwrap());

        let text = client
            .stage_message(
                machine.clone(),
                9,
                Draft {
                    text: "Text before voice".into(),
                    selection_start: 0,
                    selection_end: 0,
                },
                false,
            )
            .await
            .unwrap();
        let next = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&next.path, vec![0; 3200]).unwrap();
        client.stage_voice(machine.clone(), 9).await.unwrap();
        client
            .discard_pending(machine.clone(), 9, key)
            .await
            .unwrap();
        let pending = client.pending_messages(machine, 9).unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].key, text);
        assert_eq!(pending[1].text, "Voice message");
        let later = client.waiting_messages().unwrap().pop().unwrap();
        assert_eq!(later.key, pending[1].key);
        assert!(matches!(
            client.resume_waiting_message(later).await.unwrap(),
            Some(SendResult::WaitingForConnection)
        ));
        drop(dial);
    });
}

#[test]
fn queued_voice_keeps_its_audio_while_another_recording_is_made() {
    let directory = tempfile::tempdir().unwrap();
    let owner = DeviceKey::generate().public();
    let machine = owner.to_string();
    let peer = Peer::new(owner, "192.168.1.3:7434".parse().unwrap()).unwrap();
    drafts::write(
        &directory.path().join("compose-machines.json"),
        &[ConfirmedPeer::from_peer(&peer)],
    )
    .unwrap();
    let open = || MobileClient::open(directory.path().display().to_string()).unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let client = open();
        // The previous APK wrote the session's recording directly into this folder.
        let old = directory
            .path()
            .join("compose-recordings")
            .join(&machine)
            .join("9");
        fs::create_dir_all(&old).unwrap();
        let id = [1u8; 16];
        drafts::write(
            &old.join("recording.json"),
            &serde_json::json!({"id": id, "steer": false}),
        )
        .unwrap();
        fs::write(old.join("capture.pcm"), [1, 2]).unwrap();
        client.stage_voice(machine.clone(), 9).await.unwrap();
        assert!(!client.has_unqueued_voice(machine.clone(), 9).await.unwrap());

        let second = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&second.path, [3, 4]).unwrap();
        assert_eq!(fs::read(old.join("capture.pcm")).unwrap(), [1, 2]);
        assert!(client.has_unqueued_voice(machine.clone(), 9).await.unwrap());
        assert!(client.begin_voice(machine.clone(), 9, false).await.is_err());
        drop(client);

        let client = open();
        assert!(client.has_unqueued_voice(machine.clone(), 9).await.unwrap());
        client.stage_voice(machine.clone(), 9).await.unwrap();
        assert!(!client.has_unqueued_voice(machine.clone(), 9).await.unwrap());
        let pending = client.pending_messages(machine.clone(), 9).unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].key, sessions::submission_key(id));
        assert_eq!(pending[0].text, "Voice message");
        assert_eq!(pending[1].text, "Voice message");

        let third = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&third.path, [5, 6]).unwrap();
        assert_ne!(second.path, third.path);
        client
            .discard_pending(machine.clone(), 9, pending[0].key.clone())
            .await
            .unwrap();
        assert!(!old.join("capture.pcm").exists());
        assert_eq!(fs::read(&second.path).unwrap(), [3, 4]);
        assert_eq!(fs::read(&third.path).unwrap(), [5, 6]);
        assert!(client.has_unqueued_voice(machine.clone(), 9).await.unwrap());

        client
            .discard_pending(machine.clone(), 9, pending[1].key.clone())
            .await
            .unwrap();
        assert!(!Path::new(&second.path).exists());
        assert_eq!(fs::read(&third.path).unwrap(), [5, 6]);
        client.discard_voice(machine.clone(), 9).await.unwrap();
        assert!(!Path::new(&third.path).exists());
        assert!(client.pending_messages(machine, 9).unwrap().is_empty());
    });
}

#[test]
fn dismiss_pending_voice_interrupts_hex_preparation_without_submitting() {
    let directory = tempfile::tempdir().unwrap();
    let host = DeviceKey::generate();
    let owner = host.public();
    let machine = owner.to_string();
    let phone = DeviceKey::generate();
    let phone_id = phone.public();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let (ready, address) = tokio::sync::oneshot::channel();
        let probed = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let submitted = Arc::new(AtomicBool::new(false));
        let server = tokio::spawn(sessions::serve(
            host,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |address| {
                let _ = ready.send(address);
            },
            move |peer| peer == phone_id,
            {
                let (probed, release, submitted) =
                    (probed.clone(), release.clone(), submitted.clone());
                move |_, request| {
                    let (probed, release, submitted) =
                        (probed.clone(), release.clone(), submitted.clone());
                    async move {
                        if matches!(&request, HostRequest::Dictate { pcm } if pcm.is_empty()) {
                            probed.notify_one();
                            release.notified().await;
                            sessions::Response::Rejected("Hex unavailable".into())
                        } else if let HostRequest::Prompt {
                            session: 10, text, ..
                        } = request
                        {
                            assert_eq!(text, "Unrelated text");
                            sessions::Response::Submitted
                        } else {
                            submitted.store(true, Ordering::Release);
                            sessions::Response::Submitted
                        }
                    }
                }
            },
        ));
        let peer = Peer::new(owner, address.await.unwrap()).unwrap();
        drafts::write(
            &directory.path().join("compose-machines.json"),
            &[ConfirmedPeer::from_peer(&peer)],
        )
        .unwrap();
        let client = Arc::new(MobileClient::open(directory.path().display().to_string()).unwrap());
        let link = Arc::new(Client::connect_direct(phone, &peer).await.unwrap());
        client.clients.lock().await.insert(owner, link);
        let capture = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&capture.path, vec![0; 3200]).unwrap();
        client.stage_voice(machine.clone(), 9).await.unwrap();
        let message = client.waiting_messages().unwrap().pop().unwrap();
        let key = message.key.clone();
        let worker = client.clone();
        let delivery = tokio::spawn(async move { worker.resume_waiting_message(message).await });
        tokio::time::timeout(Duration::from_secs(2), probed.notified())
            .await
            .unwrap();
        client
            .stage_message(
                machine.clone(),
                10,
                Draft {
                    text: "Unrelated text".into(),
                    selection_start: 0,
                    selection_end: 0,
                },
                false,
            )
            .await
            .unwrap();
        let unrelated = client
            .waiting_messages()
            .unwrap()
            .into_iter()
            .find(|message| message.session == 10)
            .unwrap();
        let sent = tokio::time::timeout(
            Duration::from_secs(2),
            client.resume_waiting_message(unrelated),
        )
        .await
        .expect("another chat can send while the original request is stalled")
        .unwrap();
        assert!(matches!(sent, Some(SendResult::Submitted { .. })));
        tokio::time::timeout(
            Duration::from_secs(1),
            client.discard_pending(machine.clone(), 9, key),
        )
        .await
        .expect("dismissal must finish while Hex is still pending")
        .unwrap();
        release.notify_one();
        assert!(delivery.await.unwrap().unwrap().is_none());
        assert!(!submitted.load(Ordering::Acquire));
        assert!(client.pending_messages(machine, 9).unwrap().is_empty());
        assert!(!Path::new(&capture.path).is_file());
        server.abort();
    });
}

#[test]
fn voice_attachment_move_recovers_after_interruption_or_a_failed_draft_write() {
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        for fail_draft_write in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let owner = DeviceKey::generate().public();
            let machine = owner.to_string();
            let peer = Peer::new(owner, "192.168.1.3:7434".parse().unwrap()).unwrap();
            drafts::write(
                &directory.path().join("compose-machines.json"),
                &[ConfirmedPeer::from_peer(&peer)],
            )
            .unwrap();
            let open = || MobileClient::open(directory.path().display().to_string()).unwrap();
            let client = open();
            let draft = Draft {
                text: "Keep typing later".into(),
                selection_start: 4,
                selection_end: 7,
            };
            client.save_draft(machine.clone(), 9, draft.clone()).unwrap();
            let jpeg = vec![0xff, 0xd8, 0xff, 0xd9];
            let attach = || {
                client
                    .change_attachment(machine.clone(), 9, photo(jpeg.clone()))
                    .unwrap()
            };
            attach();
            let capture = client.begin_voice(machine.clone(), 9, false).await.unwrap();
            fs::write(&capture.path, [1, 2]).unwrap();

            let draft_path = directory
                .path()
                .join("composer-drafts")
                .join(&machine)
                .join("9.draft");
            let saved = draft_path.with_extension("backup");
            if fail_draft_write {
                fs::rename(&draft_path, &saved).unwrap();
                fs::create_dir(&draft_path).unwrap();
            }
            let move_path = client.voice_attachment_move_path(owner, 9);
            let staged = client.stage_voice(machine.clone(), 9).await.unwrap();
            let (path, pending) = client.pending_by_key(owner, 9, &staged.key).unwrap().unwrap();
            assert!(staged.moved_attachment);
            assert!(matches!(pending.composer_attachment, Some(Upload::Image(image)) if image.bytes() == Some(jpeg.clone())));
            if !fail_draft_write {
                assert!(!move_path.exists());
                // Recreate the state after publishing the outbox entry and
                // before the draft writer has removed its copy.
                attach();
                drafts::write(&move_path, path.file_name().unwrap().to_str().unwrap()).unwrap();
            }
            assert!(move_path.exists());
            drop(client);
            if fail_draft_write {
                fs::remove_dir(&draft_path).unwrap();
                fs::rename(saved, draft_path).unwrap();
            }

            let client = open();
            assert!(client.attachment(machine.clone(), 9).unwrap().is_none());
            assert!(client.draft(machine.clone(), 9).unwrap() == draft);
            assert_eq!(client.waiting_messages().unwrap().pop().unwrap().key, staged.key);
            assert!(Path::new(&capture.path).is_file());
            assert!(!move_path.exists());
        }
    });
}

#[test]
fn unavailable_hex_sends_wav_and_keeps_a_selected_image_in_the_same_message() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let host = DeviceKey::generate();
        let owner = host.public();
        let machine = owner.to_string();
        let phone = DeviceKey::generate();
        let phone_id = phone.public();
        let (ready, address) = tokio::sync::oneshot::channel();
        let (delivered, receipt) = async_channel::bounded(1);
        let updated = Arc::new(AtomicBool::new(false));
        let desktop_updated = updated.clone();
        let server = tokio::spawn(sessions::serve(
            host,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |address| {
                let _ = ready.send(address);
            },
            move |peer| peer == phone_id,
            move |_, request| {
                let delivered = delivered.clone();
                let updated = desktop_updated.clone();
                async move {
                    match request {
                        HostRequest::Dictate { pcm } if pcm.is_empty() => {
                            sessions::Response::Rejected("Hex unavailable".into())
                        }
                        HostRequest::FilePrompt {
                            session: 9,
                            text,
                            file,
                            id,
                            ..
                        } => {
                            assert!(text.is_empty());
                            assert_eq!(file.name(), "Voice message.wav");
                            delivered
                                .send((file.bytes().unwrap(), sessions::submission_key(id), None))
                                .await
                                .unwrap();
                            sessions::Response::Submitted
                        }
                        HostRequest::CheckAttachments if updated.load(Ordering::Acquire) => {
                            sessions::Response::AttachmentsSupported
                        }
                        HostRequest::CheckAttachments => {
                            sessions::Response::Rejected("Invalid request.".into())
                        }
                        HostRequest::AttachmentsPrompt {
                            session: 9,
                            text,
                            attachments: [Upload::File(wav), Upload::File(image)],
                            id,
                            ..
                        } => {
                            assert!(updated.load(Ordering::Acquire));
                            assert!(text.is_empty());
                            assert_eq!(wav.name(), "Voice message.wav");
                            assert_eq!(image.name(), "image.jpeg");
                            delivered
                                .send((
                                    wav.bytes().unwrap(),
                                    sessions::submission_key(id),
                                    image.bytes(),
                                ))
                                .await
                                .unwrap();
                            sessions::Response::Submitted
                        }
                        _ => panic!("unexpected request"),
                    }
                }
            },
        ));
        let peer = Peer::new(owner, address.await.unwrap()).unwrap();
        drafts::write(
            &directory.path().join("compose-machines.json"),
            &[ConfirmedPeer::from_peer(&peer)],
        )
        .unwrap();
        let open = || MobileClient::open(directory.path().display().to_string()).unwrap();
        let link = Arc::new(Client::connect_direct(phone, &peer).await.unwrap());
        let client = open();
        client.clients.lock().await.insert(owner, link.clone());
        let capture = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&capture.path, vec![0; 3200]).unwrap();
        client.stage_voice(machine.clone(), 9).await.unwrap();

        let message = client.waiting_messages().unwrap().pop().unwrap();
        let key = message.key.clone();
        assert!(Path::new(&capture.path).is_file());

        assert!(matches!(
            client.resume_waiting_message(message).await.unwrap(),
            Some(SendResult::Submitted { .. })
        ));
        assert_eq!(
            receipt.try_recv().unwrap(),
            (sessions::pcm_wav(&[0; 3200]), key, None)
        );
        assert!(!Path::new(&capture.path).is_file());

        let jpeg = vec![0xff, 0xd8, 0xff, 0xd9];
        let typed = Draft {
            text: "Keep typing later".into(),
            selection_start: 4,
            selection_end: 7,
        };
        client
            .save_draft(machine.clone(), 9, typed.clone())
            .unwrap();
        client
            .change_attachment(machine.clone(), 9, photo(jpeg.clone()))
            .unwrap();
        let capture = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&capture.path, vec![1; 3200]).unwrap();
        let staged = client.stage_voice(machine.clone(), 9).await.unwrap();
        assert!(staged.moved_attachment);
        let key = staged.key;
        let message = client.waiting_messages().unwrap().pop().unwrap();
        assert_eq!(message.key, key);
        assert!(client.attachment(machine.clone(), 9).unwrap().is_none());
        assert!(client.draft(machine.clone(), 9).unwrap() == typed);
        assert!(matches!(
            client.resume_waiting_message(message).await.unwrap(),
            Some(SendResult::Unconfirmed { reason }) if reason.contains("Update Farcaster")
        ));
        assert!(receipt.try_recv().is_err());
        assert!(Path::new(&capture.path).is_file());
        drop(client);

        updated.store(true, Ordering::Release);
        let client = open();
        client.clients.lock().await.insert(owner, link);
        assert!(client.attachment(machine.clone(), 9).unwrap().is_none());
        assert!(client.draft(machine.clone(), 9).unwrap() == typed);
        client
            .request_retry(machine.clone(), 9, key.clone())
            .await
            .unwrap();
        let message = client.waiting_messages().unwrap().pop().unwrap();
        assert!(matches!(
            client.resume_waiting_message(message).await.unwrap(),
            Some(SendResult::Submitted { .. })
        ));
        assert_eq!(
            receipt.try_recv().unwrap(),
            (sessions::pcm_wav(&[1; 3200]), key, Some(jpeg))
        );
        assert!(!Path::new(&capture.path).is_file());

        let project = vec![3; 16];
        let capture = client
            .begin_project_voice(machine.clone(), project.clone())
            .await
            .unwrap();
        fs::write(&capture.path, [1, 2]).unwrap();
        let draft = Draft {
            text: "Describe this".into(),
            selection_start: 0,
            selection_end: 0,
        };
        client
            .save_project_draft(machine.clone(), project.clone(), draft.clone())
            .unwrap();
        assert!(
            client
                .dictate_project(
                    machine.clone(),
                    machine.clone(),
                    project.clone(),
                    draft.clone()
                )
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            client
                .project_draft(machine.clone(), project.clone())
                .unwrap()
                == draft
        );
        assert_eq!(
            client
                .project_attachment(machine, project)
                .unwrap()
                .as_ref()
                .map(|file| file.name.as_str()),
            Some("Voice message.wav")
        );
        assert!(!Path::new(&capture.path).is_file());
        server.abort();
    });
}

#[test]
fn voice_uploads_full_parts_and_keeps_audio_until_delivery_is_confirmed() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let host = DeviceKey::generate();
        let owner = host.public();
        let phone = DeviceKey::generate();
        let phone_id = phone.public();
        let seen = Arc::new(Mutex::new(None));
        let requests = seen.clone();
        let (ready, address) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(sessions::serve(
            host,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |address| {
                let _ = ready.send(address);
            },
            move |peer| peer == phone_id,
            move |_, request| {
                let requests = requests.clone();
                async move {
                    match request {
                        HostRequest::SaveVoicePart { id, index: 0, pcm } => {
                            assert_eq!(pcm.len(), sessions::VOICE_PART_BYTES.div_ceil(3) * 4);
                            assert!(requests.lock().unwrap().replace(id).is_none());
                            sessions::Response::VoicePartSaved
                        }
                        HostRequest::Dictate { pcm } if pcm.is_empty() => {
                            sessions::Response::DictationReady
                        }
                        HostRequest::TranscribeVoicePart { id, index: 0 } => {
                            assert_eq!(Some(id), *requests.lock().unwrap());
                            sessions::Response::Dictated {
                                text: "Test transcript".into(),
                            }
                        }
                        HostRequest::FilePrompt {
                            session: -9,
                            new_chat: true,
                            id,
                            text,
                            file,
                            ..
                        } => {
                            assert_eq!(Some(id), *requests.lock().unwrap());
                            assert_eq!(text, "Test transcript");
                            assert_eq!(file.name(), "image.jpeg");
                            assert_eq!(file.bytes().expect("JPEG bytes"), [0xff, 0xd8, 0xff, 0xd9]);
                            sessions::Response::Rejected(sessions::DESKTOP_REQUEST_TIMEOUT.into())
                        }
                        HostRequest::SessionInfo { session: -9 } => sessions::Response::Rejected(
                            "This session is no longer available.".into(),
                        ),
                        HostRequest::SessionInfo { session: 9 } => {
                            sessions::Response::SessionInfo {
                                session: sessions::Session {
                                    sidebar: None,
                                    id: 9,
                                    title: "Test voice chat".into(),
                                    project: "Test".into(),
                                    backend: "test".into(),
                                    preview: String::new(),
                                    draft: false,
                                    project_uid: None,
                                    status: None,
                                    running: false,
                                    updated_ms: None,
                                },
                                controls: sessions::Controls::default(),
                            }
                        }
                        HostRequest::Transcript { session: 9, .. } => {
                            sessions::Response::Transcript {
                                revision: 1,
                                page: sessions::Transcript {
                                    first: 0,
                                    total: 0,
                                    rows: vec![],
                                    question: None,
                                    context_percent: None,
                                    running: false,
                                    status: None,
                                    queued: 0,
                                    steering: 0,
                                },
                            }
                        }
                        _ => panic!("unexpected request"),
                    }
                }
            },
        ));
        let peer = Peer::new(owner, address.await.unwrap()).unwrap();
        drafts::write(
            &directory.path().join("compose-machines.json"),
            &[ConfirmedPeer::from_peer(&peer)],
        )
        .unwrap();
        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        let link = Arc::new(Client::connect_direct(phone.clone(), &peer).await.unwrap());
        client.clients.lock().await.insert(owner, link);
        let machine = owner.to_string();
        let capture = client
            .begin_voice(machine.clone(), -9, false)
            .await
            .unwrap();
        assert!(matches!(
            client
                .upload_voice_part(machine.clone(), -9, 0)
                .await
                .unwrap(),
            VoicePart::Recording
        ));
        fs::write(&capture.path, vec![0; sessions::VOICE_PART_BYTES]).unwrap();
        assert!(matches!(
            client
                .upload_voice_part(machine.clone(), -9, 0)
                .await
                .unwrap(),
            VoicePart::Uploaded
        ));
        client
            .set_lan_network(LanNetwork {
                generation: 1,
                routes: vec![],
            })
            .await;
        client
            .change_attachment(machine.clone(), -9, photo(vec![0xff, 0xd8, 0xff, 0xd9]))
            .unwrap();
        client.stage_voice(machine.clone(), -9).await.unwrap();
        let preview = client
            .pending_messages(machine.clone(), -9)
            .unwrap()
            .pop()
            .unwrap();

        assert_eq!(preview.text, "Voice message");
        let pending = client.waiting_messages().unwrap().pop().unwrap();
        let submission = pending.key.clone();
        assert!(matches!(
            client.resume_waiting_message(pending).await.unwrap(),
            Some(SendResult::WaitingForConnection)
        ));
        drop(client);

        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        let saved = client
            .pending_messages(machine.clone(), -9)
            .unwrap()
            .pop()
            .unwrap();

        assert_eq!(saved.text, "Voice message");
        let pending = client.waiting_messages().unwrap().pop().unwrap();
        assert_eq!(pending.key, submission);
        let link = Arc::new(Client::connect_direct(phone, &peer).await.unwrap());
        client.clients.lock().await.insert(owner, link);
        assert!(matches!(
            client.resume_waiting_message(pending).await.unwrap(),
            Some(SendResult::Unconfirmed { .. })
        ));
        assert!(client.waiting_messages().unwrap().is_empty());
        let reopened = MobileClient::open(directory.path().display().to_string()).unwrap();
        let pending = reopened.pending_messages(machine.clone(), -9).unwrap();
        assert_eq!(pending.len(), 1);

        assert_eq!(pending[0].text, "Test transcript");
        assert!(!pending[0].waiting_for_connection);
        assert_eq!(
            pending[0].failure_reason.as_deref(),
            Some(sessions::DESKTOP_REQUEST_TIMEOUT),
        );
        reopened
            .set_lan_network(LanNetwork {
                generation: 1,
                routes: vec![],
            })
            .await;
        reopened
            .request_retry(machine.clone(), -9, submission.clone())
            .await
            .unwrap();
        let retry = reopened.waiting_messages().unwrap().pop().unwrap();
        assert!(matches!(
            reopened.resume_waiting_message(retry).await.unwrap(),
            Some(SendResult::WaitingForConnection)
        ));
        let retried = reopened.pending_messages(machine.clone(), -9).unwrap();
        assert_eq!(retried[0].failed, pending[0].failed);
        assert!(retried[0].waiting_for_connection);
        assert_eq!(
            retried[0].failure_reason.as_deref(),
            Some(sessions::DESKTOP_REQUEST_TIMEOUT),
        );
        assert!(Path::new(&capture.path).is_file());
        assert_eq!(
            client
                .restore_chat_details(machine.clone(), -9)
                .await
                .unwrap()
                .chat
                .id,
            9
        );
        assert!(Path::new(&capture.path).is_file());
        let key = sessions::submission_key(seen.lock().unwrap().unwrap());
        let receipt = client
            .confirm_pending(machine.clone(), 9, vec![key])
            .unwrap()
            .unwrap();
        assert!(receipt.pending.is_empty());
        assert!(!client.has_unqueued_voice(machine, -9).await.unwrap());
        server.abort();
    });
}

#[test]
fn project_voice_recovers_legacy_preview_without_replacing_edits() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let host = DeviceKey::generate();
        let owner = host.public();
        let phone = DeviceKey::generate();
        let phone_id = phone.public();
        let (ready, address) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(sessions::serve(
            host,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |address| {
                let _ = ready.send(address);
            },
            move |peer| peer == phone_id,
            |_, request| async move {
                match request {
                    HostRequest::Dictate { pcm } if pcm.is_empty() => {
                        sessions::Response::DictationReady
                    }
                    HostRequest::TranscribeVoicePart { index: 0, .. } => {
                        sessions::Response::Dictated { text: "Hex".into() }
                    }
                    _ => panic!("unexpected request"),
                }
            },
        ));
        let peer = Peer::new(owner, address.await.unwrap()).unwrap();
        drafts::write(
            &directory.path().join("compose-machines.json"),
            &[ConfirmedPeer::from_peer(&peer)],
        )
        .unwrap();
        let machine = owner.to_string();
        let project = vec![1; 16];
        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        client
            .set_lan_network(LanNetwork {
                generation: 1,
                routes: vec![],
            })
            .await;
        let capture = client
            .begin_project_voice(machine.clone(), project.clone())
            .await
            .unwrap();
        fs::write(&capture.path, vec![0; 3200]).unwrap();
        let draft = Draft {
            text: "🎙️ old text".into(),
            selection_start: 7,
            selection_end: 4,
        };
        let preview = Draft {
            text: "🎙️ Android text".into(),
            selection_start: 11,
            selection_end: 11,
        };
        client
            .save_project_draft(machine.clone(), project.clone(), preview.clone())
            .unwrap();
        let metadata = Path::new(&capture.path).with_file_name("recording.json");
        let mut saved: serde_json::Value =
            serde_json::from_slice(&fs::read(&metadata).unwrap()).unwrap();
        saved["local_transcript"] = "Android".into();
        saved["preview_base"] = serde_json::to_value(draft).unwrap();
        drafts::write(&metadata, &saved).unwrap();
        drop(client);

        let client = MobileClient::open(directory.path().display().to_string()).unwrap();
        assert!(
            !client
                .project_voice_saved(machine.clone(), project.clone())
                .await
                .unwrap()
        );
        let saved = client
            .project_draft(machine.clone(), project.clone())
            .unwrap();
        assert_eq!(saved.text, preview.text);
        let link = Arc::new(Client::connect_direct(phone, &peer).await.unwrap());
        client.clients.lock().await.insert(owner, link);
        let mut edited = saved.clone();
        edited.text.push('!');
        assert!(
            client
                .dictate_project(machine.clone(), machine.clone(), project.clone(), edited)
                .await
                .unwrap()
                .is_none()
        );
        let corrected = client
            .dictate_project(machine.clone(), machine.clone(), project.clone(), saved)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(corrected.text, "🎙️ Hex text");
        assert!(!client.project_voice_saved(machine, project).await.unwrap());
        server.abort();
    });
}

#[test]
fn offline_project_outbox_survives_restart_and_moves_followups_through_draft_promotion() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let host = DeviceKey::generate();
        let owner = host.public();
        let machine = owner.to_string();
        let phone = DeviceKey::generate();
        let phone_id = phone.public();
        let project_id = sessions::ProjectId([4; 16]);
        let summary = sessions::Session {
            sidebar: None,
            id: -12,
            title: "Test draft".into(),
            project: "Test project".into(),
            backend: "test".into(),
            preview: String::new(),
            draft: true,
            project_uid: None,
            running: false,
            status: None,
            updated_ms: None,
        };
        let (ready, address) = tokio::sync::oneshot::channel();
        let observed = Arc::new(Mutex::new(Vec::new()));
        let server = tokio::spawn(sessions::serve(
            host,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |bound| { let _ = ready.send(bound); },
            move |peer| peer == phone_id,
            {
                let observed = observed.clone();
                move |_, request| {
                    let summary = summary.clone();
                    let observed = observed.clone();
                    async move {
                        match request {
                            HostRequest::SetupChat { project, setup: sessions::ChatSetup::Harnesses } => {
                                assert_eq!(project, project_id);
                                sessions::Response::Harnesses { choices: vec![sessions::HarnessChoice {
                                    backend: "test".into(), profile: None, label: "Test".into(),
                                }], preferred: Some(0) }
                            }
                            HostRequest::SetupChat { setup: sessions::ChatSetup::Models { backend, .. }, .. } => {
                                assert_eq!(backend, "test");
                                sessions::Response::ChatModels(sessions::Controls {
                                    models: vec![sessions::ModelChoice {
                                        provider: "test".into(), id: "default".into(),
                                        name: "Default".into(), efforts: vec![None],
                                    }],
                                    selected: Some(("test".into(), "default".into())),
                                    ..Default::default()
                                })
                            }
                            HostRequest::SetupChat { setup: sessions::ChatSetup::Launch { model, .. }, .. } => match model.as_str() {
                                "default" => sessions::Response::Rejected("Choose an available model.".into()),
                                "replacement" => sessions::Response::SessionInfo { session: summary, controls: Default::default() },
                                _ => panic!("unexpected model"),
                            },
                            HostRequest::StartChat { from, text, id } => {
                                assert_eq!(from, -12);
                                observed.lock().unwrap().push((text, sessions::submission_key(id)));
                                sessions::Response::ChatStarted { session: sessions::Session { id: 12, draft: false, ..summary } }
                            }
                            HostRequest::Prompt { session, text, id, .. } => {
                                assert_eq!(session, 12);
                                observed.lock().unwrap().push((text, sessions::submission_key(id)));
                                sessions::Response::Submitted
                            }
                            _ => panic!("unexpected request"),
                        }
                    }
                }
            },
        ));
        let peer = Peer::new(owner, address.await.unwrap()).unwrap();
        drafts::write(
            &directory.path().join("compose-machines.json"),
            &[ConfirmedPeer::from_peer(&peer)],
        ).unwrap();
        let open = || MobileClient::open(directory.path().display().to_string()).unwrap();
        let project = Project {
            id: project_id.0.to_vec(),
            name: "Test project".into(),
            locations: Some(ProjectLocations {
                uid: vec![5; 16], new_directory: false, revision: 1, directories: Vec::new(),
            }),
            legacy: false,
            recent_session: None,
            updated_ms: None,
        };
        let draft = |text: &str| Draft { text: text.into(), selection_start: 0, selection_end: 0 };
        let client = open();
        client.set_lan_network(LanNetwork { generation: 1, routes: vec![] }).await;
        let parked = client.open_project_tab(machine.clone(), project.clone(), None).await.unwrap()
            .project_tabs.pop().unwrap();
        let sending = client.open_project_tab(machine.clone(), project, None).await.unwrap()
            .project_tabs.pop().unwrap();
        let first = client.queue_project_chat(sending.id.clone(), None, draft("First")).await.unwrap();
        let second = client.stage_message(machine.clone(), first.session, draft("Second"), false).await.unwrap();
        let unfinished = client.begin_voice(machine.clone(), first.session, false).await.unwrap();
        fs::write(&unfinished.path, [1, 2]).unwrap();
        let waiting = client.waiting_project_launches().unwrap().pop().unwrap();
        assert!(client.waiting_messages().unwrap().is_empty());
        assert!(matches!(client.resume_project_launch(waiting).await.unwrap(), ProjectLaunchDelivery::Waiting));
        drop(client);

        let client = open();
        assert_eq!(client.appearance().unwrap().session, Some(first.session));
        let waiting = client.waiting_project_launches().unwrap().pop().unwrap();
        let link = Arc::new(Client::connect_direct(phone, &peer).await.unwrap());
        client.clients.lock().await.insert(owner, link.clone());
        assert!(matches!(client.resume_project_launch(waiting).await.unwrap(), ProjectLaunchDelivery::Changed));
        let recovery = client.pending_project_launch(
            machine.clone(), sending.launch_buffer, sending.draft_buffer, false,
        ).unwrap().unwrap();
        assert!(recovery.can_reconfigure);
        let mut options = recovery.options.unwrap();
        options.model = "replacement".into();
        client.reconfigure_project_launch(sending.id, options).await.unwrap();
        let pending = client.pending_messages(machine.clone(), first.session).unwrap();
        assert!(pending[0].waiting_for_connection);
        assert!(!pending[0].failed);
        assert_eq!(pending.iter().map(|message| message.key.as_str()).collect::<Vec<_>>(),
            [first.message.as_str(), second.as_str()]);
        drop(client);

        let client = open();
        client.clients.lock().await.insert(owner, link);
        let waiting = client.waiting_project_launches().unwrap().pop().unwrap();
        assert!(matches!(client.resume_project_launch(waiting).await.unwrap(),
            ProjectLaunchDelivery::Started { start } if start.chat.id == -12));
        let waiting = client.waiting_messages().unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].key, first.message);
        assert!(matches!(client.resume_waiting_message(waiting.into_iter().next().unwrap()).await.unwrap(),
            Some(SendResult::Started { chat }) if chat.id == 12));
        assert!(client.has_unqueued_voice(machine.clone(), 12).await.unwrap());
        assert_eq!(fs::read(&unfinished.path).unwrap(), [1, 2]);
        client.discard_voice(machine, 12).await.unwrap();
        assert!(!Path::new(&unfinished.path).exists());
        let next = client.waiting_messages().unwrap().pop().unwrap();
        assert_eq!(next.key, second);
        assert!(matches!(client.resume_waiting_message(next).await.unwrap(), Some(SendResult::Submitted { .. })));
        assert_eq!(*observed.lock().unwrap(), vec![("First".into(), first.message), ("Second".into(), second)]);
        assert_eq!(client.appearance().unwrap().session, Some(12));
        assert_eq!(client.appearance().unwrap().project_tabs[0].id, parked.id);
        server.abort();
    });
}

#[tokio::test]
async fn broken_outbox_file_can_be_dismissed_without_blocking_healthy_messages() {
    let directory = tempfile::tempdir().unwrap();
    let owner = DeviceKey::generate().public();
    let machine = owner.to_string();
    drafts::write(
        &directory.path().join("compose-machines.json"),
        &[serde_json::json!({"peer_id": machine, "addresses": ["192.168.10.2"]})],
    )
    .unwrap();
    let client = MobileClient::open(directory.path().display().to_string()).unwrap();
    let draft = Draft {
        text: "Send me".into(),
        selection_start: 0,
        selection_end: 0,
    };
    client
        .stage_message(machine.clone(), 9, draft.clone(), false)
        .await
        .unwrap();
    let healthy = client
        .stage_message(machine.clone(), 10, draft, false)
        .await
        .unwrap();
    let path = client.pending_paths(owner, 9).unwrap().pop().unwrap();
    fs::write(&path, b"{").unwrap();
    let jpeg = vec![0xff, 0xd8, 0xff, 0xd9];
    client
        .change_attachment(machine.clone(), 9, photo(jpeg.clone()))
        .unwrap();
    let move_path = client.voice_attachment_move_path(owner, 9);
    drafts::write(&move_path, path.file_name().unwrap().to_str().unwrap()).unwrap();
    let failed = client.pending_messages(machine.clone(), 9).unwrap();
    assert_eq!(failed.len(), 1);
    assert!(failed[0].failed && !failed[0].can_retry);
    assert_eq!(client.waiting_messages().unwrap()[0].key, healthy);
    assert!(client.draft(machine.clone(), 9).is_ok());
    assert_eq!(
        client
            .attachment(machine.clone(), 9)
            .expect("read attachment")
            .expect("image draft")
            .image,
        Some(jpeg)
    );
    assert!(!move_path.exists());
    client
        .discard_pending(machine.clone(), 9, failed[0].key.clone())
        .await
        .unwrap();
    assert!(!path.exists());
    assert!(client.pending_messages(machine, 9).unwrap().is_empty());
}

#[test]
fn suspended_dictation_does_not_block_unrelated_project_drafts() {
    let directory = tempfile::tempdir().unwrap();
    let owner = DeviceKey::generate().public();
    let machine = owner.to_string();
    drafts::write(
        &directory.path().join("compose-machines.json"),
        &[serde_json::json!({"peer_id": machine, "addresses": ["192.168.10.2"]})],
    )
    .unwrap();
    let client = MobileClient::open(directory.path().display().to_string()).unwrap();
    farcaster_pairing::runtime().unwrap().block_on(async {
        let project = |id| Project {
            id: vec![id; 16],
            name: format!("Project {id}"),
            locations: None,
            legacy: false,
            recent_session: None,
            updated_ms: None,
        };
        let first = client
            .open_project_tab(machine.clone(), project(1), None)
            .await
            .unwrap()
            .project_tabs
            .pop()
            .unwrap();
        let other = client
            .open_project_tab(machine.clone(), project(2), None)
            .await
            .unwrap()
            .project_tabs
            .pop()
            .unwrap();
        let voice = client
            .begin_project_voice(machine.clone(), first.draft_buffer.clone())
            .await
            .unwrap();
        fs::write(voice.path, [1, 2]).unwrap();
        let draft = Draft {
            text: String::new(),
            selection_start: 0,
            selection_end: 0,
        };
        let mut dictation = Box::pin(client.dictate_project(
            machine.clone(),
            machine.clone(),
            first.draft_buffer,
            draft,
        ));
        poll_fn(|cx| {
            assert!(dictation.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        tokio::time::timeout(Duration::from_secs(1), async {
            client
                .open_project_tab(machine, project(2), Some(other.id.clone()))
                .await
                .unwrap();
            client.discard_project_tab(other.id).await.unwrap();
        })
        .await
        .unwrap();
    });
}

#[tokio::test]
async fn retry_requested_offline_stays_in_the_outbox_across_restart() {
    let directory = tempfile::tempdir().unwrap();
    let owner = DeviceKey::generate().public();
    let machine = owner.to_string();
    drafts::write(
        &directory.path().join("compose-machines.json"),
        &[serde_json::json!({"peer_id": machine, "addresses": ["192.168.10.2"]})],
    )
    .unwrap();
    let open = || MobileClient::open(directory.path().display().to_string()).unwrap();
    let client = open();
    let path = client.pending_path(owner, 9);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    drafts::write(
        &path,
        &serde_json::json!({
            "id": vec![1u8; 16], "text": "Failed to send",
            "steer": false, "waiting_for_connection": false, "failed": true,
        }),
    )
    .unwrap();
    client
        .set_lan_network(LanNetwork {
            generation: 1,
            routes: vec![],
        })
        .await;
    let key = sessions::submission_key([1; 16]);
    client.request_retry(machine, 9, key.clone()).await.unwrap();
    let waiting = client.waiting_messages().unwrap().pop().unwrap();
    assert!(matches!(
        client.resume_waiting_message(waiting).await.unwrap(),
        Some(SendResult::WaitingForConnection)
    ));
    drop(client);
    assert_eq!(open().waiting_messages().unwrap()[0].key, key);
}

#[test]
fn attachment_delivery_survives_reopen_and_resets_on_replacement()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let machine = DeviceKey::generate().public().to_string();
    drafts::write(
        &directory.path().join("compose-machines.json"),
        &[serde_json::json!({"peer_id": machine, "addresses": ["192.168.10.2"]})],
    )?;
    let open = || MobileClient::open(directory.path().display().to_string());
    let project = vec![3; 16];
    let jpeg = vec![0xff, 0xd8, 0xff, 0xd9];
    let client = open()?;
    let change = |change| client.change_attachment(machine.clone(), 9, change);
    let change_project =
        |change| client.change_project_attachment(machine.clone(), project.clone(), change);
    let text = AttachmentChange::Replace {
        name: "a.txt".into(),
        data: b"text".to_vec(),
        image: false,
    };
    assert_eq!(
        change(photo(jpeg.clone()))?.expect("image").inline,
        Some(false)
    );
    assert_eq!(change_project(text)?.expect("text").inline, Some(false));
    change(AttachmentChange::ToggleInline)?;
    change_project(AttachmentChange::ToggleInline)?;
    drop(client);

    let client = open()?;
    let image = client
        .attachment(machine.clone(), 9)?
        .expect("restored image");
    assert_eq!(image.inline, Some(true));
    assert_eq!(image.image, Some(jpeg));
    let text = client
        .project_attachment(machine.clone(), project)?
        .expect("restored text");
    assert_eq!(text.inline, Some(true));
    let binary = AttachmentChange::Replace {
        name: "data.bin".into(),
        data: vec![0, 255],
        image: false,
    };
    let change = |change| client.change_attachment(machine.clone(), 9, change);
    assert_eq!(change(binary)?.expect("binary").inline, None);
    assert!(change(AttachmentChange::ToggleInline).is_err());
    assert!(change(AttachmentChange::Remove)?.is_none());
    Ok(())
}
