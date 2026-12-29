use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};

use super::*;
use crate::{
    DeviceKey, Peer, bind_endpoint,
    sessions::{self, Client, RemoteRequest, RemoteResponse, Session, with_relay_fallback},
};

#[test]
fn stable_indexes_survive_field_reordering_and_additive_changes()
-> Result<(), Box<dyn std::error::Error>> {
    // A newer peer moved fields in the source and added one trailing hint.
    #[derive(Encode)]
    enum FutureRequest {
        #[n(14)]
        MoveSession {
            #[n(3)]
            grouped: bool,
            #[n(2)]
            after: bool,
            #[n(0)]
            session: i64,
            #[n(1)]
            target: i64,
            #[n(4)]
            hint: Option<&'static str>,
        },
    }
    let bytes = minicbor::to_vec(FutureRequest::MoveSession {
        session: 7,
        target: 9,
        after: true,
        grouped: false,
        hint: Some("new"),
    })?;
    let request = decode_request(&bytes)?;
    assert!(matches!(
        request,
        Request::MoveSession {
            session: 7,
            target: 9,
            after: true,
            grouped: false
        }
    ));
    assert_eq!(
        minicbor::to_vec(&request)?,
        [0x82, 14, 0x84, 7, 9, 0xf5, 0xf4]
    );
    assert_eq!(encode_response(&Response::Current), [0x82, 15, 0x80]);

    // Unknown *optional* status with a payload. Both the bool after it and
    // the absent optional timestamp must still decode correctly.
    let bytes = minicbor::to_vec((
        None::<u8>,
        false,
        9,
        "chat",
        "project",
        None::<u8>,
        "test",
        "",
        (99, [1, 2]),
        true,
    ))?;
    let session: Session = minicbor::decode(&bytes)?;
    assert!(session.status.is_none() && session.updated_ms.is_none() && session.running);
    Ok(())
}

const FUTURE: &[u8] = &[0x82, 0x18, 99, 0x80];

#[test]
fn only_complete_unrecognized_operations_request_an_update()
-> Result<(), Box<dyn std::error::Error>> {
    assert!(matches!(
        decode_request(FUTURE),
        Err(Rejection::Unsupported)
    ));
    assert!(matches!(
        decode_response(FUTURE),
        Err(Error::Incompatible(Update::ClientForFeature))
    ));
    // Known operation with an unknown required chat setup variant.
    let setup = minicbor::to_vec((7, (sessions::ProjectId([1u8; 16]), (99, [1]))))?;
    assert!(matches!(
        decode_request(&setup),
        Err(Rejection::Unsupported)
    ));
    for broken in [
        LEGACY_REJECTION,
        &[][..],
        &[0x82, 0x18, 99],
        &[0x82, 0x18, 99, 1],
        &[0x82, 0x20, 0x80],
        &[0x82, 0x18, 99, 0x81],
        &[0x82, 0x18, 99, 0x80, 0],
        &[0x82, 4, 0x80, 0],
        &[0x82, 4, 0xf6],
        &[0x82, 14, 0x80],
    ] {
        assert!(
            matches!(decode_request(broken), Err(Rejection::InvalidRequest)),
            "{broken:?}"
        );
        assert!(
            !matches!(decode_response(broken), Err(Error::Incompatible(_))),
            "{broken:?}"
        );
    }
    let rejection = Response::Rejected(Rejection::Message("Invalid request.".into()));
    assert!(matches!(
        decode_response(&encode_response(&rejection)),
        Ok(Response::Rejected(Rejection::Message(_)))
    ));
    Ok(())
}

#[test]
fn skills_are_optional_for_existing_controls() -> Result<(), Box<dyn std::error::Error>> {
    let old = minicbor::to_vec((
        Vec::<sessions::ModelChoice>::new(),
        None::<u8>,
        None::<u8>,
        true,
        false,
    ))?;
    let mut controls: sessions::Controls = minicbor::decode(&old)?;
    assert!(controls.skills.is_none() && controls.can_stop);
    controls.skills = Some(vec![sessions::SkillChoice {
        alias: Some("check".into()),
        command: "skill:check".into(),
        description: None,
    }]);
    let bytes = minicbor::to_vec(&controls)?;
    let restored: sessions::Controls = minicbor::decode(&bytes)?;
    assert_eq!(restored.skills, controls.skills);
    #[derive(Decode)]
    struct PreviousControls {
        #[n(3)]
        can_stop: bool,
    }
    assert!(minicbor::decode::<PreviousControls>(&bytes)?.can_stop);
    Ok(())
}

#[test]
fn sidebar_move_checks_both_keys_and_encodes_only_local_ids()
-> Result<(), Box<dyn std::error::Error>> {
    let owner = DeviceKey::generate().public();
    let local = sessions::MachineSessionId::new(owner, 5);
    let other = sessions::MachineSessionId::new(DeviceKey::generate().public(), 5);
    let move_chat = |session, target| RemoteRequest::MoveSession {
        session,
        target,
        after: false,
        grouped: true,
    };
    for request in [move_chat(other, local), move_chat(local, other)] {
        assert!(matches!(
            encode_remote(owner, &request),
            Err(Error::Protocol)
        ));
    }
    let bytes = encode_remote(owner, &move_chat(local.with_local(-4), local))?;
    assert!(matches!(
        decode_request(&bytes)?,
        Request::MoveSession {
            session: -4,
            target: 5,
            ..
        }
    ));
    Ok(())
}

