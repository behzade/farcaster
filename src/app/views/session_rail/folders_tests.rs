use super::*;
use crate::agents::Backend;
use crate::{app::session_folders::SessionFolder, sessions::DraftSession};
use gpui::AppContext as _;

fn draft(id: i64) -> ActiveSessionItem {
    let mut draft =
        DraftSession::with_id(Some(Backend::Pi), format!("draft-{id}"), "/project".into());
    draft.app_session_id = id;
    ActiveSessionItem::Draft(draft)
}

#[test]
fn folder_headers_follow_unfiled_sessions_and_keep_empty_folders() {
    let mut folders = SessionFolders {
        folders: vec![
            SessionFolder {
                id: 1,
                name: "Work".into(),
                ..Default::default()
            },
            SessionFolder {
                id: 2,
                name: "Empty".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    folders.assign(3, Some(1));
    let rows = folder_rows(vec![draft(3), draft(2), draft(1)], &folders);
    assert!(matches!(&rows[0], FolderRow::Session(item) if item.app_session_id() == 2));
    assert!(matches!(&rows[1], FolderRow::Session(item) if item.app_session_id() == 1));
    assert!(matches!(&rows[2], FolderRow::Header(header) if header.id == 1));
    assert!(matches!(&rows[3], FolderRow::Session(item) if item.app_session_id() == 3));
    assert!(matches!(&rows[4], FolderRow::Header(header) if header.id == 2));
    assert_eq!(rows.len(), 5);
}

#[test]
fn collapsed_folders_show_the_count_and_hide_their_chats() {
    let mut folders = SessionFolders {
        folders: vec![SessionFolder {
            id: 1,
            name: "Work".into(),
            collapsed: true,
            color: Some(3),
            ..Default::default()
        }],
        ..Default::default()
    };
    folders.assign(3, Some(1));
    let rows = folder_rows(vec![draft(3), draft(1)], &folders);
    assert!(matches!(&rows[0], FolderRow::Session(item) if item.app_session_id() == 1));
    let FolderRow::Header(header) = &rows[1] else {
        panic!("expected the folder header")
    };
    assert_eq!(header.color, Some(3));

    assert!(header.collapsed);
    assert_eq!(header.count, 1);
    assert_eq!(rows.len(), 2);
}

#[test]
fn folder_membership_survives_draft_submission_filtering_and_archive_restore() {
    use super::super::groups::session_rail_lists;
    use crate::sessions::{SessionSummary, UsageSummary};
    let mut folders = SessionFolders::default();
    folders.folders.push(SessionFolder {
        id: 1,
        name: "Work".into(),
        ..Default::default()
    });
    folders.assign(7, Some(1));
    let session = SessionSummary::from_cached(
        "persisted".into(),
        "/sessions/7.jsonl".into(),
        "/project".into(),
        "Session".into(),
        String::new(),
        String::new(),
        None,
        std::time::SystemTime::UNIX_EPOCH,
        0,
        UsageSummary::default(),
        false,
        false,
        String::new(),
    )
    .with_app_session_id(7);
    let ActiveSessionItem::Draft(mut draft) = draft(7) else {
        unreachable!()
    };
    draft.submitted = true;
    let promoted = session_rail_lists(std::slice::from_ref(&session), &[draft], None, &[]);
    let rows = folder_rows(promoted.active, &folders);
    assert!(matches!(&rows[0], FolderRow::Header(header) if header.id == 1));
    assert!(matches!(&rows[1], FolderRow::Session(item) if item.app_session_id() == 7));
    assert_eq!(rows.len(), 2);

    let filtered = session_rail_lists(
        std::slice::from_ref(&session),
        &[],
        Some(std::path::Path::new("/other")),
        &[],
    );
    assert!(filtered.active.is_empty());
    assert_eq!(folders.folder_for(7), Some(1));

    let mut archived = session.clone();
    archived.archived = true;
    let lists = session_rail_lists(&[archived], &[], None, &[]);
    assert_eq!(lists.archived.len(), 1);
    assert_eq!(folder_rows(lists.active, &folders).len(), 1);
    let restored = session_rail_lists(&[session], &[], None, &[]);
    assert!(
        matches!(&folder_rows(restored.active, &folders)[1], FolderRow::Session(item) if item.app_session_id() == 7)
    );
}

struct FolderDropHarness {
    received: std::rc::Rc<std::cell::Cell<Option<i64>>>,
}

impl gpui::Render for FolderDropHarness {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        let received = self.received.clone();
        let drag = super::DraggedSession {
            app_session_id: 7,
            kind: super::SessionRailKind::Project,
            title: "Session".into(),
            project: "Project".into(),
        };
        div().w(gpui::px(300.)).h(gpui::px(200.)).child(
            div()
                .id("outer-drop-area")
                .size_full()
                .can_drop(|_, _, _| false)
                .on_drop(|_: &super::DraggedSession, _, _| panic!("outer drop stole the session"))
                .child(
                    gpui::list(
                        gpui::ListState::new(2, gpui::ListAlignment::Top, gpui::px(0.)),
                        move |index, _, _| {
                            if index == 0 {
                                div()
                                    .id("source")
                                    .w_full()
                                    .h(gpui::px(40.))
                                    .on_drag(drag.clone(), |drag, _, _, cx| {
                                        cx.new(|_| drag.clone())
                                    })
                                    .child("Session")
                                    .into_any_element()
                            } else {
                                let received = received.clone();
                                super::folder_drop_target(
                                    div().id("folder").h(gpui::px(40.)).child("Work"),
                                    move |drag, _, _| received.set(Some(drag.app_session_id)),
                                )
                                .into_any_element()
                            }
                        },
                    )
                    .size_full(),
                ),
        )
    }
}

#[gpui::test]
fn folder_drop_accepts_session_across_header_width(cx: &mut gpui::TestAppContext) {
    use gpui::{MouseButton, point, px};
    cx.update(gpui_component::init);
    let received = std::rc::Rc::new(std::cell::Cell::new(None));
    let (_, cx) = cx.add_window_view(|_, _| FolderDropHarness {
        received: received.clone(),
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    for x in [15., 150., 285.] {
        received.set(None);
        cx.simulate_mouse_down(
            point(px(15.), px(15.)),
            MouseButton::Left,
            Default::default(),
        );
        cx.simulate_mouse_move(
            point(px(35.), px(15.)),
            Some(MouseButton::Left),
            Default::default(),
        );
        cx.simulate_mouse_move(
            point(px(x), px(60.)),
            Some(MouseButton::Left),
            Default::default(),
        );
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.simulate_mouse_up(point(px(x), px(60.)), MouseButton::Left, Default::default());
        assert_eq!(received.get(), Some(7), "drop at x={x}");
    }
}

#[test]
fn project_groups_include_filed_chats_and_preserve_membership() {
    let mut folders = SessionFolders::default();
    folders.create("Later".into(), Some(3));
    let rows = project_group_rows(
        vec![draft(3), draft(2), draft(1)],
        &Default::default(),
        &[],
        &Default::default(),
        crate::app::project::directory_label,
    );
    assert!(
        matches!(&rows[0], FolderRow::Project { path, .. } if path == std::path::Path::new("/project"))
    );
    for (row, id) in rows[1..].iter().zip([3, 2, 1]) {
        assert!(matches!(row, FolderRow::Session(item) if item.app_session_id() == id));
    }
    assert_eq!(rows.len(), 4);
    assert_eq!(folders.folders.len(), 1);
    let flat = folder_rows(vec![draft(3), draft(2)], &folders);
    assert!(matches!(&flat[0], FolderRow::Session(item) if item.app_session_id() == 2));
    assert_eq!(folders.folder_for(3), Some(1));
}

#[test]
fn project_group_collects_worktrees_without_changing_session_targets() {
    let source = PathBuf::from("/project");
    let linked = PathBuf::from("/elsewhere/worktree");
    let mut second = draft(2);
    if let ActiveSessionItem::Draft(d) = &mut second {
        d.project = linked.clone();
    }
    let rows = project_group_rows(
        vec![second, draft(1)],
        &Default::default(),
        &[],
        &[(linked.clone(), source.clone())].into(),
        crate::app::project::directory_label,
    );
    assert!(matches!(&rows[0],FolderRow::Project{path,count:2,..} if path==&source));
    assert!(matches!(&rows[1],FolderRow::Session(item) if item.project()==linked));
    assert_eq!(rows.len(), 3);
}

#[gpui::test]
fn project_grouping_defaults_to_flat_and_toggles_without_changing_folders(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::project_grouping_defaults_to_flat_and_toggles_without_changing_folders"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    assert!(!app.settings.group_sessions_by_project);
                    assert!(
                        !crate::app::persistence::open()
                            .expect("store")
                            .load_group_sessions_by_project()
                            .expect("load")
                    );
                    app.sessions.folders.create("Later".into(), Some(3));
                    let folders = serde_json::to_string(&app.sessions.folders).expect("folders");
                    for grouped in [false, true, false] {
                        if app.settings.group_sessions_by_project != grouped {
                            app.toggle_settings_project_groups(cx);
                        }
                        let rows = app.session_folder_rows(vec![draft(3), draft(2)]);
                        assert_eq!(
                            rows.iter()
                                .any(|row| matches!(row, FolderRow::Project { .. })),
                            grouped
                        );
                        assert_eq!(rows.iter().any(
                            |row| matches!(row, FolderRow::Header(header) if header.name == "Later")
                        ), !grouped);
                        assert_eq!(
                            serde_json::to_string(&app.sessions.folders).expect("folders"),
                            folders
                        );
                        assert_eq!(
                            crate::app::persistence::open()
                                .expect("reopen")
                                .load_group_sessions_by_project()
                                .expect("load"),
                            grouped
                        );
                    }
                })
            });
        },
    );
}

