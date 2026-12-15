use std::rc::Rc;

use crate::app::ui::primitives::DropdownMenu as _;
use crate::app::ui::primitives::SelectionStyle as _;

use gpui::{
    Anchor, AnyElement, InteractiveElement as _, IntoElement, ListState, MouseButton,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, WeakEntity, div, list,
    prelude::FluentBuilder as _,
};
use gpui_component::scroll::Scrollbar;
use gpui_component::{ThemeStyled as _, menu::PopupMenuItem};

use super::{
    FarcasterApp, PreparedActiveRows, RailActivity,
    colors::palette_color,
    draft_row::{DraftRow, DraftRowInput},
    folders::{FolderRow, GroupState, folder_header, new_folder_row, project_header},
    groups::ActiveSessionItem,
    rendering::active_session_drop_target,
    rows::{SessionRow, SessionRowInput, project_label},
};
use crate::{
    app::PickerScope,
    app::ProjectPickerIntent,
    app::mobile_sessions::{DeviceRoute, RelayDevice, RelayStatus},
    app::ui::assets::AppIcon,
    app::ui::layout::TRAFFIC_LIGHT_INSET,
    app::ui::primitives::{
        AppIconSize, AppTooltip as _, ButtonTone, ContextMenuTrigger, FeedbackTone, Panel, Popover,
        SearchField, app_icon, button, dropdown_content_button, feedback, icon_button,
        icon_button_with_size, icon_control, panel_space,
    },
    app::ui::theme::theme,
    app::workspace::SettingsTab,
};

impl FarcasterApp {
    fn render_archive_panel(
        &self,
        collapsed: bool,
        archived_count: usize,
        entity: &WeakEntity<Self>,
        children: impl IntoIterator<Item = AnyElement>,
    ) -> Panel {
        let mut state = self.views.archived_panel;
        state.set_collapsed(collapsed);
        let toggle_entity = entity.clone();
        let resize_entity = entity.clone();
        let bounds = self.archive_bounds(collapsed, archived_count);
        Panel::new("archived-panel", &state, bounds, "Archived")
            .on_toggle(move |_, cx| {
                let _ = toggle_entity.update(cx, |this, cx| this.toggle_archive(cx));
            })
            .on_resize(move |event, _, cx| {
                let _ = resize_entity.update(cx, |this, cx| {
                    this.begin_archive_resize(event.position.y, cx)
                });
            })
            .children(children)
    }

