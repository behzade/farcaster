use super::*;
use farcaster_pairing::{
    DeviceKey,
    sessions::{MachineSessionId, RemoteSession},
};

#[test]
fn flat_drawer_interleaves_machines_while_grouped_drawer_keeps_projects_together() {
    let group = |name: &str, sessions: &[(&str, Option<u64>)]| {
        let machine = DeviceKey::generate().public();
        MachineGroup {
            key: machine.to_string(),
            name: name.to_owned(),
            status: "Online",
            active: name == "Desk",
            more: name == "Desk",
            sessions: sessions
                .iter()
                .enumerate()
                .map(|(i, (project, updated_ms))| RemoteSession {
                    id: MachineSessionId::new(machine, i as i64),
                    title: format!("Chat {i}"),
                    project: project.to_string(),
                    backend: "codex-cli".into(),
                    preview: String::new(),
                    draft: false,
                    running: false,
                    project_uid: Some(farcaster_pairing::sessions::ProjectId(
                        [project.as_bytes()[0]; 16],
                    )),
                    status: None,
                    updated_ms: *updated_ms,
                })
                .collect::<Vec<_>>()
                .into(),
        }
    };
    let groups = [
        group("Desk", &[("A", Some(30)), ("B", Some(10)), ("A", None)]),
        group("Laptop", &[("A", Some(20))]),
    ];
    assert_eq!(
        drawer_entries(&groups, false),
        [
            Entry::Session(0, 0),
            Entry::Session(1, 0),
            Entry::Session(0, 1),
            Entry::Session(0, 2),
            Entry::More,
        ]
    );
    assert_eq!(
        drawer_entries(&groups, true),
        [
            Entry::Machine(0),
            Entry::Project(0, 0),
            Entry::Session(0, 0),
            Entry::Session(0, 2),
            Entry::Project(0, 1),
            Entry::Session(0, 1),
            Entry::More,
            Entry::Machine(1),
            Entry::Project(1, 0),
            Entry::Session(1, 0),
        ]
    );
}

#[test]
fn drawer_titles_keep_their_text_direction() {
    assert_eq!(
        session_title_text("Fix search"),
        ("Fix search".into(), false)
    );
    assert_eq!(
        session_title_text("جستجو؟"),
        ("\u{200f}جستجو؟\u{200f}".into(), true)
    );
}
