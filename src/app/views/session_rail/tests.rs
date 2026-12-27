use crate::agents::Backend;
use crate::runtime::RunStatus;
use gpui::px;
use std::{path::PathBuf, time::SystemTime};

use super::{
    ActiveSessionItem, SessionRailItem, SessionRailKind, clamped_session_rail_width,
    first_unsubmitted_draft,
    hover::session_tooltip_lines,
    minimal_row_splice, numbered_session_items,
    rendering::{archived_panel_rows, archived_panel_slot},
    rows::run_status_visual,
    session_accessible_label,
};
use crate::{
    app::session_folders::{SessionFolder, SessionFolders},
    app::ui::assets::AppIcon,
    app::ui::primitives::{Panel, panel_bounds},
    app::ui::theme::theme,
    sessions::{DraftSession, SessionSummary, UsageSummary},
};

#[test]
fn numbers_follow_visible_order_and_skip_unsubmitted_drafts() {
    let mut first_draft =
        DraftSession::with_id(Some(Backend::Pi), "first".into(), PathBuf::from("/project"));
    first_draft.app_session_id = 12;
    let mut second_draft = DraftSession::with_id(
        Some(Backend::Pi),
        "second".into(),
        PathBuf::from("/project"),
    );
    second_draft.app_session_id = 11;
    let mut submitted = DraftSession::with_id(
        Some(Backend::Pi),
        "submitted".into(),
        PathBuf::from("/project"),
    );
    submitted.app_session_id = 10;
    submitted.submitted = true;
    let persisted = item("persisted", 9, "/other", SessionRailKind::Project, false);
    let filed = item("filed", 7, "/other", SessionRailKind::Project, false);
    let rows = vec![
        ActiveSessionItem::Draft(first_draft),
        ActiveSessionItem::Draft(second_draft),
        ActiveSessionItem::Draft(submitted),
        ActiveSessionItem::Session(persisted),
        ActiveSessionItem::Session(filed),
    ];
    let mut folders = SessionFolders {
        folders: vec![
            SessionFolder {
                id: 1,
                name: "Project".into(),
                ..Default::default()
            },
            SessionFolder {
                id: 2,
                name: "Later".into(),
                ..Default::default()
            },
            SessionFolder {
                id: 3,
                name: "Empty".into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    folders.assign(12, Some(1));
    folders.assign(10, Some(1));
    folders.assign(9, Some(2));
    folders.assign(7, Some(1));

    let visible = super::folders::folder_rows(rows.clone(), &folders)
        .into_iter()
        .filter_map(|row| match row {
            super::folders::FolderRow::Session(item) => Some(*item),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        first_unsubmitted_draft(&rows).map(|draft| draft.id.as_str()),
        Some("first")
    );
    assert_eq!(
        numbered_session_items(&visible)
            .iter()
            .map(|item| item.app_session_id())
            .collect::<Vec<_>>(),
        [10, 7, 9]
    );
}

#[test]
fn session_numbers_stop_at_nine() {
    let rows = (1..=12)
        .map(|index| {
            ActiveSessionItem::Session(item(
                &format!("chat-{index}"),
                index,
                "/project",
                SessionRailKind::Project,
                false,
            ))
        })
        .collect::<Vec<_>>();
    let numbered = numbered_session_items(&rows);
    assert_eq!(numbered.len(), 9);
    assert_eq!(numbered[8].app_session_id(), 9);
}

#[gpui::test]
fn zero_shortcut_selects_first_unsubmitted_draft(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::zero_shortcut_selects_first_unsubmitted_draft"
        ),
        cx,
        |cx, app, _, project| {
            let drafts = [(30, true), (20, false), (10, false)].map(|(id, submitted)| {
                let mut draft =
                    DraftSession::with_id(Some(Backend::Pi), format!("draft-{id}"), project.into());
                draft.app_session_id = id;
                draft.submitted = submitted;
                draft
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.drafts = drafts.to_vec();
                    app.sessions.order = crate::sessions::SessionOrder::from_legacy(&[30, 20, 10]);
                    app.sessions.selected_draft = Some("draft-10".into());
                    app.navigation.chat.focus.focus(window, cx);
                    cx.notify();
                });
                window.draw(cx).clear(cx);
            });
            cx.simulate_keystrokes(&crate::app::ui::keybindings::application_key("0"));
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx).sessions.selected_draft.as_deref(),
                    Some("draft-20")
                );
            });
        },
    );
}

