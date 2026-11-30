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

#[test]
fn legacy_peer_keeps_its_public_id_when_the_name_and_route_change() {
    let id = DeviceKey::generate().public();
    let mut saved: ConfirmedPeer = serde_json::from_value(
        serde_json::json!({"host":"192.168.1.2:7433","peer_id":id.to_string()}),
    )
    .unwrap();
    saved.host = "10.0.1.8:7434".into();
    saved.name = "Office".into();
    saved.alias = "Work".into();
    assert_eq!(saved.label(), "Work");
    assert_eq!(saved.route().unwrap().id(), id);
    assert_eq!(saved.clone().validate(), Some(saved));
}
