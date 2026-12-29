use std::net::{Ipv4Addr, SocketAddrV4};
use std::{
    future::{Future, poll_fn},
    task::Poll,
    time::Duration,
};

use farcaster_pairing::{DeviceKey, Peer, RelayUrl, sessions::Request as HostRequest};

use super::*;

#[test]
fn only_typed_protocol_errors_prompt_for_updates() {
    for update in [
        sessions::Update::Server,
        sessions::Update::Client,
        sessions::Update::ServerForFeature,
        sessions::Update::ClientForFeature,
    ] {
        assert!(matches!(
            MobileError::from(Error::Incompatible(update)),
            MobileError::UpdateRequired { reason } if reason == update.to_string()
        ));
    }
    for error in [
        Error::Timeout,
        Error::Connection,
        Error::Denied,
        Error::Protocol,
    ] {
        assert!(!matches!(
            MobileError::from(error),
            MobileError::UpdateRequired { .. }
        ));
    }
    for reason in [
        sessions::Update::Server.to_string(),
        Rejection::SessionMissing.to_string(),
        "Invalid request.".into(),
    ] {
        assert!(matches!(
            MobileError::from_response(Response::Rejected(Rejection::Message(reason))),
            MobileError::Failed { .. }
        ));
    }
    assert!(matches!(
        MobileError::from_response(Response::Rejected(Rejection::SessionMissing)),
        MobileError::SessionMissing
    ));
}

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

#[tokio::test]
async fn imports_pairings_and_preferences_once_without_replaying_messages() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let owner = DeviceKey::generate().public();
    let path = root.join("replay.json");
    let checkpoint = serde_json::to_vec(&serde_json::json!({
        "authenticated_peer": {"peer_id":owner.to_string(), "addresses":["192.168.10.2"]},
        "remote_session_id": 9,
        "draft": "Saved on the old app",
        "draft_attachment": "invalid base64",
        "pending_prompts": [{"session": 9, "id": vec![0;16], "text":"do not send"}],
    }))
    .unwrap();
    fs::write(&path, &checkpoint).unwrap();
    fs::write(
        root.join("compose-settings.json"),
        br#"{"device_name":"Phone","theme":"dark","project_tabs":[{}]}"#,
    )
    .unwrap();
    let mobile = open_client(&directory);
    assert_eq!(mobile.machines().unwrap()[0].id, owner.to_string());
    assert_eq!(mobile.appearance().unwrap().device_name, "Phone");
    assert!(mobile.appearance().unwrap().project_tabs.is_empty());
    assert!(mobile.draft(owner.to_string(), 9).unwrap().text.is_empty());
    assert!(mobile.waiting_messages().unwrap().is_empty());
    assert!(
        mobile
            .pending_messages(owner.to_string(), 9)
            .unwrap()
            .is_empty()
    );
    assert_eq!(fs::read(&path).unwrap(), checkpoint);
    mobile.forget_machine(owner.to_string()).await.unwrap();
    drop(mobile);
    assert!(open_client(&directory).machines().unwrap().is_empty());
}

fn open_client(directory: &tempfile::TempDir) -> MobileClient {
    MobileClient::open(directory.path().display().to_string()).unwrap()
}

fn save_machines(root: &Path, ids: &[DeviceId]) {
    let peers: Vec<_> = ids
        .iter()
        .map(|&id| {
            let peer = Peer::new(id, "192.168.10.2:7434".parse().unwrap()).unwrap();
            ConfirmedPeer::from_peer(&peer)
        })
        .collect();
    storage::write(&root.join("compose-machines.cbor"), &peers).unwrap();
}

fn offline_machine(root: &Path) -> DeviceId {
    let owner = DeviceKey::generate().public();
    save_machines(root, &[owner]);
    owner
}

fn project(id: u8, uid: u8) -> Project {
    Project {
        id: vec![id; 16],
        name: format!("Project {id}"),
        locations: ProjectLocations {
            uid: vec![uid; 16],
            new_directory: false,
            revision: 1,
            directories: Vec::new(),
        },
        updated_ms: None,
    }
}

fn launch_options(uid: u8) -> LaunchOptions {
    LaunchOptions {
        project_uid: vec![uid; 16],
        mode_revision: 1,
        new_directory: false,
        directory: None,
        backend: String::new(),
        profile: None,
        provider: String::new(),
        model: String::new(),
        effort: None,
    }
}

fn write_previous(path: &Path, value: &serde_json::Value) -> io::Result<()> {
    fs::write(path, serde_json::to_vec(value)?)
}