#[gpui::test]
fn saved_project_names_survive_archive_and_restore(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::saved_project_names_survive_archive_and_restore"
        ),
        cx,
        |cx, app, _, workspace| {
            let root = workspace.canonicalize().unwrap();
            let renamed = root.join("old-folder");
            let other = root.join("shared");
            crate::app::test_support::trusted_checkout(&renamed, "https://example.org/shared.git");
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.settings.group_sessions_by_project = true;
                    app.sessions.drafts = vec![
                        DraftSession::new(Some(Backend::Codex), "one".into(), 1, renamed, 1),
                        DraftSession::new(Some(Backend::Codex), "two".into(), 2, other, 2),
                    ];
                    app.load_project_defaults(cx);
                });
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let combined = "shared · old-folder";
                    for (archived, expected) in
                        [(false, combined), (true, "shared"), (false, combined)]
                    {
                        if app.sessions.drafts[1].archived != archived {
                            app.sessions.drafts[1].archived = archived;
                            app.notify_active_archive_change(None, Some("two"), cx);
                        }
                        let rows = app.prepared_active_rows(cx);
                        let FolderRow::Project { label, .. } = rows.rows[0].as_ref() else {
                            panic!("missing project header")
                        };
                        assert_eq!(label, expected);
                    }
                })
            });
        },
    );
}