#[gpui::test]
fn typing_updates_the_visible_draft_without_renaming_it(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::typing_updates_the_visible_draft_without_renaming_it"
        ),
        cx,
        |cx, app, _, project| {
            crate::app::project::trust::apply(project, crate::projects::TrustChoice::TrustProject)
                .expect("trust test project");
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.new_session(project.into(), window, cx);
                });
                window.draw(cx).clear(cx);
            });
            let title = cx.debug_bounds("workspace-session-title").unwrap();
            cx.simulate_input("Fix rail");
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert!(cx.debug_bounds("draft-row:Fix rail").is_some());
            assert!(
                cx.debug_bounds("workspace-session-title")
                    .unwrap()
                    .size
                    .width
                    < title.size.width
            );
            cx.simulate_input("\nMore");
            cx.update(|window, cx| {
                let app = app.read(cx);
                let draft = app
                    .sessions
                    .drafts
                    .iter()
                    .find(|draft| Some(&draft.id) == app.sessions.selected_draft.as_ref())
                    .expect("selected draft");
                assert!(draft.title.is_none());
                app.navigation.search_focus.clone().focus(window, cx);
            });
            cx.simulate_input("more");
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert!(cx.debug_bounds("draft-row:Fix rail").is_some());
            cx.simulate_input("z");
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert!(cx.debug_bounds("draft-row:Fix rail").is_none());
        },
    );
}

