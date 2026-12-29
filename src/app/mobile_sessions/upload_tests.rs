use super::super::tests::chat;
use super::*;
use crate::projects::TrustChoice;

#[test]
fn rejects_broken_jpeg_before_saving_it() {
    let image = link::ImageAttachment::jpeg(&[0xff, 0xd8, 0xff, 0xd9]).unwrap();
    assert!(matches!(
        prepare("", vec![Upload::Image(image)]),
        Err("The phone sent an invalid image.")
    ));
}

#[test]
fn failed_snapshot_save_stops_preparation() {
    if crate::app::test_support::isolated_test_output(
        concat!(module_path!(), "::failed_snapshot_save_stops_preparation"),
        &[],
    )
    .is_some()
    {
        return;
    }
    let root = files::directory().unwrap();
    fs::create_dir_all(root.parent().unwrap()).unwrap();
    fs::write(root, b"not a directory").unwrap();
    let file = link::FileUpload::new("log.txt", b"evidence").unwrap();
    assert!(matches!(
        prepare("", vec![Upload::File(file)]),
        Err("Could not save the file on the paired device.")
    ));
}

#[gpui::test]
fn upload_rechecks_destination_trust_and_pairing_after_staging(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::upload_rechecks_destination_trust_and_pairing_after_staging"
        ),
        cx,
        |cx, app, runtime, project| {
            let device = DeviceKey::generate().public();
            let base = directory().unwrap();
            save_peer(
                &base,
                &Peer::new(device, "127.0.0.1:12345".parse().unwrap()).unwrap(),
            )
            .unwrap();
            let url = link::parse_relay_url("https://relay.example.com/")
                .unwrap()
                .unwrap();
            fs::write(base.join("relay-url"), url.as_str()).unwrap();
            let relay =
                RequestOrigin::Relay(url, relay_control::RelayControl::active(&base).unwrap());
            let mut row = chat(project, 42, false);
            row.harness = Backend::Pi;
            let request = || Request::Submit {
                target: SubmitTarget::Session(42),
                mode: Delivery::Queue,
                text: String::new(),
                id: [9; 16],
                attachments: vec![Upload::File(
                    link::FileUpload::new("log.txt", b"evidence").unwrap(),
                )],
            };
            while runtime.try_recv_command().is_some() {}
            for change in ["path", "trust", "backend", "relay", "pairing"] {
                crate::agents::apply_project_trust(row.harness, project, TrustChoice::TrustProject)
                    .unwrap();
                trust::apply(project, TrustChoice::TrustProject).unwrap();
                let result = cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        app.sessions.all = vec![row.clone()].into();
                        let Work::Upload(upload) =
                            app.prepare_mobile_request(device, request(), cx)
                        else {
                            panic!("expected an upload");
                        };
                        let origin = if change == "relay" {
                            relay.clone()
                        } else {
                            RequestOrigin::Lan
                        };
                        let Work::Launch(result) = upload.start(device, origin, cx) else {
                            panic!("expected an async result");
                        };
                        // No task can re-enter this entity until the update returns.
                        match change {
                            "path" => {
                                let mut moved = row.clone();
                                moved.path = project.join("another");
                                app.sessions.all = vec![moved].into();
                            }
                            "trust" => {
                                trust::apply(project, TrustChoice::DistrustProject).unwrap();
                            }
                            "backend" => {
                                crate::agents::apply_project_trust(
                                    row.harness,
                                    project,
                                    TrustChoice::DistrustProject,
                                )
                                .unwrap();
                            }
                            "relay" => {
                                relay_control::set_peer_paused(&base, device, true).unwrap();
                            }
                            "pairing" => {
                                forget_device(device).unwrap();
                            }
                            _ => unreachable!(),
                        }
                        result
                    })
                });
                cx.run_until_parked();
                assert!(
                    matches!(result.try_recv(), Ok(Response::Rejected(_))),
                    "{change}"
                );
                assert!(files::directory().unwrap().is_dir());
                assert!(runtime.try_recv_command().is_none());
            }
        },
    );
}
