use super::*;
use farcaster_pairing::{
    DeviceKey,
    sessions::{RemoteSession, SidebarItem},
};

fn group(name: &str, sessions: &[(&str, Option<u64>)]) -> MachineGroup {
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
                sidebar: None,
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
}

#[test]
fn flat_drawer_interleaves_machines_while_grouped_drawer_keeps_projects_together() {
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
            Entry::Project(0, 0),
            Entry::Session(0, 0),
            Entry::Session(1, 0),
            Entry::Session(0, 2),
            Entry::Project(0, 1),
            Entry::Session(0, 1),
            Entry::More,
        ]
    );
}

#[test]
fn drawer_separates_archived_pins_and_limits_moves_to_neighbors_on_the_same_desktop() {
    let mut groups = [
        group(
            "Desk",
            &[
                ("A", Some(40)),
                ("A", Some(30)),
                ("A", Some(10)),
                ("A", Some(50)),
                ("A", Some(60)),
            ],
        ),
        group("Laptop", &[("A", Some(20))]),
    ];
    for (index, session) in std::sync::Arc::make_mut(&mut groups[0].sessions)
        .iter_mut()
        .enumerate()
    {
        session.sidebar = Some(SidebarItem {
            position: index as u32,
            pin: matches!(index, 0 | 4).then_some(index as u32),
            working: (index == 3).then_some(0),
            archived: index == 4,
            ..Default::default()
        });
    }
    let entries = drawer_entries(&groups, false);
    assert_eq!(
        entries,
        [
            Entry::Section("Pinned", 1),
            Entry::Session(0, 0),
            Entry::Session(0, 1),
            Entry::Session(1, 0),
            Entry::Session(0, 2),
            Entry::Section("Working", 1),
            Entry::Working(0, 3),
            Entry::Section("Archived", 1),
            Entry::Archived(0, 4),
            Entry::More,
        ]
    );
    assert_eq!(
        move_targets(&entries, &groups, 2),
        [None, Some(groups[0].sessions[2].id)]
    );
    assert_eq!(
        move_targets(&entries, &groups, 4),
        [Some(groups[0].sessions[1].id), None]
    );
    for index in [1, 3, 6, 8] {
        assert_eq!(move_targets(&entries, &groups, index), [None; 2]);
    }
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