#[test]
fn project_labels_use_the_shortest_unique_path_suffix() {
    let paths = [
        "/work/farcaster",
        "/work/team/api",
        "/home/team/api",
        "/web/api",
        "/",
        "/api",
    ]
    .map(Path::new);
    assert_eq!(
        crate::app::project::distinct_labels(
            paths
                .into_iter()
                .map(|path| (path, crate::app::project::directory_label(path)))
        ),
        [
            "farcaster",
            "work/team/api",
            "home/team/api",
            "web/api",
            "/",
            "/api"
        ]
    );
}

#[gpui::test]
fn reordering_project_rows_keeps_hidden_folder_assignments(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::reordering_project_rows_keeps_hidden_folder_assignments"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.drafts = [draft(3), draft(2)]
                        .into_iter()
                        .map(|item| {
                            let ActiveSessionItem::Draft(draft) = item else {
                                unreachable!()
                            };
                            draft
                        })
                        .collect();
                    app.sessions.folders.create("Later".into(), Some(3));
                    let folders = serde_json::to_string(&app.sessions.folders).expect("folders");
                    app.toggle_settings_project_groups(cx);
                    app.sessions.drop_target =
                        Some((2, crate::app::ui::primitives::ReorderPosition::After));
                    app.complete_session_row_drop(
                        &DraggedSession {
                            app_session_id: 3,
                            kind: SessionRailKind::Project,
                            title: "Session".into(),
                            project: "project".into(),
                        },
                        SessionRailKind::Project,
                        window,
                        cx,
                    );
                    assert!(app.sessions.order.position(2) > app.sessions.order.position(3));
                    assert_eq!(
                        serde_json::to_string(&app.sessions.folders).expect("folders"),
                        folders
                    );
                    app.toggle_settings_project_groups(cx);
                    let rows = app.session_folder_rows(vec![draft(2), draft(3)]);
                    assert!(
                        matches!(&rows[1], FolderRow::Header(header) if header.name == "Later")
                    );
                    assert!(
                        matches!(&rows[2], FolderRow::Session(item) if item.app_session_id() == 3)
                    );
                });
            });
        },
    );
}