#[gpui::test]
fn row_actions_distinguish_drafts_from_submitted_chats(cx: &mut gpui::TestAppContext) {
    use gpui::{IntoElement as _, ParentElement as _, Styled as _};
    struct RowHarness {
        app: gpui::WeakEntity<crate::app::FarcasterApp>,
        selected: bool,
        draft: bool,
        submitted: bool,
        archived: bool,
        grouped: bool,
    }
    impl gpui::Render for RowHarness {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            let row = if self.draft {
                let mut draft =
                    DraftSession::with_id(Some(Backend::Pi), "draft".into(), "/project".into());
                draft.app_session_id = 1;
                draft.submitted = self.submitted;
                super::draft_row::DraftRow::new(
                    &draft,
                    super::draft_row::DraftRowInput {
                        selected: self.selected,
                        status: if self.submitted {
                            RunStatus::Working
                        } else {
                            RunStatus::Draft
                        },
                        archived: self.archived,
                        drop_position: None,
                        layout: super::rows::RowLayout {
                            grouped: self.grouped && !self.archived,
                            ..Default::default()
                        },
                    },
                    self.app.clone(),
                )
                .into_any_element()
            } else {
                let kind = if self.archived {
                    SessionRailKind::Archived
                } else {
                    SessionRailKind::Project
                };
                let mut input = super::rows::SessionRowInput::standard(
                    self.selected,
                    (!self.archived).then_some(RunStatus::Working),
                );
                input.layout.grouped = self.grouped && !self.archived;
                super::rows::SessionRow::new(
                    item("chat", 1, "/project", kind, false),
                    input,
                    self.app.clone(),
                )
                .into_any_element()
            };
            gpui::div().w(px(332.0)).h(px(90.0)).child(row)
        }
    }
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::row_actions_distinguish_drafts_from_submitted_chats"
        ),
        cx,
        |cx, app, _, _| {
            for (draft, submitted) in [(false, true), (true, false), (true, true)] {
                for (grouped, selected) in [(false, false), (false, true), (true, false)] {
                    for archived in [false, true] {
                        cx.update(|window, cx| {
                            window.replace_root(cx, |_, _| RowHarness {
                                app: app.downgrade(),
                                selected,
                                draft,
                                submitted,
                                archived,
                                grouped,
                            });
                            window.draw(cx).clear(cx);
                        });
                        assert_eq!(
                            cx.debug_bounds("session-delete-action").is_some(),
                            !submitted && !archived,
                            "draft={draft}, submitted={submitted}, grouped={grouped}, archived={archived}"
                        );
                        assert_eq!(
                            cx.debug_bounds("session-archive-action").is_some(),
                            submitted || archived
                        );
                        assert_eq!(
                            cx.debug_bounds("session-archived-options").is_some(),
                            archived
                        );
                        assert_eq!(
                            cx.debug_bounds("session-status-glyph").is_some(),
                            draft || !archived
                        );
                        let age = cx.debug_bounds("session-age").expect("age");
                        let metadata = cx.debug_bounds("session-metadata").expect("metadata");
                        assert!(age.bottom() <= metadata.bottom());
                        assert!(age.right() <= metadata.right());
                        let action = if submitted || archived {
                            "session-archive-action"
                        } else {
                            "session-delete-action"
                        };
                        let slots = [
                            action,
                            "session-status-glyph",
                            "session-archived-options",
                            "session-status-label",
                            "session-pin-1",
                        ];
                        let bounds = slots.map(|selector| cx.debug_bounds(selector));
                        let [action, glyph, options, label, pin] = bounds;
                        let action = action.expect("row action");
                        assert!(metadata.right() <= action.left());
                        if let Some(glyph) = glyph {
                            assert_eq!(action.center(), glyph.center());
                            let label = label.expect("status label");
                            assert!(metadata.right() <= label.left());
                            assert!(label.right() <= action.left());
                        }
                        if let Some(options) = options {
                            assert!(
                                metadata.right() <= options.left()
                                    && options.right() <= action.left()
                            );
                        }
                        let title = cx.debug_bounds("session-title").expect("session title");
                        assert_eq!(pin.is_some(), !archived);
                        if let Some(pin) = pin {
                            assert_eq!(pin.center().x, action.center().x);
                            assert_eq!(pin.center().y, title.center().y);
                        }
                        cx.simulate_mouse_move(action.center(), None, gpui::Modifiers::default());
                        cx.update(|window, cx| {
                            window.draw(cx).clear(cx);
                            let quads = window.painted_quads();
                            let fill = quads
                                .iter()
                                .find(|q| {
                                    q.bounds
                                        .contains(&title.center().scale(window.scale_factor()))
                                })
                                .expect("hovered row")
                                .background;
                            for control in std::iter::once(action).chain(pin) {
                                let bounds = control.scale(window.scale_factor());
                                let button = quads
                                    .iter()
                                    .find(|q| q.bounds == bounds)
                                    .expect("visible row action");
                                assert_eq!(button.background, fill);
                            }
                        });
                        assert_eq!(
                            slots.map(|selector| cx.debug_bounds(selector)),
                            bounds,
                            "hover must not shift columns"
                        );
                        for _ in 0..3 {
                            cx.update(|window, cx| {
                                window.focus_next(cx);
                                window.draw(cx).clear(cx);
                            });
                            assert_eq!(cx.debug_bounds("session-title").unwrap(), title);
                            assert_eq!(
                                slots.map(|selector| cx.debug_bounds(selector)),
                                bounds,
                                "keyboard focus must not shift the row"
                            );
                        }
                    }
                }
            }
        },
    );
}

#[test]
fn minimal_row_reconciliation_preserves_equal_prefix_and_suffix() {
    let current = ["one", "two", "three"].into_iter().collect();

    assert_eq!(minimal_row_splice(&current, &["one", "two", "three"]), None);
    assert_eq!(
        minimal_row_splice(&current, &["one", "changed", "three"]),
        Some((1..2, 1))
    );
    assert_eq!(
        minimal_row_splice(&current, &["one", "two", "three", "four"]),
        Some((3..3, 1))
    );
    assert_eq!(minimal_row_splice(&current, &["three"]), Some((0..2, 0)));
}

