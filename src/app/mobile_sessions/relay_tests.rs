use super::*;
use farcaster_pairing::{
    DeviceKey,
    sessions::{CheckoutCatalog, Rejection, Request, Response},
};
use std::{
    ffi::OsStr,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
};

#[test]
fn lan_invite_prefers_physical_lan_and_falls_back_to_a_lan_bridge() {
    use netdev::{
        Interface,
        interface::{
            flags::{IFF_RUNNING, IFF_UP},
            types::InterfaceType,
        },
        ipnet::Ipv4Net,
    };

    let interface = |name: &str, address: &str, running| {
        let mut interface = Interface::dummy();
        interface.name = name.into();
        interface.if_type = InterfaceType::Ethernet;
        interface.flags = (IFF_UP | if running { IFF_RUNNING } else { 0 }) as u32;
        interface.ipv4 = vec![address.parse::<Ipv4Net>().unwrap()];
        interface
    };
    let candidates = [
        interface("docker0", "172.17.0.1/16", true),
        interface("br-deadbeef1234", "172.18.0.1/16", true),
        interface("en0", "10.0.0.3/24", false),
    ];
    let select = |interfaces: Vec<Interface>| {
        super::super::select_lan_address(interfaces, 7434)
            .ok()
            .map(|address| address.to_string())
    };
    assert_eq!(select(candidates.to_vec()), None);
    let bridge = interface("br-lan", "192.168.10.1/24", true);
    let physical = interface("en1", "192.168.10.3/24", true);
    let mut fallback = candidates.to_vec();
    fallback.push(bridge.clone());
    assert_eq!(select(fallback).as_deref(), Some("192.168.10.1:7434"));
    for pair in [
        vec![bridge.clone(), physical.clone()],
        vec![physical, bridge.clone()],
    ] {
        assert_eq!(select(pair).as_deref(), Some("192.168.10.3:7434"));
    }
    assert_eq!(
        select(vec![interface("en1", "169.254.1.1/16", true), bridge]).as_deref(),
        Some("192.168.10.1:7434"),
    );
}

#[gpui::test]
fn relay_popover_lists_and_pauses_a_linked_machine(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::relay_popover_lists_and_pauses_a_linked_machine"
        ),
        cx,
        |cx, app, _, _| {
            let base = directory().unwrap();
            fs::write(base.join("relay-url"), "https://relay.example.invalid/").unwrap();
            relay_control::set_paused(&base, true).unwrap();
            let device = DeviceKey::generate().public();
            super::super::save_machine(
                &Peer::new(device, "192.168.10.2:7434".parse().unwrap()).unwrap(),
            )
            .unwrap();
            super::super::save_device_name(&format!("name-{device}"), "Linked desktop").unwrap();

            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.set_relay_popover_open(true, cx);
                    assert_eq!(app.relay_devices().len(), 1);
                    assert_eq!(app.relay_devices()[0].name, "Linked desktop");
                    assert!(!app.relay_devices()[0].paused);
                    app.set_peer_relay_paused(device, true, cx);
                    assert!(app.relay_devices()[0].paused);
                    app.set_peer_relay_paused(device, false, cx);
                    assert!(!app.relay_devices()[0].paused);
                })
            });
        },
    );
}

#[gpui::test]
fn clearing_unconfigured_relay_recovers_a_persisted_pause(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::clearing_unconfigured_relay_recovers_a_persisted_pause"
        ),
        cx,
        |cx, app, _, _| {
            let base = directory().unwrap();
            let device = DeviceKey::generate().public();
            relay_control::set_paused(&base, true).unwrap();
            relay_control::set_peer_paused(&base, device, true).unwrap();
            assert!(RelayControl::active(&base).is_none());
            cx.update(|_, cx| app.update(cx, |app, cx| app.set_session_relay("", cx)))
                .unwrap();
            assert!(RelayControl::active(&base).is_some());
            assert!(!relay_control::peer_paused(&base, device));
        },
    );
}