fn paired_relay_devices(path: &Path) -> (RelayUrl, DeviceKey, DeviceKey) {
    let url = parse_relay_url(&std::env::var("FARCASTER_TEST_RELAY_URL").unwrap())
        .unwrap()
        .unwrap();
    let phone = load_or_create_identity(&path.join("pairing.key")).unwrap();
    let desktop = DeviceKey::generate();
    save_machines(path, &[desktop.public()]);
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
    let appearance = Appearance {
        relay_url: Some(url.as_str().trim_end_matches('/').to_owned()),
        ..Default::default()
    };
    storage::write(&path.join("compose-settings.cbor"), &appearance).unwrap();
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
                |_, _| {},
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
        |_, _| {},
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
                |_, _| {},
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
    let owner = DeviceKey::generate().public();
    let other = DeviceKey::generate().public();
    save_machines(directory.path(), &[owner, other]);
    let machine = owner.to_string();
    let other_machine = other.to_string();
    let client = open_client(&directory);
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
        .save_project_draft(machine.clone(), first.id.clone(), saved)
        .unwrap();
    client
        .change_project_attachment(
            machine.clone(),
            first.id.clone(),
            AttachmentChange::Replace {
                name: "note.txt".into(),
                data: b"draft attachment".to_vec(),
                image: false,
            },
        )
        .unwrap();
    client.select_chat(Some(machine.clone()), Some(9)).unwrap();
    drop(client);

    let client = open_client(&directory);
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
    assert_eq!(
        client
            .project_draft(machine.clone(), second.id.clone())
            .unwrap()
            .text,
        ""
    );
    client
        .open_project_tab(other_machine.clone(), project(3, 4), Some(first.id.clone()))
        .await
        .unwrap();
    drop(client);

    let client = open_client(&directory);
    let state = client.appearance().unwrap();
    assert_eq!(state.machine.as_deref(), Some(other_machine.as_str()));
    assert_eq!(state.session, None);
    assert_eq!(state.active_project_tab.as_ref(), Some(&first.id));
    assert_eq!(state.project_tabs.len(), 2);
    assert_eq!(state.project_tabs[0].id, second.id);
    let active = state.project_tabs.last().unwrap();
    assert_eq!(active.machine, other_machine);
    assert_eq!(active.draft_machine, machine);
    assert_eq!(active.id, first.id.clone());
    assert_eq!(
        client
            .project_attachment(active.draft_machine.clone(), active.id.clone())
            .unwrap()
            .as_ref()
            .map(|file| file.name.as_str()),
        Some("note.txt"),
    );
    let state = client
        .open_project_tab(machine.clone(), project(1, 4), Some(first.id.clone()))
        .await
        .unwrap();
    assert_eq!(state.project_tabs.last().unwrap().id, first.id);
    assert_eq!(
        client
            .project_draft(machine.clone(), first.id.clone())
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
    assert!(
        open_client(&directory)
            .appearance()
            .unwrap()
            .project_tabs
            .is_empty()
    );
}

#[tokio::test]
async fn incomplete_project_setup_stays_editable_and_repeated_staging_keeps_one_body() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let owner = DeviceKey::generate().public();
    let machine = owner.to_string();
    let other = DeviceKey::generate().public();
    save_machines(root, &[owner, other]);
    let client = open_client(&directory);
    let project = project(4, 5);
    let tab = client
        .open_project_tab(machine.clone(), project.clone(), None)
        .await
        .unwrap()
        .project_tabs
        .pop()
        .unwrap();
    let draft = || Draft {
        text: "First".into(),
        ..Draft::default()
    };
    client
        .save_project_draft(machine.clone(), tab.id.clone(), draft())
        .unwrap();
    client
        .change_project_attachment(
            machine.clone(),
            tab.id.clone(),
            AttachmentChange::Replace {
                name: "attachment".into(),
                data: vec![12; 256 * 1024],
                image: false,
            },
        )
        .unwrap();
    assert!(
        client
            .queue_project_chat(tab.id.clone(), launch_options(6), draft())
            .await
            .is_err()
    );
    let settings_path = root.join("compose-settings.cbor");
    let settings = fs::read(&settings_path).unwrap();
    let first = client
        .queue_project_chat(tab.id.clone(), launch_options(5), draft())
        .await
        .unwrap();
    assert!(
        client
            .open_project_tab(other.to_string(), project, Some(tab.id.clone()))
            .await
            .is_err()
    );
    let setup = root
        .join("project-outbox")
        .join(&machine)
        .join(format!("{}.cbor", first.session));
    assert!(
        fs::metadata(&setup).unwrap().len() < 256 * 1024,
        "setup must not duplicate the attachment"
    );
    // Recreate a stop after saving setup, before publishing the entry and selection.
    let path = client
        .pending_paths(owner, first.session)
        .unwrap()
        .pop()
        .unwrap();
    drop(client);
    fs::write(settings_path, settings).unwrap();
    fs::remove_file(path).unwrap();

    let client = open_client(&directory);
    assert!(client.waiting_project_launches().unwrap().is_empty());
    assert_eq!(client.appearance().unwrap().session, None);
    assert_eq!(
        client
            .project_draft(machine.clone(), tab.id.clone())
            .unwrap()
            .text,
        "First"
    );
    for _ in 0..2 {
        let queued = client
            .queue_project_chat(tab.id.clone(), launch_options(5), draft())
            .await
            .unwrap();
        assert_eq!(queued.message, first.message);
        assert_eq!(queued.session, first.session);
    }
    assert!(client.waiting_messages().unwrap().is_empty());
    assert_eq!(client.waiting_project_launches().unwrap().len(), 1);
    assert_eq!(client.pending_paths(owner, first.session).unwrap().len(), 1);
    client.discard_project_tab(tab.id.clone()).await.unwrap();
    assert!(!setup.exists());
    assert!(
        client
            .pending_paths(owner, first.session)
            .unwrap()
            .is_empty()
    );
    assert!(
        client
            .project_attachment(machine.clone(), tab.id.clone())
            .unwrap()
            .is_none()
    );
    assert!(
        client
            .project_draft(machine, tab.id)
            .unwrap()
            .text
            .is_empty()
    );
}

