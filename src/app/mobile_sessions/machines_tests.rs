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
        Err(Error::Io(error)) if error.to_string().contains("LAN address was disabled")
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

#[gpui::test]
fn verifying_a_relay_reports_local_pause_before_connecting(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::verifying_a_relay_reports_local_pause_before_connecting"
        ),
        cx,
        |_, _, _, _| {
            let base = directory().unwrap();
            let device = DeviceKey::generate().public();
            save_machine(&Peer::new(device, "192.168.10.2:7434".parse().unwrap()).unwrap())
                .unwrap();

            let verify = || {
                futures::executor::block_on(farcaster_pairing::run(verify_relay_offer(
                    device,
                    "https://relay.example.invalid/".into(),
                    Default::default(),
                )))
                .unwrap_err()
                .to_string()
            };
            relay_control::set_paused(&base, true).unwrap();
            assert!(verify().contains("Resume relay access on this desktop"));
            relay_control::set_paused(&base, false).unwrap();
            relay_control::set_peer_paused(&base, device, true).unwrap();
            assert!(verify().contains("Resume relay access for this machine"));
        },
    );
}
