use std::net::{Ipv4Addr, SocketAddrV4};

use tokio::time::{advance, pause, timeout};

use super::*;

async fn listening_peer() -> PairingEndpoint {
    PairingEndpoint::bind(
        DeviceKey::generate(),
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
    )
    .await
    .unwrap()
}

async fn outbound_peer() -> PairingEndpoint {
    PairingEndpoint::bind_outbound(DeviceKey::generate())
        .await
        .unwrap()
}

async fn begin(
    inviter: &PairingEndpoint,
    joiner: &PairingEndpoint,
    invite: &Invite,
) -> (PendingApproval, PendingConfirmation) {
    let (approval, confirmation) =
        tokio::join!(inviter.accept_pairing(invite), joiner.begin_pairing(invite),);
    (approval.unwrap(), confirmation.unwrap())
}

async fn approve(
    inviter: &PairingEndpoint,
    joiner: &PairingEndpoint,
    invite: &Invite,
) -> (Peer, Peer) {
    let (approval, confirmation) = begin(inviter, joiner, invite).await;
    assert_eq!(approval.peer_id(), joiner.id());
    assert_eq!(approval.code(), confirmation.code());
    assert_eq!(approval.code().len(), 6);
    let (joining_peer, inviting_peer) = tokio::join!(approval.approve(), confirmation.finish());
    let joining_peer = joining_peer.unwrap();
    let inviting_peer = inviting_peer.unwrap();
    assert_eq!(joining_peer.id(), joiner.id());
    assert_eq!(inviting_peer.id(), inviter.id());
    assert_eq!(inviting_peer.address(), invite.address());
    (joining_peer, inviting_peer)
}

#[test]
fn qr_validates_version_address_and_key_sizes_without_logging_secrets() {
    let invite = Invite {
        address: "192.168.1.42:7433".parse().unwrap(),
        inviter_id: DeviceKey::generate().public(),
        token: [42; 32],
    };
    let qr = invite.to_uri();
    let parsed = Invite::from_uri(&qr).unwrap();
    assert_eq!(parsed.address(), invite.address());
    assert_eq!(parsed.inviter_id(), invite.inviter_id());
    assert!(parsed.accepts(&invite.token));
    assert!(!format!("{parsed:?}").contains("key"));

    for bad in [
        qr.replace("v=1", "v=2"),
        qr.replace("192.168.1.42", "8.8.8.8"),
        qr.replace("192.168.1.42", "0.0.0.0"),
        qr.replace("192.168.1.42", "example.com"),
        qr.replace(":7433", ":0"),
        qr[..qr.len() - 1].to_owned(),
        format!("{qr}&key=duplicate"),
    ] {
        assert!(Invite::from_uri(&bad).is_err());
    }
}

#[test]
fn device_key_is_stable_and_an_exposed_file_is_rejected() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("device.key");
    let identity = load_or_create_identity(&path).unwrap();
    assert_eq!(
        load_or_create_identity(&path).unwrap().public(),
        identity.public()
    );
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            load_or_create_identity(&path).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }
}

#[tokio::test]
async fn peers_can_swap_roles_and_pair_with_additional_devices() {
    let first = listening_peer().await;
    let second = listening_peer().await;
    let third = listening_peer().await;
    let invite = first.invite().unwrap();
    let scanned = Invite::from_uri(&invite.to_uri()).unwrap();
    assert!(matches!(
        first.begin_pairing(&scanned).await,
        Err(Error::SameDevice)
    ));
    let (second_seen, first_seen) = approve(&first, &second, &scanned).await;
    assert!(matches!(
        first.accept_pairing(&invite).await,
        Err(Error::InviteUnavailable)
    ));
    let reverse = second.invite().unwrap();
    let (first_seen_again, second_seen_again) = approve(&second, &first, &reverse).await;
    assert_eq!(first_seen, first_seen_again);
    assert_eq!(second_seen, second_seen_again);
    approve(&first, &third, &first.invite().unwrap()).await;
}

#[tokio::test]
async fn outbound_peer_can_join_and_a_consumed_token_cannot_be_replayed() {
    let inviter = listening_peer().await;
    let first = outbound_peer().await;
    let second = outbound_peer().await;
    assert!(matches!(first.invite(), Err(Error::NoListeningAddress)));
    let used = inviter.invite().unwrap();
    approve(&inviter, &first, &used).await;
    let current = inviter.invite().unwrap();
    inviter.cancel_invite(&used);
    let (approval, confirmation) = tokio::join!(inviter.accept_pairing(&current), async {
        assert!(second.begin_pairing(&used).await.is_err());
        second.begin_pairing(&current).await
    });
    assert_eq!(approval.unwrap().code(), confirmation.unwrap().code());
}

#[tokio::test]
async fn joiner_rejects_the_wrong_tls_identity() {
    let inviter = listening_peer().await;
    let joiner = outbound_peer().await;
    let invite = inviter.invite().unwrap();
    let mut wrong_identity = invite.clone();
    wrong_identity.inviter_id = DeviceKey::generate().public();
    let (result, candidate) = tokio::join!(
        joiner.begin_pairing(&wrong_identity),
        timeout(IO_TIMEOUT, inviter.accept_pairing(&invite)),
    );
    assert!(result.is_err());
    assert!(candidate.is_err());
}

#[tokio::test]
async fn denial_cancellation_and_expiry_discard_pending_pairings() {
    let inviter = listening_peer().await;
    let joiner = outbound_peer().await;

    let invite = inviter.invite().unwrap();
    let (approval, confirmation) = begin(&inviter, &joiner, &invite).await;
    let (denied, result) = tokio::join!(approval.deny(), confirmation.finish());
    denied.unwrap();
    assert!(matches!(result, Err(Error::Denied)));

    let invite = inviter.invite().unwrap();
    let (approval, confirmation) = begin(&inviter, &joiner, &invite).await;
    inviter.cancel_invite(&invite);
    assert!(matches!(
        approval.approve().await,
        Err(Error::InviteUnavailable)
    ));
    assert!(confirmation.finish().await.is_err());

    let invite = inviter.invite().unwrap();
    let (approval, confirmation) = begin(&inviter, &joiner, &invite).await;
    pause();
    advance(APPROVAL_TTL).await;
    assert!(matches!(
        approval.approve().await,
        Err(Error::InviteUnavailable)
    ));
    assert!(confirmation.finish().await.is_err());
}