#[test]
fn upgrades_saved_machine_routes_to_current_addresses() {
    let directory = tempfile::tempdir().unwrap();
    let id = DeviceKey::generate().public().to_string();
    let path = directory.path().join("compose-machines.json");
    write_previous(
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
        let client = open_client(&directory);
        let machines = client.machines().unwrap();
        assert_eq!(machines.len(), 1);
        assert_eq!(machines[0].id, id);
        assert_eq!(machines[0].label, "My Mac");
    }
    let saved: Vec<ConfirmedPeer> = storage::read(&path.with_extension("cbor"))
        .unwrap()
        .unwrap();
    assert_eq!(
        saved[0].addresses,
        expected.map(|ip| ip.parse::<Ipv4Addr>().unwrap())
    );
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
    write_previous(
        &path,
        &serde_json::json!([{
            "peer_id": id, "alias": "My Mac",
            "addresses": ["192.168.1.166", "127.0.0.1"],
            "disabled_addresses": ["127.0.0.1"]
        }]),
    )
    .unwrap();
    let client = MobileClient::open(location.clone()).unwrap();
    let saved: Vec<ConfirmedPeer> = storage::read(&path.with_extension("cbor"))
        .unwrap()
        .unwrap();
    assert!(saved[0].disabled_addresses.is_empty());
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

struct Desktop {
    phone: DeviceKey,
    peer: Peer,
    server: tokio::task::JoinHandle<Result<(), Error>>,
}

impl Desktop {
    async fn serve<F>(
        root: &Path,
        handle: impl Fn(HostRequest) -> F + Clone + Send + 'static,
    ) -> Self
    where
        F: Future<Output = sessions::Response> + Send + 'static,
    {
        let phone = load_or_create_identity(&root.join("pairing.key")).unwrap();
        let device = phone.public();
        let host = DeviceKey::generate();
        let id = host.public();
        let (ready, address) = tokio::sync::oneshot::channel();
        let server = tokio::spawn(sessions::serve(
            host,
            SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
            move |bound| {
                let _ = ready.send(bound);
            },
            move |peer| peer == device,
            |_, _| {},
            move |_, request| handle(request),
        ));
        let peer = Peer::new(id, address.await.unwrap()).unwrap();
        storage::write(
            &root.join("compose-machines.cbor"),
            &[ConfirmedPeer::from_peer(&peer)],
        )
        .unwrap();
        Self {
            phone,
            peer,
            server,
        }
    }

    async fn connect(&self, mobile: &MobileClient) -> Arc<Client> {
        let link = Arc::new(
            Client::connect_direct(self.phone.clone(), &self.peer)
                .await
                .unwrap(),
        );
        mobile
            .clients
            .lock()
            .await
            .insert(self.peer.id(), link.clone());
        link
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[tokio::test]
async fn history_uses_the_resident_row_and_reloads_an_unusable_edit_once() {
    let directory = tempfile::tempdir().unwrap();
    let cache = Arc::new(sessions::TranscriptCache::default());
    let queries = Arc::new(Mutex::new(Vec::new()));
    let seen = queries.clone();
    let desktop = Desktop::serve(directory.path(), move |request| {
        let cache = cache.clone();
        let seen = seen.clone();
        async move {
            let HostRequest::Transcript { session, query } = request else {
                panic!("expected history")
            };
            let mut seen = seen.lock().unwrap();
            let edit_last = matches!(
                query,
                sessions::TranscriptQuery::Refresh {
                    edit_last: true,
                    ..
                }
            );
            seen.push((
                matches!(query, sessions::TranscriptQuery::Refresh { .. }),
                edit_last,
            ));
            let text = match seen.len() {
                1 => "hello",
                2 => "hello world",
                _ => "hello world!",
            };
            let mut state = farcaster_conversation::ConversationState::default();
            state.push_extension_notice(text.into());
            let page = sessions::Transcript {
                first: 0,
                total: 1,
                rows: vec![state.items[0].clone()],
                question: None,
                context_percent: None,
                running: false,
                status: None,
                steering: 0,
                queued: 0,
            };
            let response = cache.respond(session, page, query).unwrap();
            assert_eq!(
                matches!(response, sessions::Response::TranscriptDelta(_)),
                edit_last
            );
            response
        }
    })
    .await;
    let owner = desktop.peer.id();
    let mobile = open_client(&directory);
    let link = desktop.connect(&mobile).await;
    let read = |revision| mobile.history(owner.to_string(), 9, None, revision);
    let HistoryUpdate::Page { page } = read(None).await.unwrap() else {
        panic!("initial history")
    };
    let HistoryUpdate::Page { page } = read(page.revision).await.unwrap() else {
        panic!("stream edit")
    };
    assert_eq!(page.rows[0].text, "hello world");
    let mut cached = mobile
        .cached_history(owner.to_string(), 9)
        .unwrap()
        .unwrap();
    assert_eq!(cached.rows, page.rows);
    cached.rows[0].text = "wrong world".into();
    let session = MachineSessionId::new(owner, 9);
    let Ok(TranscriptRead::Page(_, fresh)) =
        remote::read(&link, session, None, page.revision, cached.rows.first()).await
    else {
        panic!("full read after invalid edit")
    };
    assert_eq!(fresh.rows[0].text, "hello world!");
    assert_eq!(
        *queries.lock().unwrap(),
        [(false, false), (true, true), (true, true), (false, false)]
    );
}

#[test]
fn paired_skills_follow_the_checkout_profile_and_session() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    farcaster_pairing::runtime()?.block_on(async {
        let desktop = Desktop::serve(directory.path(), |request| async move {
            let name = match request {
                HostRequest::SetupChat {
                    project,
                    setup:
                        sessions::ChatSetup::Skills {
                            directory,
                            backend,
                            profile,
                        },
                } => {
                    assert_eq!(project, sessions::ProjectId([4; 16]));
                    assert_eq!(directory, Some(sessions::ProjectId([8; 16])));
                    assert_eq!(backend, "codex-cli");
                    assert_eq!(profile.as_deref(), Some("work"));
                    "review"
                }
                HostRequest::Skills { session: 9 } => "commit",
                _ => panic!("unexpected skill request"),
            };
            sessions::Response::Skills(vec![sessions::SkillChoice {
                alias: Some(name.into()),
                command: format!("skill:{name}"),
                description: None,
            }])
        })
        .await;
        let client = open_client(&directory);
        desktop.connect(&client).await;
        let machine = desktop.peer.id().to_string();
        let harness = Harness {
            backend: "codex-cli".into(),
            profile: Some("work".into()),
            label: "Work".into(),
        };
        let project = client
            .project_skills(machine.clone(), vec![4; 16], Some(vec![8; 16]), harness)
            .await?;
        assert_eq!(project[0].command, "skill:review");
        let session = client.chat_skills(machine, 9).await?;
        assert_eq!(session[0].alias.as_deref(), Some("commit"));
        Ok(())
    })
}

#[test]
fn paired_catalog_history_and_retry_keep_the_original_submission_id() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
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
        let phone = load_or_create_identity(&directory.path().join("pairing.key")).unwrap().public();
        let other = DeviceKey::generate().public();
        let desktop = Desktop::serve(directory.path(), move |request| {
                let requests = requests.clone();
                let received = host_received.clone();
                let release_receipt = host_release.clone();
                let catalog_entered = host_catalog_entered.clone();
                let catalog_release = host_catalog_release.clone();
                async move {
                    match request {
                        HostRequest::Checkout { session: 9, query: sessions::CheckoutQuery::Count } => sessions::Response::CheckoutCount(125),
                        HostRequest::Checkout { session: 10, query: sessions::CheckoutQuery::Count } => sessions::Response::CheckoutCount(81),
                        HostRequest::ReadDraft { session: 9, .. } =>
                            sessions::Response::ComposerDraft(sessions::DraftEdit {
                                revision: "base".into(), text: "host draft".into(),
                            }),
                        HostRequest::WriteDraft { session: 9, change } =>
                            sessions::Response::ComposerDraft(change),
                        HostRequest::Catalog { query, .. } => {
                            if query == "hold catalog" {
                                catalog_entered.notify_one();
                                catalog_release.notified().await;
                            }
                            sessions::Response::Catalog {
                                counts: Default::default(),
                                sessions: vec![],
                                machine_name: "Test desk".into(),
                            }
                        }
                        HostRequest::Transcript {
                            session: 9,
                            query: sessions::TranscriptQuery::Latest,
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
                            for sender in [phone, other] {
                                let client = format!("{}{}", sessions::submission_key([7; 16]), sessions::submission_scope(sender, 9));
                                conversation.reduce(&serde_json::json!({
                                    "type":"message_end", "message":{"role":"user","content":"Hi","submissionId":client}
                                }));
                            }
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
                        HostRequest::Submit { target:sessions::SubmitTarget::Session(9),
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
                                    sessions::Rejection::TimedOut,
                                )
                            } else {
                                sessions::Response::Submitted
                            }
                        }
                        _ => panic!("unexpected request"),
                    }
                }
            },
        ).await;
        let host_id = desktop.peer.id();
        let client = open_client(&directory);
        let link = desktop.connect(&client).await;
        let machine = host_id.to_string();

        assert_eq!(client.checkout_file_count(machine.clone(), 9).await.unwrap(), 125);
        assert_eq!(client.checkout_file_count(machine.clone(), 10).await.unwrap(), 81);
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
        let key = sessions::submission_key([7; 16]);
        assert_eq!(page.rows[5].submission_id.as_ref(), Some(&key));
        assert_ne!(page.rows[6].submission_id.as_ref(), Some(&key));
        assert!(transcript_contains(&link, MachineSessionId::new(host_id, 9), [7; 16]).await);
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

        let client = open_client(&directory);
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
        let client = open_client(&directory);
        client.clients.lock().await.insert(host_id, link.clone());
        let retry = client.waiting_messages().unwrap().pop().unwrap();
        assert_eq!(retry.key, key);
        assert!(matches!(client.resume_waiting_message(retry).await.unwrap(),
            Some(SendResult::Submitted)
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
    });
}

