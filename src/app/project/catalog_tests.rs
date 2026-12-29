use super::*;
use farcaster_pairing::Peer;

#[gpui::test]
fn groups_checkouts_by_project_across_local_and_cached_machines(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::groups_checkouts_by_project_across_local_and_cached_machines"
        ),
        cx,
        |cx, app, _, _| {
            let project = |id, name: &str, path: &str| ProjectCheckouts {
                uid: ProjectId([id; 16]),
                name: name.into(),
                default_path: path.into(),
                paths: vec![path.into()],
            };
            let peer = |address: &str| {
                Peer::new(
                    farcaster_pairing::DeviceKey::generate().public(),
                    address.parse().unwrap(),
                )
                .unwrap()
            };
            let laptop = peer("192.168.10.2:7434");
            let studio = peer("192.168.10.3:7434");
            let catalog = CheckoutCatalog {
                machine_name: "Laptop".into(),
                projects: vec![
                    project(1, "Shared", "/laptop/shared"),
                    project(2, "Remote only", "/laptop/remote-only"),
                    project(3, "Shared", "/laptop/other-project"),
                ],
            };
            crate::app::mobile_sessions::save_machine(&laptop).unwrap();
            cache_machine(laptop.id(), &catalog).unwrap();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    let local = CheckoutCatalog {
                        machine_name: "Desk".into(),
                        projects: vec![project(1, "Shared", "/desk/shared")],
                    };
                    let path = Path::new("/desk/shared");
                    app.project
                        .defaults
                        .insert(path.into(), "/desk/former".into());
                    app.project.remote_ids.insert(path.into(), [2; 16]);
                    app.project.remember_local_checkouts(&local);
                    assert_eq!(app.project.default_for(path), path);
                    assert_eq!(app.project.remote_ids[path], [2; 16]);
                    let settings = &mut app.project.catalog;
                    settings.local = Some(local);
                    settings.machines = cached_machines();
                    settings.machines.push(MachineCatalog {
                        device: studio.id(),
                        address: Some(*studio.address().ip()),
                        catalog: Some(CheckoutCatalog {
                            machine_name: "Studio".into(),
                            projects: vec![project(1, "Shared", "/studio/shared")],
                        }),
                        status: MachineStatus::Online,
                    });
                    settings.rebuild_rows();
                    assert_eq!(settings.rows.len(), 3);
                    let shared = &settings.rows[1];
                    assert_eq!(shared.uid, ProjectId([1; 16]));
                    assert_eq!(
                        shared
                            .machines
                            .iter()
                            .map(|m| (m.machine, m.label(), m.checkouts.default_path.as_str(),))
                            .collect::<Vec<_>>(),
                        [
                            (None, "Desk · This machine".into(), "/desk/shared"),
                            (
                                Some(laptop.id()),
                                "Laptop · Last seen".into(),
                                "/laptop/shared"
                            ),
                            (Some(studio.id()), "Studio".into(), "/studio/shared"),
                        ],
                    );
                    assert!(shared.matches("/laptop/shared"));
                    assert!(settings.rows[0].matches("remote only"));
                    assert_eq!(settings.rows[0].machines[0].machine, Some(laptop.id()));
                    assert_eq!(settings.machine_problems(), ["Unavailable: Laptop"]);
                    settings.machines[0].status = MachineStatus::Incompatible(Update::Server);
                    settings.rebuild_rows();
                    assert_eq!(
                        settings.machine_problems(),
                        ["Update Farcaster on Laptop to connect."]
                    );
                    assert_eq!(
                        settings.rows[0].machines[0].label(),
                        "Laptop · Update required"
                    );
                    assert!(!settings.rows[0].machines[0].is_online());
                    settings.machines[0].status = MachineStatus::Incompatible(Update::Client);
                    assert_eq!(
                        settings.machine_problems(),
                        ["Update Farcaster here to connect to Laptop."]
                    );
                    crate::app::mobile_sessions::forget_device(laptop.id()).unwrap();
                    cache_machine(laptop.id(), &catalog).unwrap();
                    assert!(
                        !directory()
                            .unwrap()
                            .join(format!("checkouts-{}.cbor", laptop.id()))
                            .exists()
                    );
                    app.remove_project_catalog_machine(laptop.id());
                    assert_eq!(app.project.catalog.rows.len(), 1);
                    assert_eq!(app.project.catalog.rows[0].machines.len(), 2);
                    assert!(cached_machines().is_empty());
                });
            });
        },
    );
}