#[gpui::test]
fn flat_group_title_clicks_toggle_chats_and_counts_in_both_modes(cx: &mut gpui::TestAppContext) {
    use gpui::{point, px, size};
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::flat_group_title_clicks_toggle_chats_and_counts_in_both_modes"
        ),
        cx,
        |cx, app, _, project| {
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.drafts = [draft(3), draft(2)]
                        .into_iter()
                        .map(|item| {
                            let ActiveSessionItem::Draft(draft) = item else {
                                unreachable!()
                            };
                            draft
                        })
                        .collect();
                    app.sessions
                        .folders
                        .create("A long folder title that will be clipped".into(), Some(3));
                    app.sessions.folders.assign(2, Some(1));
                    app.notify_session_rail(cx);
                })
            });
            for grouped in [false, true] {
                cx.update(|_, cx| {
                    app.update(cx, |app, cx| {
                        if app.settings.group_sessions_by_project != grouped {
                            app.toggle_settings_project_groups(cx);
                        }
                    })
                });
                for collapsed in [false, true, false] {
                    cx.update(|_, cx| {
                        let rows = app.read(cx).session_folder_rows(vec![draft(3), draft(2)]);
                        assert_eq!(rows.len(), if collapsed { 1 } else { 3 });
                        match &rows[0] {
                            FolderRow::Header(header) => {
                                assert_eq!(header.collapsed, collapsed);
                                assert_eq!(header.count, 2);
                            }
                            FolderRow::Project {
                                collapsed: folded,
                                count,
                                ..
                            } => {
                                assert_eq!(*folded, collapsed);
                                assert_eq!(*count, 2);
                            }
                            _ => panic!("expected a group header"),
                        }
                    });
                    cx.draw(
                        point(px(0.0), px(0.0)),
                        size(px(220.0), px(800.0)),
                        |_, cx| {
                            div()
                                .w(px(220.0))
                                .h(px(800.0))
                                .child(app.read(cx).views.session_rail.clone())
                        },
                    );
                    let title = cx.debug_bounds("session-group-title").expect("title");
                    let count = cx.debug_bounds("session-group-count").expect("count");
                    assert!(count.right() <= title.right());
                    if !collapsed {
                        let menu = cx
                            .debug_bounds("session-group-menu")
                            .expect("options button");
                        cx.simulate_click(menu.center(), Default::default());
                        cx.simulate_keystrokes("escape");
                        cx.update(|_, cx| {
                            assert_eq!(
                                app.read(cx)
                                    .session_folder_rows(vec![draft(3), draft(2)])
                                    .len(),
                                3
                            );
                        });
                    }
                    cx.simulate_click(title.center(), Default::default());
                }
                cx.update(|_, cx| {
                    let state = app.read(cx);
                    let rows = state.session_folder_rows(vec![draft(3)]);
                    assert_eq!(rows.len(), 1);
                    assert!(match &rows[0] {
                        FolderRow::Header(header) => header.count == 1,
                        FolderRow::Project { count, .. } => *count == 1,
                        _ => false,
                    });
                    if !grouped {
                        futures::executor::block_on(state.sessions.writer.flush())
                            .expect("folder changes saved");
                        let saved = crate::app::persistence::open()
                            .expect("store")
                            .load_session_folders()
                            .expect("folders");
                        assert!(saved.folders[0].collapsed);
                    }
                    assert_eq!(state.sessions.folders.folder_for(3), Some(1));
                    assert_eq!(state.project.path, project);
                });
            }
        },
    );
}
