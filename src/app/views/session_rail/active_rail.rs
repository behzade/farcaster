use std::rc::Rc;

use gpui::{
    Anchor, InteractiveElement as _, IntoElement, ListState, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, list,
    prelude::FluentBuilder as _,
};
use gpui_component::ThemeStyled as _;

use super::{
    FarcasterApp, PreparedActiveRows, RailActivity,
    colors::palette_color,
    draft_row::{DraftRow, DraftRowInput},
    folders::{FolderRow, GroupState, folder_header, new_folder_row, project_header},
    groups::ActiveSessionItem,
    rendering::active_session_drop_target,
    rows::{SessionRow, SessionRowInput},
};
use crate::{
    app::PickerScope,
    app::mobile_sessions::{DeviceRoute, RelayDevice, RelayStatus},
    app::ui::assets::AppIcon,
    app::ui::layout::composer_bottom_clearance,
    app::ui::primitives::{
        AppIconSize, AppTooltip as _, ButtonTone, FeedbackTone, Panel, Popover, ResizeBounds,
        ResizeState, SearchField, app_icon, button, dropdown_content_button, feedback, icon_button,
        icon_button_with_size, panel_space,
    },
    app::ui::theme::theme,
    app::workspace::SettingsTab,
};

pub(in crate::app::views) struct RailLayout {
    pub width: Pixels,
    pub height: Pixels,
    pub dragging: bool,
    pub accessibility_active: bool,
}

impl PreparedActiveRows {
    fn list_height(&self, limit: Pixels) -> Pixels {
        // Stop at the first row that won't fit, regardless of the size of the catalog.
        let mut height = gpui::px(0.);
        for row in self.rows.iter() {
            let next = height
                + match row.as_ref() {
                    FolderRow::Session(_) => super::session_row_height(),
                    FolderRow::Pinned(_) => Panel::header_height(),
                    _ => super::rendering::section_header_height(),
                };
            if next > limit {
                return if height < super::session_row_height() * 2.0 {
                    limit
                } else {
                    height
                };
            }
            height = next;
        }
        height
    }
}

fn panel_card(selector: &'static str, panel: Panel) -> gpui::Div {
    div()
        .debug_selector(move || selector.into())
        .child(
            div()
                .h(theme().border)
                .mx(super::rail_inset())
                .bg(theme().colors.border.opacity(0.55)),
        )
        .child(panel)
}

fn panel_resize(
    entity: WeakEntity<FarcasterApp>,
    bounds: ResizeBounds,
    panel: fn(&mut FarcasterApp) -> &mut ResizeState,
) -> impl Fn(&gpui::MouseDownEvent, &mut gpui::Window, &mut gpui::App) {
    move |event, _, cx| {
        let _ = entity.update(cx, |app, cx| {
            app.finish_rail_panel_resize(cx);
            panel(app).begin_resize(bounds, event.position.y);
        });
    }
}

impl FarcasterApp {
    fn render_archive_panel(
        &self,
        layout: &RailLayout,
        prepared: &PreparedActiveRows,
        entity: &WeakEntity<Self>,
    ) -> Panel {
        let collapsed = !self.sessions.archived_expanded || layout.dragging;
        let mut state = self.views.archived_panel;
        state.set_collapsed(collapsed);
        let toggle_entity = entity.clone();
        let bounds = self.archive_bounds(collapsed, prepared);
        Panel::new("archived-panel", &state, bounds, "Archived")
            .icon(AppIcon::Archive)
            .count(prepared.archived_count)
            .flush_body()
            .on_toggle(move |_, cx| {
                let _ = toggle_entity.update(cx, |this, cx| this.toggle_archive(cx));
            })
            .on_resize(panel_resize(entity.clone(), bounds, |app| {
                &mut app.views.archived_panel
            }))
            .children([div()
                .flex_1()
                .min_h_0()
                .child(crate::app::ui::accessibility::cached_panel(
                    self.views.archived_session_rail.clone(),
                    layout.accessibility_active,
                ))
                .into_any_element()])
    }