#[test]
fn the_archive_panel_opens_at_five_rows_and_stops_at_the_room_it_was_given() {
    let room = theme().size(700.0);
    let bounds = panel_bounds(room, archived_panel_slot(100, false));
    let header = f32::from(Panel::header_height());
    let row = f32::from(super::session_row_height());
    assert_eq!(f32::from(bounds.height), header + row * 5.0);
    assert_eq!(f32::from(bounds.min_height), header + row);
    assert_eq!(bounds.max_height, room);
}

#[test]
fn the_archive_panel_shows_one_whole_row_at_its_minimum_size() {
    let bounds = panel_bounds(theme().size(700.0), archived_panel_slot(100, false));
    assert_eq!(archived_panel_rows(bounds.min_height), 1);
    assert_eq!(archived_panel_rows(bounds.height), 5);
    assert!(archived_panel_rows(bounds.max_height) > 5);
}

#[test]
fn the_archive_panel_bounds_stay_valid_without_archived_chats() {
    for room in [px(0.0), theme().layout.folders_min, theme().size(600.0)] {
        for collapsed in [false, true] {
            let bounds = panel_bounds(room, archived_panel_slot(0, collapsed));
            assert!(bounds.min_height <= bounds.max_height);
            assert!(bounds.height >= bounds.min_height);
            assert!(bounds.height <= bounds.max_height);
        }
    }
}

#[test]
fn session_rail_resize_stays_within_design_bounds() {
    assert_eq!(
        clamped_session_rail_width(100.0),
        theme().layout.session_rail_min
    );
    assert_eq!(clamped_session_rail_width(286.0), theme().size(286.0));
    assert_eq!(
        clamped_session_rail_width(500.0),
        theme().layout.session_rail_max
    );
}

#[test]
fn session_states_use_semantic_icons() {
    assert_eq!(
        run_status_visual(RunStatus::Draft).map(|(icon, _)| icon),
        Some(AppIcon::PencilSimple)
    );
    assert_eq!(
        run_status_visual(RunStatus::Done).map(|(icon, _)| icon),
        Some(AppIcon::CheckCircle)
    );
    assert_eq!(
        run_status_visual(RunStatus::Working).map(|(icon, _)| icon),
        Some(AppIcon::SpinnerGap)
    );
    assert_eq!(
        run_status_visual(RunStatus::NeedsInput).map(|(icon, _)| icon),
        Some(AppIcon::WarningCircle)
    );
    assert_eq!(
        run_status_visual(RunStatus::Retrying).map(|(icon, _)| icon),
        Some(AppIcon::Repeat)
    );
    assert_eq!(
        run_status_visual(RunStatus::Waiting).map(|(icon, _)| icon),
        Some(AppIcon::Hourglass)
    );
    assert_eq!(
        run_status_visual(RunStatus::Invalid).map(|(icon, _)| icon),
        None
    );
}

#[test]
fn session_accessible_name_contains_state_and_relative_time() {
    assert_eq!(
        session_accessible_label("Fix grouping", "Working", "2m"),
        "Resume session: Fix grouping. State: Working. Updated 2m"
    );
}

pub(super) fn item(
    id: &str,
    app_session_id: i64,
    project: &str,
    kind: SessionRailKind,
    is_running: bool,
) -> SessionRailItem {
    SessionRailItem {
        session: SessionSummary::from_cached(
            id.into(),
            PathBuf::from(format!("/{id}.jsonl")),
            PathBuf::from(project),
            id.into(),
            String::new(),
            String::new(),
            None,
            if is_running {
                SystemTime::now()
            } else {
                SystemTime::UNIX_EPOCH
            },
            0,
            UsageSummary::default(),
            kind == SessionRailKind::Archived,
            is_running,
            String::new(),
        )
        .with_app_session_id(app_session_id),
        kind,
    }
}

