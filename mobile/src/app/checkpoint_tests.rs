use super::*;
use farcaster_pairing::{DeviceKey, Peer};

#[test]
fn checkpoint_keeps_a_qualified_selection_and_parked_machines() {
    let directory = tempfile::tempdir().unwrap();
    let peer = || {
        ConfirmedPeer::from_peer(
            &Peer::new(
                DeviceKey::generate().public(),
                "192.168.1.2:7434".parse().unwrap(),
            )
            .unwrap(),
        )
    };
    let active = peer();
    let other = peer();
    let selected = MachineSessionId::new(active.peer_id, -9);
    let path = directory.path().join("replay.cbor");
    Checkpoint {
        authenticated_peer: Some(active.clone()),
        remote_session_id: Some(selected),
        machines: vec![super::super::machines::SavedMachine::new(other.clone())],
        ..Default::default()
    }
    .save(&path)
    .unwrap();

    let saved = Checkpoint::load(Some(&path));
    assert_eq!(saved.authenticated_peer, Some(active));
    assert_eq!(saved.remote_session_id, Some(selected));
    assert_eq!(saved.machines[0].peer, other);
}
