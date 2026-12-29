use super::*;

fn row(position: u32, updated: u64) -> DrawerSession {
    DrawerSession {
        position: Some(position),
        updated_ms: Some(updated),
        ..Default::default()
    }
}

fn session(machine: u32, index: u32) -> DrawerEntry {
    DrawerEntry::Session { machine, index }
}

fn project(machine: u32, index: u32) -> DrawerEntry {
    DrawerEntry::Project { machine, index }
}

fn folder(machine: u32, index: u32) -> DrawerEntry {
    DrawerEntry::Folder { machine, index }
}

#[test]
fn drawer_keeps_each_desktops_rank_while_merging_hosts_and_local_drafts() {
    let desk = DrawerCatalog {
        sessions: vec![
            row(3, 10),
            row(2, 20),
            row(0, 40),
            row(1, 5),
            DrawerSession {
                draft: true,
                updated_ms: Some(1),
                ..Default::default()
            },
        ],
    };
    let laptop = DrawerCatalog {
        sessions: vec![row(0, 25), row(1, 15)],
    };
    let sections = drawer_order(vec![desk, laptop], false);
    assert_eq!(
        sections.active,
        [
            session(0, 4),
            session(0, 2),
            session(1, 0),
            session(1, 1),
            session(0, 3),
            session(0, 1),
            session(0, 0),
        ]
    );
}

#[test]
fn grouped_drawer_respects_project_positions_and_excludes_archived_chats() {
    let chats = vec![
        DrawerSession {
            working: Some(0),
            project: "A".into(),
            project_position: Some(1),
            ..row(0, 90)
        },
        DrawerSession {
            project: "B".into(),
            project_position: Some(0),
            ..row(1, 60)
        },
        DrawerSession {
            archived: true,
            ..row(2, 80)
        },
        DrawerSession {
            archived: true,
            ..row(3, 100)
        },
    ];
    let grouped = drawer_order(vec![DrawerCatalog { sessions: chats }], true);
    assert!(grouped.working.is_empty());
    assert_eq!(
        grouped.active,
        [project(0, 1), session(0, 1), project(0, 0), session(0, 0)]
    );
    assert_eq!(grouped.archived, [session(0, 3), session(0, 2)]);
}

#[test]
fn shared_project_ids_merge_but_equal_folder_names_on_two_hosts_do_not() {
    let catalogs = || {
        (0..2)
            .map(|_| DrawerCatalog {
                sessions: vec![DrawerSession {
                    project_uid: Some("uid".into()),
                    folder: Some("Inbox".into()),
                    folder_position: Some(0),
                    ..row(0, 10)
                }],
            })
            .collect()
    };
    assert_eq!(
        drawer_order(catalogs(), false).active,
        [folder(0, 0), session(0, 0), folder(1, 0), session(1, 0),]
    );
    assert_eq!(
        drawer_order(catalogs(), true).active,
        [project(0, 0), session(0, 0), session(1, 0),]
    );
}

#[test]
fn sections_page_independently() {
    let size = farcaster_pairing::sessions::CATALOG_PAGE_SIZE as u32;
    let counts = SidebarCounts {
        active: size + 5,
        archived: 40,
        ..Default::default()
    };
    assert_eq!(counts.next_offset(0), Some(size));
    assert_eq!(counts.next_offset(size), None);
    assert_eq!(counts.next_offset(u32::MAX), None);
}
