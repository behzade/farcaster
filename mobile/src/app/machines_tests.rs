use super::*;
use farcaster_pairing::{DeviceKey, Peer};

#[test]
fn shared_addresses_names_and_session_ids_do_not_merge_machines() {
    let machine = || {
        let peer = Peer::new(
            DeviceKey::generate().public(),
            "192.168.1.10:7433".parse().unwrap(),
        )
        .unwrap();
        let mut saved = Machine::new(ConfirmedPeer::from_peer(&peer)).saved;
        saved.peer.alias = "Desk".into();
        saved.selected = Some(super::super::checkpoint::SavedSession::Qualified(
            farcaster_pairing::sessions::MachineSessionId::new(peer.id(), 1),
        ));
        saved
    };
    let first = machine();
    let second = machine();
    let data = serde_json::to_vec(&[first.clone(), second.clone(), first.clone()]).unwrap();
    let parked = restore(serde_json::from_slice(&data).unwrap(), Some(&first.peer));
    assert_eq!(parked.len(), 1);
    assert_eq!(parked[0].saved.peer.peer_id, second.peer.peer_id);
    let selected = parked[0].saved.selected.unwrap();
    assert!(selected.resolve(first.peer.device_id().unwrap()).is_none());
    assert_eq!(
        selected
            .resolve(second.peer.device_id().unwrap())
            .unwrap()
            .local,
        1
    );
}

#[test]
fn delayed_keyboard_image_cannot_follow_a_session_number_across_machines() {
    use super::super::attachment::KeyboardTarget;
    use farcaster_pairing::sessions::MachineSessionId;

    let laptop = MachineSessionId::new(DeviceKey::generate().public(), 7);
    let desktop = MachineSessionId::new(DeviceKey::generate().public(), 7);
    let mut keyboard = KeyboardTarget::default();
    let paste = keyboard.set(Some(laptop));
    assert_eq!(keyboard.resolve(paste), Some(laptop));
    assert_eq!(keyboard.set(Some(laptop)), paste);

    let next = keyboard.set(Some(desktop));
    assert_eq!(keyboard.resolve(paste), None);
    assert_eq!(keyboard.resolve(next), Some(desktop));
    keyboard.set(None);
    keyboard.set(Some(laptop));
    assert_eq!(keyboard.resolve(paste), None);
    assert_eq!(keyboard.resolve(next), None);
}