#[tokio::test]
async fn interrupted_and_failed_sends_keep_their_id_across_an_offline_retry() {
    for state in [
        PendingState::Sending,
        PendingState::Failed {
            reason: "offline".into(),
            retry: false,
        },
    ] {
        let directory = tempfile::tempdir().unwrap();
        let owner = offline_machine(directory.path());
        let machine = owner.to_string();
        let client = open_client(&directory);
        let key = client
            .stage_message(
                machine.clone(),
                9,
                Draft {
                    text: "Once".into(),
                    ..Draft::default()
                },
                false,
            )
            .await
            .unwrap();
        let (path, mut pending) = client.pending_send(owner, 9).unwrap().unwrap();
        pending.state = state;
        storage::write(&path, &pending).unwrap();
        drop(client);

        let client = open_client(&directory);
        assert!(client.waiting_messages().unwrap().is_empty());
        let messages = client.pending_messages(machine.clone(), 9).unwrap();
        assert_eq!(messages.len(), 1);
        assert!(messages[0].can_retry);
        assert!(!messages[0].waiting_for_connection);
        client
            .set_lan_network(LanNetwork {
                generation: 1,
                routes: vec![],
            })
            .await;
        client.request_retry(machine, 9, key.clone()).await.unwrap();
        let waiting = client.waiting_messages().unwrap().pop().unwrap();
        assert!(matches!(
            client.resume_waiting_message(waiting).await.unwrap(),
            Some(SendResult::WaitingForConnection)
        ));
        drop(client);
        let waiting = open_client(&directory).waiting_messages().unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(waiting[0].key, key);
    }
}

