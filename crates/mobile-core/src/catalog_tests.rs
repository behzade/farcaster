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
fn old_cached_drafts_default_to_active_and_both_catalog_formats_page_correctly() {
    let old: DrawerSession =
        serde_json::from_str(r#"{"project":"old","updated_ms":42}"#).expect("old draft");
    assert!(!old.archived && old.working.is_none() && old.pin.is_none());
    assert_eq!(next_catalog_offset(12, 8, true, None), Some(20));
    let size = CATALOG_PAGE_SIZE as u32;
    let counts = Some(SidebarCounts {
        active: size + 5,
        archived: 40,
        ..Default::default()
    });
    assert_eq!(
        next_catalog_offset(0, CATALOG_PAGE_SIZE + 40, true, counts),
        Some(size)
    );
    assert_eq!(next_catalog_offset(size, 5, false, counts), None);
}