#[test]
fn tooltips_report_model_effort_and_direct_subagent_counts() {
    let mut modelled = item("modelled", 1, "/project", SessionRailKind::Project, false);
    modelled.session.model = Some(("anthropic".into(), "claude-opus-4-5".into()));
    modelled.session.thinking_level = Some("high".into());
    let lines = session_tooltip_lines(&modelled.session, 1);
    assert!(
        lines
            .iter()
            .any(|line| line == "Model: anthropic / claude-opus-4-5")
    );
    assert!(lines.iter().any(|line| line == "Effort: High"));
    assert!(lines.iter().any(|line| line == "Subagents: 1 subagent"));

    let mut parent = item("parent", 2, "/project", SessionRailKind::Project, false);
    parent.session.parent_session = Some("root".into());
    let mut other = item("other", 3, "/project", SessionRailKind::Project, false);
    other.session.parent_session = Some("root".into());
    let sessions = vec![
        item("root", 0, "/project", SessionRailKind::Project, false).session,
        parent.session,
        other.session,
    ];

    let catalog = crate::sessions::SessionCatalog::from(sessions);
    let count = catalog.child_count(&catalog[0]);

    assert_eq!(count, 2);
    assert!(
        session_tooltip_lines(&catalog[0], count)
            .iter()
            .any(|line| line == "Subagents: 2 subagents")
    );
}

#[test]
fn direct_worker_counts_do_not_merge_profile_copies() {
    let mut first = item("same", 1, "/project", SessionRailKind::Project, false).session;
    first.path = "/first/same.jsonl".into();
    first.profile_id = Some("first".into());
    let mut second = first.clone();
    second.app_session_id = 2;
    second.path = "/second/same.jsonl".into();
    second.profile_id = Some("second".into());
    let mut child = item("child", 3, "/project", SessionRailKind::Project, false).session;
    child.parent_session = Some("same".into());
    child.profile_id = first.profile_id.clone();
    child.parent_app_session_id = Some(second.app_session_id);
    let catalog = crate::sessions::SessionCatalog::from(vec![first.clone(), second.clone(), child]);
    assert_eq!(catalog.child_count(&first), 0);
    assert_eq!(catalog.child_count(&second), 1);
}

#[test]
fn profile_copies_keep_distinct_list_and_navigation_keys_when_reordered() {
    for kind in [SessionRailKind::Project, SessionRailKind::Archived] {
        let mut first = item("same-native", 41, "/project", kind, false);
        first.session.profile_id = Some("first".into());
        first.session.path = "/profiles/first/session".into();
        let mut second = first.clone();
        second.session.app_session_id = 84;
        second.session.profile_id = Some("second".into());
        second.session.path = "/profiles/second/session".into();
        let rows = [first, second];
        let keys = rows.each_ref().map(|row| {
            let key = super::session_item_identity(row);
            assert_eq!(
                super::active_item_identity(&ActiveSessionItem::Session(row.clone())),
                key
            );
            key
        });
        assert_ne!(keys[0], keys[1]);
        let reordered = [keys[1].clone(), keys[0].clone()];
        assert_eq!(
            minimal_row_splice(&keys.iter().cloned().collect(), &reordered),
            Some((0..2, 2))
        );
        let list = gpui::ListState::new(2, gpui::ListAlignment::Top, px(0.0));
        let current = std::cell::RefCell::new(keys.iter().cloned().collect());
        super::reconcile_list_rows(&list, &current, reordered.to_vec());
        assert_eq!(*current.borrow(), reordered.to_vec());
    }
}