    fn session_search_controls(&self, entity: WeakEntity<Self>) -> AnyElement {
        let selected = self.sessions.project_filter.clone();
        let filter_label = selected.as_deref().map_or_else(
            || "Filter sessions by project".to_owned(),
            |path| format!("Filter: {}", project_label(path)),
        );
        let filter_entity = entity.clone();
        let project_entity = entity.clone();
        let filter = ContextMenuTrigger::new(
            "project-filter-menu",
            icon_control("project-filter-button", filter_label)
                .text_color(theme().colors.muted)
                .selection_style(selected.is_some())
                .hover(|control| control.bg(theme().colors.highlight))
                .child(app_icon(AppIcon::FunnelSimple, AppIconSize::Control))
                .into_any_element(),
        )
        .w(theme().controls.icon_button)
        .flex_none()
        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
            let projects = filter_entity
                .upgrade()
                .map(|app| app.read(cx).available_projects())
                .unwrap_or_default();
            let all_entity = filter_entity.clone();
            let mut menu = menu
                .min_w(theme().size(220.0))
                .max_w(theme().size(300.0))
                .max_h(theme().size(420.0))
                .scrollable(true)
                .label("Projects")
                .item(
                    PopupMenuItem::new("All projects")
                        .checked(selected.is_none())
                        .on_click(move |_, _, cx| {
                            let _ = all_entity
                                .update(cx, |this, cx| this.set_session_project_filter(None, cx));
                        }),
                );
            for project in &projects {
                let target = project.clone();
                let target_entity = filter_entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(project_label(project))
                        .checked(selected.as_ref() == Some(project))
                        .on_click(move |_, _, cx| {
                            let _ = target_entity.update(cx, |this, cx| {
                                this.set_session_project_filter(Some(target.clone()), cx);
                            });
                        }),
                );
            }
            menu
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(theme().space.xs)
            .child(filter)
            .child(
                icon_button_with_size(
                    "open-projects",
                    AppIcon::Folder,
                    "Projects",
                    AppIconSize::Control,
                    ButtonTone::Quiet,
                    move |window, cx| {
                        let _ = project_entity.update(cx, |app, cx| app.open_projects(window, cx));
                    },
                )
                .debug_selector(|| "sidebar-projects-control".into()),
            )
            .child(icon_button(
                "new-session",
                AppIcon::PencilSimple,
                "New session",
                ButtonTone::Quiet,
                move |window, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.open_picker(
                            PickerScope::Projects(ProjectPickerIntent::NewSession),
                            window,
                            cx,
                        );
                    });
                },
            ))
            .into_any_element()
    }

    pub(in crate::app::views) fn render_sessions(
        &self,
        entity: WeakEntity<Self>,
        session_drag_active: bool,
        accessibility_active: bool,
        session_list: ListState,
        prepared: PreparedActiveRows,
        activity: Rc<RailActivity>,
    ) -> impl IntoElement {
        use crate::app::session::state_writer::PersistenceSource;
        self.views.working_icons.clear();
        let notice = self
            .sessions
            .error
            .as_deref()
            .map(|error| (None, error))
            .or_else(|| {
                self.sessions
                    .writer
                    .warning()
                    .map(|(source, detail)| (Some(source), detail))
            });
        let settings_entity = entity.clone();
        let plan_entity = entity.clone();
        let notice_entity = entity.clone();
        let notice_count = self.worker_notices.snapshot(&self.project.path).len();
        let cancel_drop_entity = entity.clone();
        let cancel_drop_out_entity = entity.clone();
        let active_drop_entity = entity.clone();
        let selected_root = self
            .selected_rail_root()
            .map(|session| session.catalog_key());
        let active_entry_count = prepared.active_count;
        let archived_entry_count = prepared.archived_count;
        let last_active_row = prepared.last_drop_target(self);
        let active_rows = prepared.rows;
        let active_drop_list = session_list.clone();
        let filter = self.filtered_status();
        let heading = self.session_heading(entity.clone(), activity.clone(), active_entry_count);
        let empty_label = (active_entry_count == 0
            && notice.is_none()
            && (filter.is_some()
                || !self.sessions.visible.is_empty()
                || self.sessions.project_filter.is_some()
                || !self.navigation.session_filter.is_empty()))
        .then_some(
            if filter == Some(crate::runtime::RunStatus::NeedsInput)
                && self.navigation.session_filter.is_empty()
            {
                "No sessions need input."
            } else {
                "No matching sessions"
            },
        );
        let active_row_entity = entity.clone();
        let rail_scrollbar = session_list.clone();
        let active_list = list(session_list, move |index, _, cx| {
            let Some(owner) = active_row_entity.upgrade() else {
                return div().into_any_element();
            };
            let app = owner.read(cx);
            let sessions = &app.sessions;
            let editing_folder = sessions.editing_folder.map(|edit| edit.id);
            let group_state = |target| GroupState {
                alert: activity
                    .groups
                    .get(&target)
                    .and_then(|counts| counts.priority()),
                drop_position: sessions
                    .group_drop_target
                    .as_ref()
                    .filter(|(candidate, _)| candidate == &target)
                    .map(|(_, position)| *position),
            };
            match active_rows.get(index).map(std::rc::Rc::as_ref) {
                Some(FolderRow::Session(item)) => {
                    let drop_position = sessions
                        .drop_target
                        .filter(|(target, _)| *target == item.app_session_id())
                        .map(|(_, position)| position);
                    match item.as_ref() {
                        ActiveSessionItem::Draft(draft) => {
                            let selected =
                                sessions.selected_draft.as_deref() == Some(draft.id.as_str());
                            let status = filter.unwrap_or_else(|| app.draft_rail_status(draft));
                            DraftRow::new(
                                draft,
                                DraftRowInput {
                                    selected,
                                    status,
                                    archived: false,
                                    drop_position,
                                    layout: app.row_layout(item, status),
                                },
                                active_row_entity.clone(),
                            )
                            .into_any_element()
                        }
                        ActiveSessionItem::Session(chat) => {
                            let key = chat.session.catalog_key();
                            let Some(session) = sessions.visible.by_key(&key) else {
                                return div().into_any_element();
                            };
                            let selected = selected_root.as_ref() == Some(&key);
                            let badge = filter.unwrap_or_else(|| {
                                app.rail_row_status(session, activity.waiting.contains(&key))
                            });
                            let editing = sessions
                                .editing_title
                                .as_ref()
                                .is_some_and(|edit| edit.path == session.path);
                            SessionRow::new(
                                super::SessionRailItem {
                                    session: session.clone(),
                                    kind: chat.kind,
                                },
                                SessionRowInput {
                                    selected,
                                    color: sessions
                                        .folders
                                        .session_colors
                                        .get(&chat.session.app_session_id)
                                        .copied()
                                        .map(palette_color),
                                    status: Some(badge),
                                    drop_position,
                                    draggable: filter.is_none(),
                                    title_editor: editing.then(|| sessions.title_input.clone()),
                                    subagents: app.sessions.all.child_count(session),
                                    layout: app.row_layout(item, badge),
                                },
                                active_row_entity.clone(),
                            )
                            .into_any_element()
                        }
                    }
                }
                Some(FolderRow::Header(folder)) => folder_header(
                    (**folder).clone(),
                    group_state(super::GroupTarget::Folder(folder.id)),
                    editing_folder == Some(Some(folder.id)),
                    sessions.title_input.clone(),
                    active_row_entity.clone(),
                ),
                Some(FolderRow::Project {
                    path,
                    label,
                    collapsed,
                    count,
                }) => project_header(
                    path.clone(),
                    label.clone(),
                    *collapsed,
                    *count,
                    group_state(super::GroupTarget::Project(path.clone())),
                    sessions.folders.project_colors.get(path).copied(),
                    active_row_entity.clone(),
                ),
                Some(FolderRow::New) => new_folder_row(
                    editing_folder == Some(None),
                    sessions.title_input.clone(),
                    active_row_entity.clone(),
                ),
                None => div().into_any_element(),
            }
        })
        .size_full();
        let archived_panel = self
            .render_archive_panel(
                !self.sessions.archived_expanded || session_drag_active,
                archived_entry_count,
                &entity,
                [div()
                    .flex_1()
                    .min_h_0()
                    .child(crate::app::ui::accessibility::cached_panel(
                        self.views.archived_session_rail.clone(),
                        accessibility_active,
                    ))
                    .into_any_element()],
            )
            .count(archived_entry_count)
            .flush_body();
        let measure_entity = entity.clone();
        let back = entity.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme().colors.composer)
            .when(filter.is_some(), |rail| {
                rail.on_key_down(move |event, _, cx| {
                    if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
                        let _ = back.update(cx, |app, cx| {
                            if app.end_status_filter(cx) {
                                cx.stop_propagation();
                            }
                        });
                    }
                })
            })
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .px(super::rail_inset())
                    .child(
                        div()
                            .h(crate::app::ui::grid::header_height())
                            .flex()
                            .items_center()
                            .when(cfg!(target_os = "macos"), |row| {
                                row.pl(theme().size(TRAFFIC_LIGHT_INSET))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .on_mouse_down(MouseButton::Left, |_, window, _| {
                                        window.start_window_move()
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "session-search-header".into())
                            .h(crate::app::ui::grid::header_height())
                            .flex_none()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .child(
                                SearchField::new("session-search", &self.navigation.search)
                                    .accessible_label("Search sessions")
                                    .inset(gpui::px(0.0))
                                    .trailing(self.session_search_controls(entity.clone())),
                            ),
                    ),
            )
            .when(!self.navigation.session_filter.is_empty(), |rail| {
                let search = entity.clone();
                rail.child(button(
                    "search-history",
                    "Search conversation history  ↵",
                    ButtonTone::Quiet,
                    true,
                    move |window, cx| {
                        let _ = search.update(cx, |app, cx| {
                            app.open_picker(PickerScope::History, window, cx)
                        });
                    },
                ))
            })
            .child(heading)
            .when_some(notice, |rail, (source, detail)| {
                let error = detail.to_owned();
                if source.is_none() && error == crate::app::session::REFRESHING_SESSION_DETAILS {
                    return rail.child(feedback("sessions-error", error, FeedbackTone::Info));
                }
                let dismiss = entity.clone();
                let message = match source {
                    Some(PersistenceSource::Composer) => "Couldn’t save your composer changes.",
                    Some(PersistenceSource::Session) => "Couldn’t save your session changes.",
                    None => detail,
                }
                .to_owned();
                rail.child(
                    div()
                        .flex()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(feedback(
                            "sessions-error",
                            message,
                            FeedbackTone::Error,
                        )))
                        .child(icon_button(
                            "dismiss-session-error",
                            AppIcon::X,
                            "Dismiss session error",
                            ButtonTone::Quiet,
                            move |_, cx| {
                                let _ = dismiss.update(cx, |app, cx| {
                                    if let Some(source) = source {
                                        app.sessions.writer.dismiss_warning(source, &error);
                                    } else if app.sessions.error.as_ref() == Some(&error) {
                                        app.sessions.error = None;
                                    }
                                    app.notify_session_rail_shell(cx);
                                });
                            },
                        )),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .on_children_prepainted(move |bounds, _, cx| {
                        let space = bounds.first().zip(bounds.last()).map(|(first, last)| {
                            panel_space(last.bottom() - first.top(), theme().layout.folders_min)
                        });
                        let _ = measure_entity.update(cx, |this, cx| {
                            if this.views.panel_space != space {
                                this.views.panel_space = space;
                                cx.notify();
                            }
                        });
                    })
                    .child(
                        div()
                            .id("session-list-scroll")
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .overflow_y_hidden()
                            .on_mouse_up(gpui::MouseButton::Left, move |_, _, cx| {
                                let _ = cancel_drop_entity
                                    .update(cx, |this, cx| this.clear_session_drop_target(cx));
                            })
                            .on_mouse_up_out(gpui::MouseButton::Left, move |_, _, cx| {
                                let _ = cancel_drop_out_entity
                                    .update(cx, |this, cx| this.clear_session_drop_target(cx));
                            })
                            .when_some(empty_label, |list, message| {
                                list.child(
                                    div()
                                        .debug_selector(|| "sessions-empty".into())
                                        .px(super::rail_inset())
                                        .py(theme().space.sm)
                                        .text_size(theme().type_scale.caption)
                                        .text_color(theme().colors.subtle)
                                        .child(message),
                                )
                            })
                            .child(active_session_drop_target(
                                div()
                                    .id("active-session-drop-area")
                                    .flex_1()
                                    .min_h_0()
                                    .overflow_y_hidden()
                                    .child(active_list),
                                active_drop_list,
                                last_active_row,
                                active_drop_entity,
                            ))
                            .child(Scrollbar::vertical(&rail_scrollbar)),
                    )
                    .when(filter.is_none(), |rail| {
                        rail.child(div().flex_none().pt(theme().space.sm).child(archived_panel))
                    }),
            )
            .child(super::super::accounts::sidebar(self, entity.clone()))
            .child(
                div()
                    .debug_selector(|| "session-sidebar-footer".into())
                    .flex_none()
                    .h(theme().controls.icon_button + theme().size(12.0))
                    .px(super::rail_inset())
                    .flex()
                    .items_center()
                    .gap(theme().space.xs)
                    .child(
                        icon_button_with_size(
                            "sidebar-settings",
                            AppIcon::GearSix,
                            "Settings",
                            AppIconSize::Control,
                            ButtonTone::Quiet,
                            move |window, cx| {
                                let _ = settings_entity.update(cx, |this, cx| {
                                    this.open_settings(window, cx);
                                });
                            },
                        )
                        .debug_selector(|| "sidebar-settings-control".into())
                        .ml(-((theme().controls.icon_button
                            - theme().icons.control)
                            / 2.0
                            + theme().icons.control / 16.0)),
                    )
                    .child(
                        icon_button_with_size(
                            "open-project-work",
                            AppIcon::ListChecks,
                            "Project plan",
                            AppIconSize::Control,
                            ButtonTone::Quiet,
                            move |window, cx| {
                                let _ = plan_entity.update(cx, |this, cx| {
                                    if this.overlays.view.sessions {
                                        this.close_sheet(window, cx);
                                    }
                                    this.open_workgraph_surface(window, cx);
                                });
                            },
                        )
                        .debug_selector(|| "sidebar-plan-control".into()),
                    )
                    .child(
                        icon_button_with_size(
                            "open-worker-notices",
                            AppIcon::Chats,
                            format!("Worker notices — {notice_count} active"),
                            AppIconSize::Control,
                            ButtonTone::Quiet,
                            move |window, cx| {
                                let _ = notice_entity.update(cx, |this, cx| {
                                    this.open_worker_notices(window, cx);
                                });
                            },
                        )
                        .debug_selector(|| "sidebar-notices-control".into())
                        .relative()
                        .when(notice_count > 0, |control| {
                            control.child(
                                div()
                                    .absolute()
                                    .top(theme().size(2.0))
                                    .right(theme().size(2.0))
                                    .size(theme().size(6.0))
                                    .rounded_full()
                                    .bg(theme().colors.indicator)
                                    .border(theme().border)
                                    .border_color(theme().colors.panel),
                            )
                        }),
                    )
                    .when_some(
                        relay_control(self.relay_status(), entity),
                        |footer, relay| footer.child(div().flex_1()).child(relay),
                    ),
            )
            .into_any_element()
    }
}

fn relay_control(status: RelayStatus, app: WeakEntity<FarcasterApp>) -> Option<impl IntoElement> {
    let (label, color) = match status {
        RelayStatus::Unconfigured => return None,
        RelayStatus::Idle => ("Relay idle", theme().colors.muted),
        RelayStatus::InUse => ("Relay in use", theme().colors.success),
        RelayStatus::Paused => ("Relay paused", theme().colors.error),
    };
    let visibility = app.clone();
    Some(
        Popover::new("sidebar-relay-popover")
            .anchor(Anchor::BottomRight)
            .appearance(false)
            .trigger(
                dropdown_content_button(
                    "sidebar-relay",
                    label,
                    app_icon(AppIcon::Globe, AppIconSize::Control).text_color(color),
                    ButtonTone::Quiet,
                    true,
                )
                .dropdown_caret(false)
                .size(theme().controls.icon_button)
                .flex_none()
                .p(gpui::px(0.0))
                .debug_selector(|| "sidebar-relay-control".into()),
            )
            .on_open_change(move |open, _, cx| {
                let _ = visibility.update(cx, |app, cx| app.set_relay_popover_open(*open, cx));
            })
            .content(move |_, _, cx| {
                let Some(entity) = app.upgrade() else {
                    return div().into_any_element();
                };
                let (status, devices) = {
                    let app = entity.read(cx);
                    (app.relay_status(), app.relay_devices().to_vec())
                };
                let paused = status == RelayStatus::Paused;
                let toggle = app.clone();
                let settings = app.clone();
                let close = cx.entity().downgrade();
                div()
                    .popover_style(cx)
                    .debug_selector(|| "sidebar-relay-panel".into())
                    .w(theme().size(310.0))
                    .p(theme().space.sm)
                    .flex()
                    .flex_col()
                    .gap(theme().space.sm)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child("Relay")
                            .child(
                                button(
                                    "relay-pause-all",
                                    if paused {
                                        "Resume relay"
                                    } else {
                                        "Pause relay"
                                    },
                                    ButtonTone::Quiet,
                                    true,
                                    move |_, cx| {
                                        let _ = toggle.update(cx, |app, cx| {
                                            app.set_relay_paused(!paused, cx)
                                        });
                                    },
                                )
                                .debug_selector(|| "relay-pause-all".into()),
                            ),
                    )
                    .when(devices.is_empty(), |panel| {
                        panel.child(
                            div()
                                .text_color(theme().colors.muted)
                                .child("No paired devices"),
                        )
                    })
                    .child(
                        div()
                            .id("relay-devices")
                            .flex()
                            .flex_col()
                            .max_h(theme().size(320.0))
                            .overflow_y_scroll()
                            .children(
                                devices
                                    .into_iter()
                                    .map(|device| relay_device_row(device, &app)),
                            ),
                    )
                    .child(button(
                        "relay-connection-settings",
                        "Connection settings",
                        ButtonTone::Quiet,
                        true,
                        move |window, cx| {
                            let _ = close.update(cx, |state, cx| state.dismiss(window, cx));
                            let _ = settings.update(cx, |app, cx| {
                                app.settings.tab = SettingsTab::Connections;
                                app.open_settings(window, cx);
                            });
                        },
                    ))
                    .into_any_element()
            }),
    )
}