#[test]
fn transcript_confirms_only_the_matching_send_and_keeps_a_new_draft() {
    let directory = tempfile::tempdir().unwrap();
    let owner = offline_machine(directory.path());
    let machine = owner.to_string();
    let client = open_client(&directory);
    let path = client
        .next_pending_path(owner, 9, &sessions::submission_key([4; 16]))
        .unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let original = PendingSend {
        id: [4; 16],
        text: "Earlier prompt".into(),
        steer: false,
        attachment: None,
        composer_attachment: None,
        voice_source: None,
        state: PendingState::Sending,
    };
    storage::write(&path, &original).unwrap();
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
    assert!(receipt.is_empty());
    assert!(!path.exists());
    assert_eq!(client.draft(machine, 9).unwrap().text, "New draft");
}

#[test]
fn identical_staged_messages_reconcile_and_dismiss_by_id() {
    let directory = tempfile::tempdir().unwrap();
    let owner = offline_machine(directory.path());
    let machine = owner.to_string();
    let client = open_client(&directory);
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

    let client = open_client(&directory);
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
    assert_eq!(receipt[0].key, first);
    futures_lite::future::block_on(client.discard_pending(machine.clone(), 9, second)).unwrap();
    assert_eq!(
        client.pending_messages(machine.clone(), 9).unwrap()[0].key,
        first
    );
    assert_eq!(client.draft(machine, 9).unwrap().text, "next draft");
}

#[test]
fn dismiss_pending_voice_interrupts_a_stalled_connection_and_releases_the_mic() {
    let directory = tempfile::tempdir().unwrap();
    let owner = offline_machine(directory.path());
    let machine = owner.to_string();
    let client = open_client(&directory);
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
    let owner = offline_machine(directory.path());
    let machine = owner.to_string();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let client = open_client(&directory);
        let first = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&first.path, [1, 2]).unwrap();
        let staged = client.stage_voice(machine.clone(), 9).await.unwrap();
        assert!(!client.has_unqueued_voice(machine.clone(), 9).await.unwrap());

        let second = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&second.path, [3, 4]).unwrap();
        assert_eq!(fs::read(&first.path).unwrap(), [1, 2]);
        assert!(client.has_unqueued_voice(machine.clone(), 9).await.unwrap());
        assert!(client.begin_voice(machine.clone(), 9, false).await.is_err());
        drop(client);

        let client = open_client(&directory);
        assert!(client.has_unqueued_voice(machine.clone(), 9).await.unwrap());
        client.stage_voice(machine.clone(), 9).await.unwrap();
        assert!(!client.has_unqueued_voice(machine.clone(), 9).await.unwrap());
        let pending = client.pending_messages(machine.clone(), 9).unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0].key, staged.key);
        assert_eq!(pending[0].text, "Voice message");
        assert_eq!(pending[1].text, "Voice message");

        let third = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&third.path, [5, 6]).unwrap();
        assert_ne!(second.path, third.path);
        client
            .discard_pending(machine.clone(), 9, pending[0].key.clone())
            .await
            .unwrap();
        assert!(!Path::new(&first.path).exists());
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
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let probed = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let submitted = Arc::new(AtomicBool::new(false));
        let desktop = Desktop::serve(directory.path(), {
            let (probed, release, submitted) = (probed.clone(), release.clone(), submitted.clone());
            move |request| {
                let (probed, release, submitted) =
                    (probed.clone(), release.clone(), submitted.clone());
                async move {
                    if matches!(&request, HostRequest::CheckDictation) {
                        probed.notify_one();
                        release.notified().await;
                        sessions::Response::DictationAvailable(false)
                    } else if let HostRequest::Submit {
                        target: sessions::SubmitTarget::Session(10),
                        text,
                        ..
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
        })
        .await;
        let owner = desktop.peer.id();
        let machine = owner.to_string();
        let client = Arc::new(open_client(&directory));
        desktop.connect(&client).await;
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
        assert!(matches!(sent, Some(SendResult::Submitted)));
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
    });
}