#[test]
fn unbound_rail_keys_keep_locator_scope_and_bound_keys_survive_metadata_changes() {
    let mut first = item(
        "same-native",
        0,
        "/project",
        SessionRailKind::Project,
        false,
    )
    .session;
    let mut other = first.clone();
    other.profile_id = Some("custom".into());
    assert_ne!(
        super::session_row_identity(&first),
        super::session_row_identity(&other)
    );
    other = first.clone();
    other.harness = Backend::Codex;
    assert_ne!(
        super::session_row_identity(&first),
        super::session_row_identity(&other)
    );
    other = first.clone();
    other.path = "/other/session".into();
    assert_ne!(
        super::session_row_identity(&first),
        super::session_row_identity(&other)
    );
    let unbound = super::session_row_identity(&first);
    first.app_session_id = 41;
    assert_ne!(unbound, super::session_row_identity(&first));
    other = first.clone();
    other.path = "/renamed/session".into();
    other.title = "Renamed".into();
    assert_eq!(
        super::session_row_identity(&first),
        super::session_row_identity(&other)
    );
}

#[gpui::test]
fn folders_can_be_created_from_the_menu_without_displacing_the_archive(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::folders_can_be_created_from_the_menu_without_displacing_the_archive"
        ),
        cx,
        |cx, app, _, _| {
            let draw = |cx: &mut gpui::VisualTestContext| {
                cx.update(|window, cx| window.draw(cx).clear(cx))
            };
            cx.simulate_resize(gpui::size(px(1240.), px(820.)));
            draw(cx);
            let archive = cx.debug_bounds("archive-card").unwrap();
            let footer = cx.debug_bounds("session-sidebar-footer").unwrap();
            assert!(archive.bottom() < footer.top());
            assert!(cx.debug_bounds("new-folder-row").is_none());
            let menu = cx.debug_bounds("session-view-menu").unwrap();
            cx.simulate_click(menu.center(), Default::default());
            cx.simulate_keystrokes("down down down enter");
            draw(cx);
            let input = cx
                .debug_bounds("new-folder-row")
                .expect("folder name field");
            assert!(input.bottom() < archive.top());
            cx.simulate_keystrokes("a b c enter");
            draw(cx);
            cx.update(|_, cx| {
                let folders = &app.read(cx).sessions.folders.folders;
                assert_eq!(folders.len(), 1);
                assert_eq!(folders[0].name, "abc");
            });
            assert!(cx.debug_bounds("new-folder-row").is_none());
            assert_eq!(cx.debug_bounds("archive-card"), Some(archive));
            cx.simulate_click(archive.center(), Default::default());
            draw(cx);
            let expanded = cx.debug_bounds("archive-card").unwrap();
            assert!(expanded.top() < archive.top());
            assert_eq!(expanded.bottom(), archive.bottom());
            assert_eq!(cx.debug_bounds("session-sidebar-footer"), Some(footer));
        },
    );
}

#[gpui::test]
fn sidebar_gear_opens_settings_without_the_action_picker(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::sidebar_gear_opens_settings_without_the_action_picker"
        ),
        cx,
        |cx, app, _, _| {
            cx.simulate_resize(gpui::size(px(1440.0), px(900.0)));
            cx.update(|window, cx| {
                window.activate_window();
                window.draw(cx).clear(cx);
                assert!(
                    app.read(cx).views.panel_space.unwrap() > px(100.0),
                    "archive sizing must use the list area, not the footer height"
                );
            });
            let gear = cx
                .debug_bounds("sidebar-settings-control")
                .expect("Settings control");
            assert_eq!(
                gear.size.width,
                theme().controls.icon_button,
                "keep the full hit area"
            );
            cx.simulate_click(gear.center(), Default::default());
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert!(
                    app.overlays.view.settings,
                    "gear should open Settings directly"
                );
                assert!(
                    app.navigation.picker.is_none(),
                    "gear should not open the action picker"
                );
            });
        },
    );
}