fn local() -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)
}

#[tokio::test]
async fn v3_client_identifies_v2_desktop_before_sending_an_operation()
-> Result<(), Box<dyn std::error::Error>> {
    let identity = DeviceKey::generate();
    let desktop = identity.public();
    let endpoint = bind_endpoint(identity, local(), Some(LEGACY_ALPN)).await?;
    let SocketAddr::V4(address) = endpoint.bound_sockets()[0] else {
        unreachable!()
    };
    let peer = Peer::new(desktop, address)?;
    let server = tokio::spawn(async move {
        let incoming = endpoint.accept().await.expect("accept v2 connection");
        // An early local close may cancel the peer's handshake. We only
        // require that it never receives an operation.
        if let Ok(Ok(connection)) =
            tokio::time::timeout(std::time::Duration::from_secs(2), incoming).await
        {
            assert_eq!(connection.alpn(), LEGACY_ALPN);
            assert!(!matches!(
                tokio::time::timeout(std::time::Duration::from_secs(1), connection.accept_bi())
                    .await,
                Ok(Ok(_))
            ));
        }
    });
    let outcome = with_relay_fallback(Client::connect(DeviceKey::generate(), &peer), async {
        Err(Error::Connection)
    })
    .await;
    assert!(matches!(outcome, Err(Error::Incompatible(Update::Server))));
    tokio::time::timeout(IO_TIMEOUT, server).await??;
    Ok(())
}

async fn send_raw(connection: &Connection, bytes: &[u8]) -> Vec<u8> {
    let (mut send, mut receive) = connection.open_bi().await.expect("open v3 test stream");
    send.write_all(bytes).await.expect("send request");
    send.finish().expect("end request");
    receive.read_to_end(4096).await.expect("read response")
}

#[tokio::test]
async fn desktop_only_notifies_on_authenticated_incompatible_requests()
-> Result<(), Box<dyn std::error::Error>> {
    let identity = DeviceKey::generate();
    let desktop = identity.public();
    let phone = DeviceKey::generate();
    let paired = phone.public();
    let (ready, address) = tokio::sync::oneshot::channel();
    let (notify, mut notices) = tokio::sync::mpsc::unbounded_channel();
    let server = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(sessions::serve(
        identity,
        local(),
        move |address| {
            ready.send(address).expect("publish listener address");
        },
        move |peer| peer == paired,
        move |peer, update| {
            notify.send((peer, update)).expect("publish update notice");
        },
        |_, request| async move {
            assert!(matches!(request, Request::Projects));
            Response::Rejected(Rejection::Message("Invalid request.".into()))
        },
    )));
    let address = address.await?;
    let target = EndpointAddr::new(desktop).with_ip_addr(address.into());
    let endpoint = bind_endpoint(phone.clone(), local(), None).await?;
    let old = endpoint.connect(target.clone(), LEGACY_ALPN).await?;
    assert!(notices.try_recv().is_err());
    for _ in 0..2 {
        let bytes = send_raw(&old, br#"{"Stop":{"session":42}}"#).await;
        assert_eq!(bytes, LEGACY_REJECTION);
        #[derive(serde::Deserialize)]
        enum PreviousResponse {
            Rejected(String),
        }
        let PreviousResponse::Rejected(reason) = serde_json::from_slice(&bytes)?;
        assert_eq!(reason, Update::Client.to_string());
    }
    assert_eq!(notices.try_recv()?, (paired, Update::Client));
    assert!(notices.try_recv().is_err());

    let current = endpoint.connect(target.clone(), ALPN).await?;
    let malformed = send_raw(&current, &FUTURE[..3]).await;
    assert!(matches!(
        decode_response(&malformed),
        Ok(Response::Rejected(Rejection::InvalidRequest))
    ));
    assert!(notices.try_recv().is_err());
    let unknown = send_raw(&current, FUTURE).await;
    assert!(matches!(
        decode_response(&unknown),
        Ok(Response::Rejected(Rejection::Unsupported))
    ));
    assert_eq!(notices.try_recv()?, (paired, Update::ServerForFeature));
    let known = send_raw(&current, &encode_remote(desktop, &RemoteRequest::Projects)?).await;
    assert!(matches!(
        decode_response(&known),
        Ok(Response::Rejected(Rejection::Message(_)))
    ));
    assert!(notices.try_recv().is_err());
    let client = Client::connect_direct(phone, &Peer::new(desktop, address)?).await?;
    let response = client.request(RemoteRequest::Projects).await;
    assert!(matches!(
        response,
        Ok(RemoteResponse::Rejected(Rejection::Message(_)))
    ));

    let unpaired = bind_endpoint(DeviceKey::generate(), local(), None).await?;
    if let Ok(connection) = unpaired.connect(target, LEGACY_ALPN).await
        && let Ok((mut send, mut receive)) = connection.open_bi().await
    {
        let _ = send.write_all(b"{}").await;
        let _ = send.finish();
        assert!(receive.read_to_end(4096).await.is_err());
    }
    assert!(notices.try_recv().is_err());
    drop(server);
    Ok(())
}
