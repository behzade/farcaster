use super::*;
use farcaster_pairing::{
    DeviceKey,
    sessions::{CheckoutCatalog, Request, Response},
};
use std::{
    ffi::OsStr,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
};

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
                first_updates,
                first_access.clone(),
                requests.clone(),
            ),
            async {
                while first_access.session().is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                run_listener(
                    directory.path().to_owned(),
                    second_updates,
                    second_access.clone(),
                    requests,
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
        async move {
            remote
                .serve(
                    move |device| device == local,
                    move |_, request| {
                        let (observed, wait_for_reply) = (observed.clone(), wait_for_reply.clone());
                        async move {
                            assert!(matches!(request, Request::ProjectCheckouts));
                            observed.send(()).await.unwrap();
                            wait_for_reply.recv().await.unwrap();
                            Response::ProjectCheckouts(CheckoutCatalog {
                                machine_name: "Remote desktop".into(),
                                projects: vec![],
                            })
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
        receive,
        RelayAccess::default(),
        requests,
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
    })
    .await
    .unwrap();
    drop(updates);
    owner.await.unwrap().unwrap();
    assert!(!registration.exists());
    remote_server.abort();
    remote.close().await;
}
