use super::*;
use farcaster_pairing::{
    DeviceKey,
    sessions::{MachineProjectId, ProjectLocations},
};

#[test]
fn project_identity_and_preferred_host_survive_different_checkout_paths() {
    let laptop = DeviceKey::generate().public();
    let desktop = DeviceKey::generate().public();
    let offline = DeviceKey::generate().public();
    let key = |machine, local, shared: bool| {
        project_key(&RemoteProject {
            id: MachineProjectId {
                machine,
                local: ProjectId([local; 16]),
            },
            label: "project".into(),
            updated_ms: None,
            locations: ProjectLocations {
                previous_ids: vec![],
                uid: ProjectId(if shared {
                    [7; 16]
                } else {
                    machine.as_bytes()[..16].try_into().unwrap()
                }),
                new_directory: false,
                mode_revision: 0,
                directories: vec![],
            },
        })
    };
    assert_eq!(key(laptop, 1, true), key(desktop, 2, true));
    assert_ne!(key(laptop, 1, false), key(desktop, 1, false));
    let hosts = [laptop, desktop];
    assert_eq!(
        preferred_machine(Some(desktop), Some(laptop), laptop, &hosts),
        desktop
    );
    assert_eq!(
        preferred_machine(Some(offline), Some(laptop), desktop, &hosts),
        laptop
    );
    assert_eq!(
        preferred_machine(None, Some(offline), desktop, &hosts),
        desktop
    );
}

#[test]
fn checkpoint_restores_the_original_launch_and_first_message_after_losing_a_reply() {
    let machine = DeviceKey::generate().public();
    let settings = LaunchSettings {
        key: [1; 16],
        directory: Some(ProjectId([2; 16])),
        backend: "opencode".into(),
        profile: Some("work".into()),
        provider: "example".into(),
        model: "selected".into(),
        effort: Some("high".into()),
        mode_revision: 8,
        new_directory: false,
    };
    let launch = SavedProjectLaunch {
        machine,
        expected_project: ProjectId([4; 16]),
        settings,
    };
    let mut state = super::super::checkpoint::Checkpoint::default();
    state.project_preferences.insert(
        "shared".into(),
        ProjectPreference {
            machine: Some(DeviceKey::generate().public()),
            launch: Some(launch),
            draft: "first message".into(),
            upload: Some([3; 16]),
            ..Default::default()
        },
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("checkpoint.cbor");
    state.save(&path).unwrap();
    let mut loaded = super::super::checkpoint::Checkpoint::load(Some(&path));
    let pref = loaded.project_preferences.remove("shared").unwrap();
    assert_eq!(pref.draft, "first message");
    assert_eq!(pref.upload, Some([3; 16]));
    let launch = pref.launch.unwrap();
    assert_eq!(launch.machine, machine);
    assert_eq!(launch.expected_project, ProjectId([4; 16]));
    assert_eq!(launch.settings.key, [1; 16]);
    assert_eq!(launch.settings.directory, Some(ProjectId([2; 16])));
    assert_eq!(launch.settings.mode_revision, 8);
    assert_eq!(launch.settings.model, "selected");
}

#[test]
fn promoting_a_project_keeps_both_first_messages_and_their_attachments() {
    let mut pref = ProjectPreference {
        draft: "new".into(),
        upload: Some([1; 16]),
        ..Default::default()
    };
    let old = ProjectPreference {
        draft: "original".into(),
        upload: Some([2; 16]),
        mode: Some((9, true)),
        ..Default::default()
    };
    pref.merge_previous(old);
    assert_eq!(pref.draft, "new");
    let owner = DeviceKey::generate().public();
    assert_eq!(pref.finish_draft(owner), Some([1; 16]));
    assert_eq!(pref.draft, "original");
    assert_eq!(pref.upload, Some([2; 16]));
    assert_eq!(pref.mode, Some((9, true)));
    assert_eq!(pref.finish_draft(owner), Some([2; 16]));
    assert!(!pref.has_draft());
}

#[test]
fn sending_typed_text_retains_an_untranscribed_recording() {
    let owner = DeviceKey::generate().public();
    let mut pref = ProjectPreference {
        draft: "typed".into(),
        recording: Some([7; 16]),
        ..Default::default()
    };
    assert_eq!(pref.finish_draft(owner), None);
    assert!(pref.draft.is_empty());
    assert_eq!(pref.recording, Some([7; 16]));
}