    fn active_item_row(
        &self,
        item: &ActiveSessionItem,
        activity: &RailActivity,
        selected_root: Option<&crate::sessions::SessionKey>,
        active_row_entity: &WeakEntity<Self>,
    ) -> gpui::AnyElement {
        let sessions = &self.sessions;
        let filter = self.filtered_status();
        let drop_position = sessions
            .drop_target
            .filter(|(target, _)| *target == item.app_session_id())
            .map(|(_, position)| position);
        match item {
            ActiveSessionItem::Draft(draft) => {
                let selected = sessions.selected_draft.as_deref() == Some(draft.id.as_str());
                let status = filter.unwrap_or_else(|| self.draft_rail_status(draft));
                DraftRow::new(
                    draft,
                    DraftRowInput {
                        selected,
                        status,
                        archived: false,
                        drop_position,
                        layout: self.row_layout(item, status),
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
                let selected = selected_root == Some(&key);
                let badge = filter.unwrap_or_else(|| {
                    self.rail_row_status(session, activity.waiting.contains(&key))
                });
                let editing = sessions
                    .editing_title
                    .as_ref()
                    .is_some_and(|edit| edit.key == key);
                SessionRow::new(
                    super::SessionRailItem {
                        session: sessions.rail_session(session),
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
                        subagents: self.sessions.all.child_count(session),
                        layout: self.row_layout(item, badge),
                    },
                    active_row_entity.clone(),
                )
                .into_any_element()
            }
        }
    }

    fn render_working_panel(
        &self,
        prepared: &PreparedActiveRows,
        entity: WeakEntity<Self>,
        activity: Rc<RailActivity>,
    ) -> Option<Panel> {
        let working = prepared.working.clone();
        let count = working.len();
        if count == 0 {
            return None;
        }
        let expanded = self.working_expanded();
        let selected = self
            .selected_rail_root()
            .map(|session| session.catalog_key());
        let row_entity = entity.clone();
        let rows = gpui::uniform_list("working-session-rows", count, move |range, _, cx| {
            let Some(owner) = row_entity.upgrade() else {
                return Vec::new();
            };
            let app = owner.read(cx);
            range
                .filter_map(|index| {
                    let item = working.get(index)?.item()?;
                    Some(app.active_item_row(item, &activity, selected.as_ref(), &row_entity))
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(&self.views.working_list)
        .size_full();
        let bounds = self.working_bounds(count);
        let mut state = self.views.working_panel;
        state.set_collapsed(!expanded);
        let panel = Panel::new("working-panel", &state, bounds, "Working")
            .icon(AppIcon::SpinnerGap)
            .count(count)
            .flush_body()
            .on_resize(panel_resize(entity.clone(), bounds, |app| {
                &mut app.views.working_panel
            }))
            .on_toggle(move |_, cx| {
                let _ = entity.update(cx, |app, cx| {
                    let mut order = app.sessions.order.clone();
                    order.working_collapsed = expanded;
                    app.apply_session_order(order, cx);
                });
            })
            .children([div()
                .flex_1()
                .min_h_0()
                .relative()
                .overflow_y_hidden()
                .child(rows)
                .child(super::rendering::session_scrollbar(
                    &self.views.working_list,
                ))
                .into_any_element()]);
        Some(panel)
    }

    fn active_session_list(
        &self,
        entity: WeakEntity<Self>,
        session_list: ListState,
        prepared: PreparedActiveRows,
        activity: Rc<RailActivity>,
        list_size: gpui::Size<Pixels>,
        empty_label: Option<&'static str>,
    ) -> impl IntoElement {
        let cancel_drop_entity = entity.clone();
        let cancel_drop_out_entity = entity.clone();
        let active_drop_entity = entity.clone();
        let selected_root = self
            .selected_rail_root()
            .map(|session| session.catalog_key());
        let last_active_row = prepared.last_drop_target(self);
        let active_start = prepared.active_start;
        let active_rows = prepared.rows;
        let active_drop_list = session_list.clone();
        let filter = self.filtered_status();
        let multiline = matches!(
            filter,
            Some(crate::runtime::RunStatus::NeedsInput | crate::runtime::RunStatus::Failed)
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
            let row = match active_rows.get(index).map(std::rc::Rc::as_ref) {
                Some(FolderRow::Pinned(count)) => {
                    Panel::header("pinned-sessions", "Pinned", Some(AppIcon::PushPin), *count)
                        .w_full()
                        .role(gpui::Role::Heading)
                        .aria_level(2)
                        .aria_label(format!("Pinned {count}"))
                        // Keep the count in line with panels that have a caret.
                        .child(div().flex_none().w(theme().icons.inline))
                        .into_any_element()
                }
                Some(FolderRow::Session(item)) => {
                    let row = app.active_item_row(
                        item,
                        &activity,
                        selected_root.as_ref(),
                        &active_row_entity,
                    );
                    if index + 1 == active_start && filter.is_none() {
                        div()
                            .relative()
                            .child(row)
                            .child(
                                div()
                                    .absolute()
                                    .bottom_0()
                                    .left(super::rail_inset())
                                    .right(super::rail_inset())
                                    .h(theme().border)
                                    .bg(theme().colors.border.opacity(0.55)),
                            )
                            .into_any_element()
                    } else {
                        row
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
                None => div().into_any_element(),
            };
            // GPUI infers list height with unconstrained width. Give questions and errors
            // the same line wrapping here as in the final layout.
            if multiline {
                div()
                    .max_w(list_size.width)
                    .w_full()
                    .child(row)
                    .into_any_element()
            } else {
                row
            }
        })
        .w_full()
        .min_h_0();
        let active_list = if multiline {
            active_list.with_sizing_behavior(gpui::ListSizingBehavior::Infer)
        } else {
            active_list.h(list_size.height)
        };
        div()
            .id("session-list-scroll")
            .relative()
            .debug_selector(|| "session-list-scroll".into())
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_y_hidden()
            .on_mouse_up(gpui::MouseButton::Left, move |_, _, cx| {
                let _ =
                    cancel_drop_entity.update(cx, |this, cx| this.clear_session_drop_target(cx));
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
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_hidden()
                    .child(active_list),
                active_drop_list,
                last_active_row,
                active_drop_entity,
            ))
            .child(super::rendering::session_scrollbar(&rail_scrollbar))
    }

    pub(in crate::app::views) fn render_sessions(
        &self,
        entity: WeakEntity<Self>,
        layout: RailLayout,
        session_list: ListState,
        prepared: PreparedActiveRows,
        activity: Rc<RailActivity>,
    ) -> impl IntoElement {
        use crate::app::session::state_writer::PersistenceSource;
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
        let compact = layout.width < theme().size(270.0);
        let filter = self.filtered_status();
        let active_entry_count = prepared.active_count;
        let working_panel = self.render_working_panel(&prepared, entity.clone(), activity.clone());
        let working_height = working_panel
            .as_ref()
            .map_or(gpui::px(0.), |panel| panel.height() + theme().border);
        let archived_panel = self.render_archive_panel(&layout, &prepared, &entity);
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
        let editing_folder = self
            .sessions
            .editing_folder
            .is_some_and(|edit| edit.id.is_none());
        let search_height = theme().size(32.0);
        let list_height = if layout.dragging {
            layout.height
        } else {
            let available = self
                .views
                .panel_space
                .filter(|_| filter.is_none())
                .map_or(layout.height, |room| {
                    room + theme().layout.folders_min - archived_panel.height() - working_height
                });
            prepared.list_height(available)
        };
        let colors = theme().colors;
        let search_fill = if colors.canvas == colors.composer {
            colors.surface
        } else {
            colors.canvas
        };
        let show_history = !self.navigation.session_filter.is_empty();
        let divider_gap = match prepared.rows.first().map(Rc::as_ref) {
            Some(FolderRow::Pinned(_)) if !show_history && notice.is_none() => gpui::px(0.),
            _ if self.settings.group_sessions_by_project => theme().space.xs,
            _ => theme().space.sm,
        };
        let header = div()
            .flex_none()
            .flex()
            .flex_col()
            .when(self.overlays.view.sessions, |header| {
                header.child(super::heading::sheet_heading(entity.clone()))
            })
            .child(
                div()
                    .debug_selector(|| "session-search-header".into())
                    .flex_none()
                    .mx(super::rail_inset())
                    .pr(theme().size(3.0))
                    .rounded(theme().size(6.0))
                    .bg(search_fill)
                    .child(
                        SearchField::new("session-search", &self.navigation.search)
                            .accessible_label("Search sessions")
                            .height(search_height)
                            .trailing(div().flex().items_center().child(
                                super::heading::view_menu(
                                    self.settings.group_sessions_by_project,
                                    self.can_create_session_folder(),
                                    activity.clone(),
                                    entity.clone(),
                                ),
                            )),
                    ),
            )
            .child(self.session_scope_row(entity.clone(), &activity, active_entry_count, compact))
            .child(
                div()
                    .debug_selector(|| "session-scope-divider".into())
                    .mx(super::rail_inset())
                    .h(theme().border)
                    .bg(theme().colors.border.opacity(0.55))
                    .mb(divider_gap),
            )
            .when(show_history, |rail| {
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
            });
        let active = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.active_session_list(
                entity.clone(),
                session_list,
                prepared,
                activity,
                gpui::size(layout.width - theme().space.sm * 2., list_height),
                empty_label,
            ))
            .when(
                self.can_create_session_folder() && (editing_folder || layout.dragging),
                |card| {
                    card.child(new_folder_row(
                        editing_folder,
                        self.sessions.title_input.clone(),
                        entity.clone(),
                    ))
                },
            );
        let measure_entity = entity.clone();
        let back = entity.clone();
        div()
            .debug_selector(|| "sessions-card".into())
            .size_full()
            .flex()
            .flex_col()
            .bg(theme().colors.composer)
            .border_r(theme().border)
            .border_color(theme().colors.border.opacity(0.55))
            .pl(theme().space.sm)
            .pr(theme().space.sm - theme().border)
            .pt(theme().space.xs)
            .pb(composer_bottom_clearance(layout.height))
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
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .on_children_prepainted(move |bounds, _, cx| {
                        let [_, active, archive] = bounds.as_slice() else {
                            return;
                        };
                        let space = panel_space(
                            archive.bottom() - active.top(),
                            theme().layout.folders_min + theme().border,
                        );
                        let _ = measure_entity.update(cx, |this, cx| {
                            if this.views.panel_space != Some(space) {
                                this.views.panel_space = Some(space);
                                this.notify_session_rail_shell(cx);
                            }
                        });
                    })
                    .child(header)
                    .child(active)
                    .when(filter.is_none(), |rail| {
                        rail.child(
                            div()
                                .flex_none()
                                .when_some(working_panel, |rail, panel| {
                                    rail.child(panel_card("working-card", panel))
                                })
                                .child(panel_card("archive-card", archived_panel)),
                        )
                    }),
            )
            .child(self.session_footer(entity, compact).mt(theme().space.xs))
    }

    fn session_footer(&self, entity: WeakEntity<Self>, compact: bool) -> gpui::Div {
        let relay = relay_control(self.relay_status(), entity.clone());
        let accounts =
            super::super::accounts::sidebar(self, entity.clone(), compact && relay.is_some());
        div()
            .debug_selector(|| "session-sidebar-footer".into())
            .flex_none()
            .h(theme().type_scale.line_body * 2.0 + theme().size(24.0))
            .px(theme().space.xs)
            .flex()
            .items_center()
            .when(!compact, |footer| footer.gap(theme().space.xs))
            .child(accounts)
            .children(relay)
            .child(
                icon_button_with_size(
                    "sidebar-settings",
                    AppIcon::GearSix,
                    "Settings",
                    AppIconSize::Control,
                    ButtonTone::Quiet,
                    move |window, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.open_settings(window, cx);
                        });
                    },
                )
                .debug_selector(|| "sidebar-settings-control".into()),
            )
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