fn relay_device_row(device: RelayDevice, app: &WeakEntity<FarcasterApp>) -> impl IntoElement {
    let RelayDevice {
        id,
        name,
        route,
        paused,
    } = device;
    let (icon, route_label, color) = match (route, paused) {
        (Some(DeviceRoute::Direct), true) => (
            AppIcon::WifiHigh,
            "Recent direct activity. Relay paused.",
            theme().colors.text,
        ),
        (Some(DeviceRoute::Direct), false) => (
            AppIcon::WifiHigh,
            "Recent direct activity",
            theme().colors.text,
        ),
        (Some(DeviceRoute::Relay), _) => (
            AppIcon::Globe,
            "Recent relay activity",
            theme().colors.success,
        ),
        (None, true) => (
            AppIcon::Globe,
            "Relay paused for this device",
            theme().colors.error,
        ),
        (None, false) => (AppIcon::Minus, "No recent activity", theme().colors.muted),
    };
    let app = app.clone();
    div()
        .flex()
        .items_center()
        .gap(theme().space.sm)
        .py(theme().space.xs)
        .child(
            div()
                .id(format!("relay-device-route-{id}"))
                .aria_label(route_label)
                .app_tooltip(route_label)
                .child(app_icon(icon, AppIconSize::Inline).text_color(color)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(name),
        )
        .child(button(
            format!("relay-device-pause-{id}"),
            if paused { "Resume" } else { "Pause" },
            ButtonTone::Quiet,
            true,
            move |_, cx| {
                let _ = app.update(cx, |app, cx| app.set_peer_relay_paused(id, !paused, cx));
            },
        ))
}