#[gpui::test]
fn sidebar_relay_opens_above_the_footer_and_can_pause_all(cx: &mut gpui::TestAppContext) {
    use crate::app::mobile_sessions::{RelayStatus, saved_relay_url};

    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::sidebar_relay_opens_above_the_footer_and_can_pause_all"
        ),
        cx,
        |cx, app, _, _| {
            cx.simulate_resize(gpui::size(px(1440.0), px(900.0)));
            let url = "https://relay.example.com/";
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.set_session_relay(url, cx).unwrap());
                assert_eq!(app.read(cx).relay_status(), RelayStatus::Idle);
                window.draw(cx).clear(cx);
            });

            let footer = cx.debug_bounds("session-sidebar-footer").unwrap();
            let settings = cx.debug_bounds("sidebar-settings-control").unwrap();
            let accounts = cx.debug_bounds("accounts-trigger").unwrap();
            let led = cx.debug_bounds("sidebar-relay-control").unwrap();
            assert_eq!(led.size, settings.size);
            assert_eq!(led.center().y, settings.center().y);
            assert!(led.left() >= accounts.right());
            assert!(led.right() < settings.left());
            assert!(settings.right() <= footer.right());
            assert!(cx.debug_bounds("workspace-relay").is_none());

            cx.simulate_click(led.center(), Default::default());
            cx.update(|window, cx| {
                assert_eq!(app.read(cx).relay_status(), RelayStatus::Idle);
                window.draw(cx).clear(cx);
            });
            let panel = cx.debug_bounds("sidebar-relay-panel").unwrap();
            assert!(panel.bottom() <= led.top());
            assert!(panel.left() >= px(0.0));
            assert!(led.right() <= panel.right() && panel.right() <= footer.right());

            for status in [RelayStatus::Paused, RelayStatus::Idle] {
                let pause = cx.debug_bounds("relay-pause-all").unwrap();
                cx.simulate_click(pause.center(), Default::default());
                cx.update(|window, cx| {
                    assert_eq!(app.read(cx).relay_status(), status);
                    assert_eq!(saved_relay_url().unwrap().unwrap().as_str(), url);
                    window.draw(cx).clear(cx);
                });
            }
        },
    );
}