#[test]
fn voice_attachment_move_recovers_after_interruption_or_a_failed_draft_write() {
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        for fail_draft_write in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let owner = offline_machine(directory.path());
            let machine = owner.to_string();
            let client = open_client(&directory);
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
                .join("drafts")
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
            assert!(matches!(pending.composer_attachment, Some(Upload::Image(image)) if image.bytes() == jpeg));
            if !fail_draft_write {
                assert!(!move_path.exists());
                // Recreate the state after publishing the outbox entry and
                // before the draft writer has removed its copy.
                attach();
                storage::write(&move_path, path.file_name().unwrap().to_str().unwrap()).unwrap();
            }
            assert!(move_path.exists());
            drop(client);
            if fail_draft_write {
                fs::remove_dir(&draft_path).unwrap();
                fs::rename(saved, draft_path).unwrap();
            }

            let client = open_client(&directory);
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
        let (delivered, receipt) = async_channel::bounded(1);
        let updated = Arc::new(AtomicBool::new(false));
        let desktop_updated = updated.clone();
        let timeout_first_check = Arc::new(AtomicBool::new(true));
        let desktop = Desktop::serve(directory.path(), move |request| {
                let delivered = delivered.clone();
                let updated = desktop_updated.clone();
                let timeout_first_check = timeout_first_check.clone();
                async move {
                    match request {
                        HostRequest::CheckDictation if timeout_first_check.swap(false, Ordering::AcqRel) => {
                            sessions::Response::Rejected(sessions::Rejection::TimedOut)
                        }
                        HostRequest::CheckDictation => sessions::Response::DictationAvailable(false),
                        HostRequest::Submit {
                            target: sessions::SubmitTarget::Session(9),
                            text,
                            attachments,
                            id,
                            ..
                        } => {
                            assert!(text.is_empty());
                            let (wav, image) = match &attachments[..] {
                                [Upload::File(wav)] => (wav, None),
                                [Upload::File(wav), Upload::Image(image)] => {
                                    if !updated.load(Ordering::Acquire) {
                                        return sessions::Response::Rejected(
                                            sessions::Rejection::Unsupported,
                                        );
                                    }
                                    (wav, Some(image.bytes().to_vec()))
                                }
                                _ => panic!("expected WAV and optional JPEG"),
                            };
                            assert_eq!(wav.name(), "Voice message.wav");
                            delivered
                                .send((wav.bytes().to_vec(), sessions::submission_key(id), image))
                                .await
                                .unwrap();
                            sessions::Response::Submitted
                        }
                        _ => panic!("unexpected request"),
                    }
                }
            },
        ).await;
        let owner = desktop.peer.id();
        let machine = owner.to_string();
        let client = open_client(&directory);
        let link = desktop.connect(&client).await;
        let capture = client.begin_voice(machine.clone(), 9, false).await.unwrap();
        fs::write(&capture.path, vec![0; 3200]).unwrap();
        client.stage_voice(machine.clone(), 9).await.unwrap();

        let message = client.waiting_messages().unwrap().pop().unwrap();
        let key = message.key.clone();
        assert!(Path::new(&capture.path).is_file());

        // A failed availability check must not send the recording as a WAV.
        assert!(matches!(
            client.resume_waiting_message(message).await.unwrap(),
            Some(SendResult::Unconfirmed { reason }) if reason == Rejection::TimedOut.to_string()
        ));
        assert!(receipt.try_recv().is_err());
        assert!(Path::new(&capture.path).is_file());
        client.request_retry(machine.clone(), 9, key.clone()).await.unwrap();
        let message = client.waiting_messages().unwrap().pop().unwrap();
        assert!(matches!(
            client.resume_waiting_message(message).await.unwrap(),
            Some(SendResult::Submitted)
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
            Some(SendResult::Unconfirmed { reason }) if reason == sessions::Update::ServerForFeature.to_string()
        ));
        assert!(Arc::ptr_eq(&client.connected(&machine).await.unwrap(), &link));
        let (_, refused) = client.pending_send(owner, 9).unwrap().unwrap();
        assert!(refused.failed() && !refused.queued());
        assert!(client.waiting_messages().unwrap().is_empty());
        assert!(receipt.try_recv().is_err());
        assert!(Path::new(&capture.path).is_file());
        drop(client);

        updated.store(true, Ordering::Release);
        let client = open_client(&directory);
        desktop.connect(&client).await;
        assert!(client.attachment(machine.clone(), 9).unwrap().is_none());
        assert!(client.draft(machine.clone(), 9).unwrap() == typed);
        client
            .request_retry(machine.clone(), 9, key.clone())
            .await
            .unwrap();
        let message = client.waiting_messages().unwrap().pop().unwrap();
        assert!(matches!(
            client.resume_waiting_message(message).await.unwrap(),
            Some(SendResult::Submitted)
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
    });
}

#[test]
fn voice_uploads_full_parts_and_keeps_audio_until_delivery_is_confirmed() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let seen = Arc::new(Mutex::new(None));
        let requests = seen.clone();
        let desktop = Desktop::serve(directory.path(), move |request| {
            let requests = requests.clone();
            async move {
                match request {
                    HostRequest::SaveVoicePart { id, index: 0, pcm } => {
                        assert_eq!(pcm.len(), sessions::VOICE_PART_BYTES);
                        assert!(requests.lock().unwrap().replace(id).is_none());
                        sessions::Response::VoicePartSaved
                    }
                    HostRequest::CheckDictation => sessions::Response::DictationAvailable(true),
                    HostRequest::TranscribeVoicePart { id, index: 0 } => {
                        assert_eq!(Some(id), *requests.lock().unwrap());
                        sessions::Response::Dictated {
                            text: "Test transcript".into(),
                        }
                    }
                    HostRequest::Submit {
                        target: sessions::SubmitTarget::Draft(-9),
                        id,
                        text,
                        attachments,
                        ..
                    } => {
                        assert_eq!(Some(id), *requests.lock().unwrap());
                        assert_eq!(text, "Test transcript");
                        let [Upload::Image(image)] = &attachments[..] else {
                            panic!("expected JPEG")
                        };
                        assert_eq!(image.bytes(), [0xff, 0xd8, 0xff, 0xd9]);
                        sessions::Response::Rejected(sessions::Rejection::TimedOut)
                    }
                    HostRequest::SessionInfo { session: -9 } => {
                        sessions::Response::Rejected(sessions::Rejection::SessionMissing)
                    }
                    HostRequest::SessionInfo { session: 9 } => sessions::Response::SessionInfo {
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
                    },
                    HostRequest::Transcript { session: 9, .. } => sessions::Response::Transcript {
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
                    },
                    _ => panic!("unexpected request"),
                }
            }
        })
        .await;
        let owner = desktop.peer.id();
        let client = open_client(&directory);
        desktop.connect(&client).await;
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

        let client = open_client(&directory);
        let saved = client
            .pending_messages(machine.clone(), -9)
            .unwrap()
            .pop()
            .unwrap();

        assert_eq!(saved.text, "Voice message");
        let pending = client.waiting_messages().unwrap().pop().unwrap();
        assert_eq!(pending.key, submission);
        desktop.connect(&client).await;
        assert!(matches!(
            client.resume_waiting_message(pending).await.unwrap(),
            Some(SendResult::Unconfirmed { .. })
        ));
        assert!(client.waiting_messages().unwrap().is_empty());
        let reopened = open_client(&directory);
        let pending = reopened.pending_messages(machine.clone(), -9).unwrap();
        assert_eq!(pending.len(), 1);

        assert_eq!(pending[0].text, "Test transcript");
        assert!(!pending[0].waiting_for_connection);
        assert_eq!(
            pending[0].failure_reason.as_deref(),
            Some(sessions::Rejection::TimedOut.to_string().as_str()),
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
            Some(sessions::Rejection::TimedOut.to_string().as_str()),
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
        assert!(receipt.is_empty());
        assert!(!client.has_unqueued_voice(machine, -9).await.unwrap());
    });
}

