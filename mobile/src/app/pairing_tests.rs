use super::*;
use farcaster_pairing::{DeviceKey, Peer};

#[test]
fn restores_only_a_valid_lan_peer() {
    let id = DeviceKey::generate().public();
    let peer = Peer::new(id, "192.168.1.42:7433".parse().unwrap()).unwrap();
    let saved = ConfirmedPeer::from_peer(&peer);
    assert_eq!(saved.clone().validate(), Some(saved.clone()));
    assert!(
        ConfirmedPeer {
            addresses: vec!["8.8.8.8".parse().unwrap()],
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
    saved.add_address("10.0.1.8".parse().unwrap());
    saved.name = "Office".into();
    saved.alias = "Work".into();
    assert_eq!(saved.label(), "Work");
    assert_eq!(saved.manual_route("10.0.1.8").unwrap().id(), id);
    assert_eq!(saved.clone().validate(), Some(saved));
}

#[test]
fn manual_recovery_uses_the_paired_key_and_session_port() {
    let id = DeviceKey::generate().public();
    let saved =
        ConfirmedPeer::from_peer(&Peer::new(id, "192.168.1.42:7433".parse().unwrap()).unwrap());
    for input in [" 10.22.10.81 ", "10.22.10.81:7433", "10.22.10.81:7434"] {
        let route = saved.manual_route(input).unwrap();
        assert_eq!(route.id(), id);
        assert_eq!(route.address(), "10.22.10.81:7434".parse().unwrap());
    }
    for invalid in [
        "",
        "8.8.8.8",
        "255.255.255.255",
        "10.22.10.81:80",
        "10.22.10.999",
    ] {
        assert!(saved.manual_route(invalid).is_none());
    }
    assert_eq!(saved.addresses[0].to_string(), "192.168.1.42");
}

#[test]
fn returning_to_a_network_keeps_other_verified_addresses_across_restart() {
    let id = DeviceKey::generate().public();
    let mut saved =
        ConfirmedPeer::from_peer(&Peer::new(id, "192.168.1.42:7433".parse().unwrap()).unwrap());
    for last in 1..=5 {
        assert!(saved.add_address(format!("10.0.0.{last}").parse().unwrap()));
    }
    assert!(!saved.add_address("10.0.0.3".parse().unwrap()));
    let restored: ConfirmedPeer =
        serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
    assert_eq!(restored, saved);
    assert_eq!(restored.addresses.len(), 6);
}