#[gpui::test]
fn status_shortcut_finds_hidden_questions_and_tracks_answers(cx: &mut gpui::TestAppContext) {
    use crate::{agent_activity::SessionStatusRecord, runtime::RuntimeEvent};
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::status_shortcut_finds_hidden_questions_and_tracks_answers"
        ),
        cx,
        |cx, app, runtime, project| {
            cx.simulate_resize(gpui::size(px(1400.), px(900.)));
            let active = SessionRailKind::Project;
            let name = project.to_str().expect("test project path");
            let request = item("Beta", 11, name, active, false).session;
            let other = item("Second", 12, "/other", active, false).session;
            let failed = item("Failed", 13, name, active, false).session;
            let archived = item("Old", 14, name, SessionRailKind::Archived, false).session;
            let send = |session: &SessionSummary, status, detail: Option<&str>| {
                runtime.send_event(RuntimeEvent::SessionStatus {
                    target: crate::sessions::session_target(&session.path),
                    record: Some(SessionStatusRecord::for_row(session)),
                    session: Some(session.path.clone()),
                    status,
                    detail: detail.map(Into::into),
                });
            };
            let draw = |cx: &mut gpui::VisualTestContext| {
                cx.update(|_, cx| app.update(cx, |app, cx| app.drain_runtime(cx)));
                cx.update(|window, cx| window.draw(cx).clear(cx));
            };
            for grouped in [false, true] {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.workspace.session_rail_hidden = false;
                        app.begin_session_rail_resize(px(330.), cx);
                        app.update_session_rail_resize(px(0.), cx);
                        app.finish_session_rail_resize(cx);
                        app.sessions.drafts.clear();
                        app.sessions.selected_draft = None;
                        app.sessions.all = vec![
                            other.clone(),
                            request.clone(),
                            failed.clone(),
                            archived.clone(),
                        ]
                        .into();
                        app.sessions.visible = app.sessions.all.clone().into();
                        app.settings.group_sessions_by_project = grouped;
                        app.sessions.folders.folders = vec![SessionFolder {
                            id: 1,
                            name: "Releases".into(),
                            collapsed: true,
                            ..Default::default()
                        }];
                        app.sessions.folders.assign(11, Some(1));
                        app.sessions
                            .collapsed_projects
                            .insert(app.project.default_for(project).to_owned());
                        app.sessions.project_filter = Some(project.into());
                        app.sessions.archived_expanded = true;
                        app.composer.focus.focus(window, cx);
                        app.notify_session_rail(cx);
                        cx.notify();
                    });
                });
                let question = "Which build should we send to the testers? ".repeat(5);
                send(&request, RunStatus::NeedsInput, Some(&question));
                send(&other, RunStatus::NeedsInput, Some("Other project"));
                send(&archived, RunStatus::NeedsInput, Some("Archived"));
                send(&failed, RunStatus::Failed, Some("Timed out"));
                draw(cx);
                assert!(cx.debug_bounds("session-group-status").is_some());
                let open = cx
                    .debug_bounds("session-status-shortcut")
                    .expect("show requests");
                let menu = cx
                    .debug_bounds("session-project-scope")
                    .expect("project filter");
                assert!(
                    menu.right() <= open.left() && open.right() <= theme().layout.session_rail_min,
                    "{menu:?} {open:?}"
                );
                cx.simulate_click(open.center(), Default::default());
                draw(cx);
                let prompt = cx.debug_bounds("session-detail").expect("pending question");
                let title = cx.debug_bounds("session-title").expect("session");
                let list = cx
                    .debug_bounds("session-list-scroll")
                    .expect("filtered sessions");
                let metadata = cx.debug_bounds("session-metadata").expect("metadata");
                assert!(
                    prompt.top() >= list.top() && metadata.bottom() <= list.bottom(),
                    "{list:?} {prompt:?} {metadata:?}"
                );
                assert!(prompt.bottom() <= title.top(), "{prompt:?} {title:?}");
                assert!(prompt.size.height > theme().type_scale.line_body);
                assert!(prompt.size.height <= theme().type_scale.line_body * 3.);
                cx.update(|_, cx| {
                    let app = app.read(cx);
                    assert_eq!(app.filtered_status(), Some(RunStatus::NeedsInput));
                    let matches = app.visible_session_targets();
                    assert_eq!(matches.len(), 1);
                    assert_eq!(matches[0].app_session_id(), 11);
                    assert_eq!(
                        app.row_layout(&matches[0], RunStatus::NeedsInput)
                            .detail
                            .as_deref(),
                        Some(question.as_str())
                    );
                    assert!(app.selected_rail_identity().is_none());
                });
                send(&request, RunStatus::NeedsInput, Some("Retry?"));
                draw(cx);
                let next = cx.debug_bounds("session-detail").expect("next question");
                assert!(next.size.height < prompt.size.height);
                send(&request, RunStatus::Working, None);
                draw(cx);
                assert!(cx.debug_bounds("session-detail").is_none());
                let empty = cx
                    .debug_bounds("sessions-empty")
                    .expect("resolved requests");
                assert!(empty.top() <= prompt.top());
                cx.simulate_keystrokes("escape");
                draw(cx);
                cx.update(|_, cx| {
                    let app = app.read(cx);
                    assert_eq!(app.filtered_status(), None);
                    assert_eq!(
                        app.rail_activity().counts.priority(),
                        Some((RunStatus::Failed, 1))
                    );
                    assert!(app.sessions.folders.folders[0].collapsed);
                    assert!(
                        app.sessions
                            .collapsed_projects
                            .contains(app.project.default_for(project))
                    );
                    assert!(app.sessions.archived_expanded);
                    assert!(runtime.try_recv_signal().is_none());
                });
            }

            // The Sessions sheet can be much wider than the saved sidebar.
            cx.simulate_resize(gpui::size(px(800.), px(820.)));
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_sessions_sheet(window, cx);
                    app.begin_status_filter(RunStatus::Failed, cx);
                });
            });
            draw(cx);
            let detail = cx.debug_bounds("session-detail").expect("error detail");
            let list = cx.debug_bounds("session-list-scroll").expect("sessions");
            assert!(
                list.right() - detail.right() <= theme().space.md,
                "{list:?} {detail:?}"
            );
        },
    );
}
