use super::*;
use farcaster_pairing::DeviceKey;

#[test]
fn restores_only_a_valid_lan_peer() {
    let id = DeviceKey::generate().public();
    let peer = Peer::new(id, "192.168.1.42:7433".parse().unwrap()).unwrap();
    let saved = ConfirmedPeer::from_peer(&peer);
    assert_eq!(saved.clone().validate(), Some(saved.clone()));
    assert!(
        ConfirmedPeer {
            host: "8.8.8.8:7433".to_owned(),
            ..saved.clone()
        }
        .validate()
        .is_none()
    );
    assert!(
        ConfirmedPeer {
            peer_id: "invalid".to_owned(),
            ..saved
        }
        .validate()
        .is_none()
    );
}