#[test]
fn project_voice_resumes_after_restart_and_replaces_the_selection() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
        let desktop = Desktop::serve(directory.path(), |request| async move {
            match request {
                HostRequest::CheckDictation => sessions::Response::DictationAvailable(true),
                HostRequest::TranscribeVoicePart { index: 0, .. } => {
                    sessions::Response::Dictated { text: "Hex".into() }
                }
                _ => panic!("unexpected request"),
            }
        })
        .await;
        let owner = desktop.peer.id();
        let machine = owner.to_string();
        let project = vec![1; 16];
        let client = open_client(&directory);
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
        client
            .save_project_draft(machine.clone(), project.clone(), draft)
            .unwrap();
        drop(client);
        let client = open_client(&directory);
        let saved = client
            .project_draft(machine.clone(), project.clone())
            .unwrap();
        assert!(
            client
                .project_voice_saved(machine.clone(), project.clone())
                .await
                .unwrap()
        );
        desktop.connect(&client).await;
        let corrected = client
            .dictate_project(machine.clone(), machine.clone(), project.clone(), saved)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(corrected.text, "🎙️ Hex text");
        assert!(!client.project_voice_saved(machine, project).await.unwrap());
    });
}

#[test]
fn offline_project_outbox_survives_restart_and_moves_followups_through_draft_promotion() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(async {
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
        let observed = Arc::new(Mutex::new(Vec::new()));
        let desktop = Desktop::serve(directory.path(), {
                let observed = observed.clone();
                move |request| {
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
                            HostRequest::SetupChat { project, setup: sessions::ChatSetup::Launch { expected_project, settings } } => {
                                assert_eq!(project, project_id);
                                assert_eq!(expected_project, sessions::ProjectId([5; 16]));
                                assert_eq!(settings.backend, "test");
                                match settings.model.as_str() {
                                    "default" => sessions::Response::Rejected("Choose an available model.".into()),
                                    "replacement" => sessions::Response::SessionInfo { session: summary, controls: Default::default() },
                                    _ => panic!("unexpected model"),
                                }
                            }
                            HostRequest::Submit { target: sessions::SubmitTarget::Draft(from), text, id, .. } => {
                                assert_eq!(from, -12);
                                observed.lock().unwrap().push((text, sessions::submission_key(id)));
                                sessions::Response::ChatStarted { session: sessions::Session { id: 12, draft: false, ..summary } }
                            }
                            HostRequest::Submit { target: sessions::SubmitTarget::Session(session), text, id, .. } => {
                                assert_eq!(session, 12);
                                observed.lock().unwrap().push((text, sessions::submission_key(id)));
                                sessions::Response::Submitted
                            }
                            _ => panic!("unexpected request"),
                        }
                    }
                }
            },
        ).await;
        let owner = desktop.peer.id();
        let machine = owner.to_string();
        let project = project(4, 5);
        let draft = |text: &str| Draft { text: text.into(), selection_start: 0, selection_end: 0 };
        let client = open_client(&directory);
        client.set_lan_network(LanNetwork { generation: 1, routes: vec![] }).await;
        let parked = client.open_project_tab(machine.clone(), project.clone(), None).await.unwrap()
            .project_tabs.pop().unwrap();
        let sending = client.open_project_tab(machine.clone(), project, None).await.unwrap()
            .project_tabs.pop().unwrap();
        let first = client.queue_project_chat(sending.id.clone(), launch_options(5), draft("First")).await.unwrap();
        let second = client.stage_message(machine.clone(), first.session, draft("Second"), false).await.unwrap();
        let unfinished = client.begin_voice(machine.clone(), first.session, false).await.unwrap();
        fs::write(&unfinished.path, [1, 2]).unwrap();
        let waiting = client.waiting_project_launches().unwrap().pop().unwrap();
        assert_eq!(waiting.tab_id, sending.id);
        assert_eq!(sessions::submission_key(waiting.tab_id.as_slice().try_into().unwrap()), first.message);
        assert!(client.waiting_messages().unwrap().is_empty());
        assert!(matches!(client.resume_project_launch(waiting).await.unwrap(), ProjectLaunchDelivery::Waiting));
        drop(client);

        let client = open_client(&directory);
        assert_eq!(client.appearance().unwrap().session, Some(first.session));
        let waiting = client.waiting_project_launches().unwrap().pop().unwrap();
        let link = desktop.connect(&client).await;
        assert!(matches!(client.resume_project_launch(waiting).await.unwrap(), ProjectLaunchDelivery::Changed));
        let mut options = client.failed_project_setup(sending.id.clone()).unwrap().unwrap();
        options.model = "replacement".into();
        client.reconfigure_project_launch(sending.id, options).await.unwrap();
        let pending = client.pending_messages(machine.clone(), first.session).unwrap();
        assert!(pending[0].waiting_for_connection);
        assert!(!pending[0].failed);
        assert_eq!(pending.iter().map(|message| message.key.as_str()).collect::<Vec<_>>(),
            [first.message.as_str(), second.as_str()]);
        drop(client);

        let client = open_client(&directory);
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
        assert!(matches!(client.resume_waiting_message(next).await.unwrap(), Some(SendResult::Submitted)));
        assert_eq!(*observed.lock().unwrap(), vec![("First".into(), first.message), ("Second".into(), second)]);
        let state = client.appearance().unwrap();
        assert_eq!(state.session, Some(12));
        assert_eq!(state.active_project_tab, None);
        assert_eq!(state.project_tabs.len(), 1);
        assert_eq!(state.project_tabs[0].id, parked.id);
    });
}

