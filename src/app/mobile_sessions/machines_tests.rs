use super::*;
use farcaster_pairing::DeviceKey;

#[test]
fn legacy_link_keeps_its_address_when_pairing_adds_another() {
    let base = tempfile::tempdir().unwrap();
    let id = DeviceKey::generate().public();
    let old = Ipv4Addr::new(192, 168, 1, 166);
    let new = Ipv4Addr::new(10, 22, 10, 81);
    let legacy = base.path().join(format!("machine-{id}"));
    fs::write(&legacy, format!("{old}:7434\n")).unwrap();
    assert_eq!(read_machine(base.path(), id).unwrap().addresses, [old]);

    let peer = Peer::new(id, SocketAddrV4::new(new, 7433)).unwrap();
    save_invite(base.path(), &peer).unwrap();
    let mut machine = read_machine(base.path(), id).unwrap();
    assert_eq!(machine.addresses, [old, new]);

    machine.set_address_enabled(old, false);
    write_machine(base.path(), id, &machine).unwrap();
    assert!(matches!(
        remember_address(base.path(), id, old),
        Err(Error::Denied)
    ));
    save_invite(
        base.path(),
        &Peer::new(id, SocketAddrV4::new(old, 7433)).unwrap(),
    )
    .unwrap();
    assert_eq!(
        read_machine(base.path(), id).unwrap().disabled_addresses,
        [old]
    );
    let discovered = Ipv4Addr::new(10, 22, 10, 82);
    remember_address(base.path(), id, discovered).unwrap();
    assert_eq!(
        read_machine(base.path(), id).unwrap().addresses,
        [old, new, discovered]
    );

    fs::remove_file(legacy).unwrap();
    assert!(remember_address(base.path(), id, new).is_err());
    assert!(read_machine(base.path(), id).is_err());
}