#[tokio::test]
async fn relay_listener_transfers_ownership_and_obeys_shared_settings() {
    let directory = tempfile::tempdir().unwrap();
    let settings = directory.path().join("relay-url");
    fs::write(&settings, "https://127.0.0.1:9/prefix").unwrap();
    load_or_create_identity(&directory.path().join("device.key")).unwrap();
    let peer = DeviceKey::generate().public();
    fs::write(
        directory.path().join(format!("machine-{peer}")),
        "192.168.10.2:7434",
    )
    .unwrap();
    let (requests, _incoming) = async_channel::bounded(1);
    let (first, first_updates) = async_channel::bounded(1);
    let (second, second_updates) = async_channel::bounded(1);
    let first_access = RelayAccess::default();
    let second_access = RelayAccess::default();

    tokio::time::timeout(Duration::from_secs(10), async {
        let (_, first_result, second_result) = tokio::join!(
            async {
                while first_access.session().is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                second.send(()).await.unwrap();
                while !second.is_empty() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                assert!(second_access.session().is_none());
                drop(first);
                while second_access.session().is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                fs::remove_file(settings).unwrap();
                assert!(second_access.session().is_none());
                while second_access.0.lock().unwrap().is_some() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                drop(second);
            },
            run_listener(
                directory.path().to_owned(),
                SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
                first_updates,
                first_access.clone(),
                requests.clone(),
                Default::default(),
            ),
            async {
                while first_access.session().is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                run_listener(
                    directory.path().to_owned(),
                    SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
                    second_updates,
                    second_access.clone(),
                    requests,
                    Default::default(),
                )
                .await
            }
        );
        first_result.unwrap();
        second_result.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires a local iroh relay at FARCASTER_TEST_RELAY_URL"]
async fn desktop_replica_forwards_through_the_relay_owner() {
    let url = parse_relay_url(&std::env::var("FARCASTER_TEST_RELAY_URL").unwrap())
        .unwrap()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path();
    let identity = load_or_create_identity(&base.join("device.key")).unwrap();
    let local = identity.public();
    let remote_key = DeviceKey::generate();
    let remote_id = remote_key.public();
    fs::write(
        base.join(format!("machine-{remote_id}")),
        "192.168.10.2:7434",
    )
    .unwrap();

    let remote = RelaySession::bind(remote_key, url.clone(), true)
        .await
        .unwrap();
    let (respond, wait_for_reply) = async_channel::bounded::<()>(1);
    let (observed, received) = async_channel::bounded(1);
    let remote_server = tokio::spawn({
        let remote = remote.clone();
        let url = url.to_string();
        async move {
            remote
                .serve(
                    move |device| device == local,
                    |_, _| {},
                    move |_, request| {
                        let (observed, wait_for_reply) = (observed.clone(), wait_for_reply.clone());
                        let url = url.clone();
                        async move {
                            match request {
                                Request::ProjectCheckouts => {
                                    observed.send(()).await.unwrap();
                                    wait_for_reply.recv().await.unwrap();
                                    Response::ProjectCheckouts(CheckoutCatalog {
                                        machine_name: "Remote desktop".into(),
                                        projects: vec![],
                                    })
                                }
                                Request::RelayOffer => Response::RelayOffer(Some(url)),
                                _ => panic!("unexpected relay request"),
                            }
                        }
                    },
                )
                .await
        }
    });
    let (updates, receive) = async_channel::bounded(1);
    let (requests, _incoming) = async_channel::bounded(1);
    let owner = tokio::spawn(run_listener(
        base.to_owned(),
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        receive,
        RelayAccess::default(),
        requests,
        Default::default(),
    ));
    let settings = base.join("relay-url");
    let registration = base.join("relay-socket");
    fs::write(&settings, url.as_str()).unwrap();
    updates.send(()).await.unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !registration.is_file() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let socket = fs::read(&registration).unwrap();
        let parent = Path::new(OsStr::from_bytes(&socket)).parent().unwrap();
        assert_eq!(
            parent.metadata().unwrap().permissions().mode() & 0o777,
            0o700
        );
        let replica = RelayAccess::default();
        let forward = replica.request(base, remote_id, RemoteRequest::ProjectCheckouts);
        let (reply, ()) = tokio::join!(forward, async {
            received.recv().await.unwrap();
            updates.send(()).await.unwrap();
            while !updates.is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(fs::read(&registration).unwrap(), socket);
            respond.send(()).await.unwrap();
        });
        assert!(matches!(
            reply.unwrap(),
            Some(RemoteResponse::ProjectCheckouts(catalog))
                if catalog.machine_name == "Remote desktop"
        ));
        let offer = replica
            .request(base, remote_id, RemoteRequest::RelayOffer)
            .await
            .unwrap();
        assert!(matches!(
            offer,
            Some(RemoteResponse::RelayOffer(Some(offer))) if offer == url.as_str()
        ));
    })
    .await
    .unwrap();
    drop(updates);
    owner.await.unwrap().unwrap();
    assert!(!registration.exists());
    remote_server.abort();
    remote.close().await;
}

#[tokio::test]
#[ignore = "requires a local iroh relay at FARCASTER_TEST_RELAY_URL"]
async fn lan_and_relay_share_a_listener_owner_after_first_pairing() {
    let url = parse_relay_url(&std::env::var("FARCASTER_TEST_RELAY_URL").unwrap())
        .unwrap()
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let base = directory.path();
    let address = match std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
    {
        std::net::SocketAddr::V4(address) => address,
        _ => unreachable!(),
    };
    let desktop = load_or_create_identity(&base.join("device.key"))
        .unwrap()
        .public();
    let phone = DeviceKey::generate();
    let phone_id = phone.public();
    let instance = |label: &'static str| {
        let (updates, receive) = async_channel::bounded(1);
        let (requests, incoming) = async_channel::bounded::<Envelope>(1);
        let reserved_lease = Arc::new(Mutex::new(None));
        let server = tokio::spawn(run_listener(
            base.to_owned(),
            address,
            receive,
            RelayAccess::default(),
            requests,
            reserved_lease.clone(),
        ));
        let dispatcher = tokio::spawn(async move {
            while let Ok(Envelope::Request(device, origin, request, reply)) = incoming.recv().await
            {
                assert_eq!(device, phone_id);
                assert!(matches!(*request, Request::Identify { .. }));
                let route = match origin {
                    RequestOrigin::Lan => "LAN",
                    RequestOrigin::Relay(..) => "relay",
                };
                reply
                    .send(Response::Rejected(format!("{label} {route}").into()))
                    .await
                    .unwrap();
            }
        });
        (updates, reserved_lease, server, dispatcher)
    };
    let (a, _, a_server, a_dispatch) = instance("A");
    let (b, b_reservation, b_server, b_dispatch) = instance("B");
    tokio::time::timeout(Duration::from_secs(30), async {
        a.send(()).await.unwrap();
        b.send(()).await.unwrap();
        while !a.is_empty() || !b.is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let registration = base.join("relay-socket");
        assert!(!registration.is_file());
        let pairing = DevicePairing {
            updates: b.clone(),
            reserved_lease: b_reservation,
        };
        pairing
            .save(
                base,
                &Peer::new(phone_id, "127.0.0.1:12345".parse().unwrap()).unwrap(),
            )
            .unwrap();
        drop(pairing);
        let peer = farcaster_pairing::Peer::new(desktop, address).unwrap();
        let identify = || RemoteRequest::Identify {
            name: "Phone".into(),
        };
        let lan = loop {
            if let Ok(client) =
                farcaster_pairing::sessions::Client::connect_direct(phone.clone(), &peer).await
            {
                break client;
            }
        };
        let RemoteResponse::Rejected(Rejection::Message(lan_owner)) =
            lan.request(identify()).await.unwrap()
        else {
            panic!("expected the LAN dispatcher's label");
        };
        assert_eq!(lan_owner, "B LAN");
        let identity_path = base.join("device.key");
        let backup = base.join("test-device.key");
        fs::rename(&identity_path, &backup).unwrap();
        fs::create_dir(&identity_path).unwrap();
        fs::write(base.join("relay-url"), url.as_str()).unwrap();
        while !registration.is_file() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let relay = RelaySession::bind(phone, url, false).await.unwrap();
        let client = relay.connect(desktop).await.unwrap();
        assert!(matches!(
            client.request(identify()).await.unwrap(),
            RemoteResponse::Rejected(Rejection::Message(relay_owner)) if relay_owner == "B relay"
        ));
        assert!(matches!(
            lan.request(identify()).await.unwrap(),
            RemoteResponse::Rejected(Rejection::Message(lan_owner)) if lan_owner == "B LAN"
        ));
        fs::remove_dir(&identity_path).unwrap();
        fs::rename(&backup, &identity_path).unwrap();
        let registration_before = fs::read(&registration).unwrap();
        drop(b);
        while fs::read(&registration).ok().as_ref() == Some(&registration_before)
            || !registration.is_file()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let client = relay.connect(desktop).await.unwrap();
        assert!(matches!(
            client.request(identify()).await.unwrap(),
            RemoteResponse::Rejected(Rejection::Message(relay_owner)) if relay_owner == "A relay"
        ));
        drop(a);
        relay.close().await;
    })
    .await
    .unwrap();
    a_server.await.unwrap().unwrap();
    b_server.await.unwrap().unwrap();
    a_dispatch.await.unwrap();
    b_dispatch.await.unwrap();
}