#[tokio::test]
async fn broken_outbox_file_can_be_dismissed_without_blocking_healthy_messages() {
    let directory = tempfile::tempdir().unwrap();
    let owner = offline_machine(directory.path());
    let machine = owner.to_string();
    let client = open_client(&directory);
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
    storage::write(&move_path, path.file_name().unwrap().to_str().unwrap()).unwrap();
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
    let owner = offline_machine(directory.path());
    let machine = owner.to_string();
    let client = open_client(&directory);
    farcaster_pairing::runtime().unwrap().block_on(async {
        let first = client
            .open_project_tab(machine.clone(), project(1, 1), None)
            .await
            .unwrap()
            .project_tabs
            .pop()
            .unwrap();
        let other = client
            .open_project_tab(machine.clone(), project(2, 2), None)
            .await
            .unwrap()
            .project_tabs
            .pop()
            .unwrap();
        let voice = client
            .begin_project_voice(machine.clone(), first.id.clone())
            .await
            .unwrap();
        fs::write(voice.path, [1, 2]).unwrap();
        let draft = Draft {
            text: String::new(),
            selection_start: 0,
            selection_end: 0,
        };
        let mut dictation =
            Box::pin(client.dictate_project(machine.clone(), machine.clone(), first.id, draft));
        poll_fn(|cx| {
            assert!(dictation.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        tokio::time::timeout(Duration::from_secs(1), async {
            client
                .open_project_tab(machine, project(2, 2), Some(other.id.clone()))
                .await
                .unwrap();
            client.discard_project_tab(other.id).await.unwrap();
        })
        .await
        .unwrap();
    });
}

#[test]
fn attachment_delivery_survives_reopen_and_resets_on_replacement()
-> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let machine = offline_machine(directory.path()).to_string();
    let project = vec![3; 16];
    let jpeg = vec![0xff, 0xd8, 0xff, 0xd9];
    let client = open_client(&directory);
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

    let client = open_client(&directory);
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

#[tokio::test]
async fn mobile_retry_needs_the_original_draft_promotion_after_restart() {
    let directory = tempfile::tempdir().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let desktop = Desktop::serve(directory.path(), {
        let seen = seen.clone();
        move |request| {
            let seen = seen.clone();
            async move {
                let HostRequest::Submit {
                    target: sessions::SubmitTarget::Draft(-9),
                    id,
                    ..
                } = request
                else {
                    panic!("expected original draft");
                };
                let mut seen = seen.lock().unwrap();
                seen.push(id);
                match seen.len() {
                    1 => sessions::Response::Rejected(sessions::Rejection::DeliveryUnknown),
                    2 => sessions::Response::Submitted,
                    _ => sessions::Response::ChatStarted {
                        session: sessions::Session {
                            sidebar: None,
                            id: 9,
                            title: "Test".into(),
                            project: "Test".into(),
                            backend: "test".into(),
                            preview: String::new(),
                            draft: false,
                            project_uid: None,
                            running: false,
                            status: None,
                            updated_ms: None,
                        },
                    },
                }
            }
        }
    })
    .await;
    let machine = desktop.peer.id().to_string();
    let stage = open_client(&directory);
    let key = stage
        .stage_message(
            machine.clone(),
            -9,
            Draft {
                text: "once".into(),
                ..Draft::default()
            },
            false,
        )
        .await
        .unwrap();
    drop(stage);
    for attempt in 0..3 {
        let mobile = open_client(&directory);
        desktop.connect(&mobile).await;
        if attempt != 0 {
            assert!(mobile.waiting_messages().unwrap().is_empty());
            mobile
                .request_retry(machine.clone(), -9, key.clone())
                .await
                .unwrap();
        }
        let waiting = mobile.waiting_messages().unwrap().pop().unwrap();
        assert_eq!(waiting.key, key);
        let result = mobile
            .resume_waiting_message(waiting)
            .await
            .unwrap()
            .unwrap();
        if attempt < 2 {
            assert!(matches!(result, SendResult::Unconfirmed { .. }));
            assert_eq!(
                mobile.pending_messages(machine.clone(), -9).unwrap()[0].key,
                key
            );
        } else {
            assert!(matches!(result, SendResult::Started { chat } if chat.id == 9));
            assert!(
                mobile
                    .pending_messages(machine.clone(), -9)
                    .unwrap()
                    .is_empty()
            );
        }
    }
    let ids = seen.lock().unwrap();
    assert_eq!(ids.as_slice(), [ids[0]; 3]);
}
