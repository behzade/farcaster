use crate::agents::Backend;
use crate::app::ui::primitives::Input;
use crate::app::ui::primitives::SelectionStyle as _;
use crate::app::ui::primitives::{ContextMenuExt as _, DropdownMenu as _};
use crate::{app::session::status::run_status_label, runtime::RunStatus};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};

use gpui::{
    AnyElement, App, AppContext as _, CursorStyle, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, RenderOnce,
    Rgba, Role, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{
    input::{Escape, InputState},
    menu::{PopupMenu, PopupMenuItem},
};

use super::{
    colors::{ColorTarget, color_menu},
    drag::DraggedSession,
    groups::{SessionRailItem, SessionRailKind},
    hover::{session_hover_details, session_tooltip_content},
};
use crate::{
    app::ui::assets::AppIcon,
    app::ui::primitives::{
        AppIconSize, AppTooltip as _, ContextMenuTrigger, ReorderPosition, ReorderTargetExt as _,
        app_icon, line_indicator,
    },
    app::ui::theme::theme,
    app::{FarcasterApp, PickerScope, ProjectPickerIntent},
};

#[derive(Default)]
pub(super) struct RowLayout {
    pub(super) grouped: bool,
    pub(super) filtered: bool,
    pub(super) recent: bool,
    pub(super) detail: Option<Arc<str>>,
    pub(super) working: Option<super::WorkingIcons>,
}

impl RowLayout {
    pub(super) fn status(&self, status: Option<RunStatus>) -> Option<RunStatus> {
        status.filter(|s| !self.filtered && (*s != RunStatus::Done || self.recent))
    }

    pub(super) fn question(&self, status: Option<RunStatus>) -> bool {
        self.detail.is_some() && status == Some(RunStatus::NeedsInput)
    }
}

pub(super) struct SessionRowInput {
    pub(super) selected: bool,
    pub(super) color: Option<Rgba>,
    pub(super) status: Option<RunStatus>,
    pub(super) drop_position: Option<ReorderPosition>,
    pub(super) draggable: bool,
    pub(super) title_editor: Option<Entity<InputState>>,
    pub(super) subagents: usize,
    pub(super) layout: RowLayout,
}

impl SessionRowInput {
    pub(super) fn standard(selected: bool, status: Option<RunStatus>) -> Self {
        Self {
            selected,
            color: None,
            status,
            drop_position: None,
            draggable: true,
            title_editor: None,
            subagents: 0,
            layout: RowLayout::default(),
        }
    }
}

#[derive(IntoElement)]
pub(super) struct SessionRow {
    item: SessionRailItem,
    input: SessionRowInput,
    entity: WeakEntity<FarcasterApp>,
}

impl SessionRow {
    pub(super) fn new(
        item: SessionRailItem,
        input: SessionRowInput,
        entity: WeakEntity<FarcasterApp>,
    ) -> Self {
        Self {
            item,
            input,
            entity,
        }
    }
}

impl RenderOnce for SessionRow {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let Self {
            item,
            input:
                SessionRowInput {
                    selected,
                    color,
                    status,
                    drop_position,
                    draggable,
                    title_editor,
                    subagents,
                    layout,
                },
            entity,
        } = self;
        let question = layout.question(status);
        let variable_height = layout.detail.is_some();
        let session = &item.session;
        let identity = super::session_row_identity(session);
        let path = session.path.clone();
        let project = session.project.clone();
        let open_entity = entity.clone();
        let open_key = session.catalog_key();
        let edit_entity = entity.clone();
        let cancel_entity = entity.clone();
        let edit_path = path.clone();
        let edit_project = project.clone();
        let edit_title = session.title.clone();
        let move_path = session.path.clone();
        let move_project = session.project.clone();
        let move_entity = entity.clone();
        let target_app_session_id = session.app_session_id;
        let drag = DraggedSession {
            app_session_id: target_app_session_id,
            kind: item.kind,
            title: session.title.clone(),
            project: project_label(&session.project),
        };
        let drag_move_entity = entity.clone();
        let drop_entity = entity.clone();
        let drag_entity = entity.clone();
        let age = relative_age(session.modified);
        let target_kind = item.kind;
        let is_archived = target_kind == SessionRailKind::Archived;
        let status_text = status.map(run_status_label).unwrap_or_default();
        let accessible_state = if is_archived { "Archived" } else { status_text };
        let mut accessible_label = session_accessible_label(&session.title, accessible_state, &age);
        if let Some(detail) = &layout.detail {
            accessible_label.push_str(". ");
            accessible_label.push_str(detail);
        }
        let hover_details = session_hover_details(session, accessible_state, &age, subagents);
        let action_group = format!("{identity}:actions");
        let archive_action = session_archive_action(
            &identity,
            open_key.clone(),
            is_archived,
            action_group.clone(),
            entity.clone(),
        );
        let menu = item.menu(entity.clone());
        let options = is_archived.then(|| archived_options(&identity, &action_group, menu.clone()));
        let row = session_row(identity.clone(), selected, variable_height)
            .aria_label(accessible_label)
            .group(action_group.clone())
            .when_some(color, |row, color| row.child(line_indicator(color)))
            .when(draggable, move |row| {
                row.on_drag(drag, move |drag, _, _, cx| {
                    let _ = drag_entity.update(cx, |this, cx| this.begin_session_drag(cx));
                    cx.new(|_| drag.clone())
                })
                .can_drop(move |value, _, _| {
                    value
                        .downcast_ref::<DraggedSession>()
                        .is_some_and(|drag| drag.can_drop_on(target_kind, target_app_session_id))
                })
                .reorder_target::<DraggedSession>(
                    drop_position,
                    theme().colors.indicator,
                    theme().colors.highlight,
                    move |position, _, cx| {
                        let _ = drag_move_entity.update(cx, |this, cx| {
                            this.update_session_drop_target(target_app_session_id, position, cx);
                        });
                    },
                    move |drag, window, cx| {
                        cx.stop_propagation();
                        let _ = drop_entity.update(cx, |this, cx| {
                            this.complete_session_row_drop(drag, target_kind, window, cx);
                        });
                    },
                )
            })
            .on_click(move |event, window, cx| {
                if event.click_count() >= 2 {
                    cx.stop_propagation();
                    let _ = edit_entity.update(cx, |this, cx| {
                        this.begin_session_title_edit(
                            edit_path.clone(),
                            edit_project.clone(),
                            edit_title.clone(),
                            window,
                            cx,
                        );
                    });
                } else {
                    let _ = open_entity.update(cx, |this, cx| {
                        this.select_rail_session(open_key.clone(), window, cx)
                    });
                }
            })
            .child(session_row_content(
                &layout,
                question,
                session_row_title(
                    session.title.clone(),
                    selected,
                    is_archived,
                    question,
                    title_editor,
                    cancel_entity,
                ),
                project_metadata(
                    (!layout.grouped).then(|| {
                        div()
                            .id(format!("{identity}:move-project"))
                            .min_w_0()
                            .when(
                                crate::agents::supports_session_move(session.harness),
                                |label| {
                                    label
                                        .role(Role::Button)
                                        .aria_label("Move session to another project")
                                        .tab_index(0)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            crate::app::ui::primitives::preserve_pointer_focus,
                                        )
                                        .rounded(theme().radius)
                                        .cursor(CursorStyle::PointingHand)
                                        .hover(|icon| icon.text_color(theme().colors.indicator))
                                        .focus(|icon| {
                                            icon.border(theme().border)
                                                .border_color(theme().colors.indicator)
                                        })
                                        .app_tooltip("Move to project…")
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            let _ = move_entity.update(cx, |this, cx| {
                                                this.open_picker(
                                                    PickerScope::Projects(
                                                        ProjectPickerIntent::MoveSession {
                                                            path: move_path.clone(),
                                                            source_project: move_project.clone(),
                                                        },
                                                    ),
                                                    window,
                                                    cx,
                                                );
                                            });
                                        })
                                },
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(project_label(&session.project)),
                            )
                            .into_any_element()
                    }),
                    age,
                ),
                session_row_trailing(
                    session.harness,
                    session_status_icon(&identity, layout.status(status), layout.working.as_ref()),
                    archive_action,
                    options,
                    action_group.clone(),
                ),
            ));
        let row = row.app_tooltip_element(move |_, _| session_tooltip_content(&hover_details));
        let hover_entity = entity.clone();
        let hover_harness = session.harness;
        let hover_path = session.path.clone();
        let hover_project = session.project.clone();
        let context_menu = row_context_menu(&identity, row.into_any_element(), menu);

        div()
            .id(format!("{identity}:hover"))
            .px(theme().space.xs)
            .when(!variable_height, |row| row.h(session_row_height()))
            .w_full()
            .on_hover(move |hovered: &bool, _, cx| {
                if *hovered {
                    let _ = hover_entity.update(cx, |this, cx| {
                        this.prefetch_session(
                            hover_harness,
                            hover_path.clone(),
                            hover_project.clone(),
                            cx,
                        );
                    });
                }
            })
            .child(context_menu)
            .into_any_element()
    }
}

fn session_row_title(
    title: String,
    selected: bool,
    is_archived: bool,
    secondary: bool,
    title_editor: Option<Entity<InputState>>,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    if let Some(title_input) = title_editor {
        div()
            .min_w_0()
            .on_mouse_down(MouseButton::Left, move |_, _, cx| cx.stop_propagation())
            .on_action(move |_: &Escape, _, cx| {
                cx.stop_propagation();
                let _ = entity.update(cx, |this, cx| this.cancel_session_title_edit(cx));
            })
            .child(Input::new(&title_input).w_full().appearance(false))
            .into_any_element()
    } else {
        session_title(title, selected, is_archived, secondary).into_any_element()
    }
}

pub(super) fn session_title(title: String, selected: bool, archived: bool, secondary: bool) -> Div {
    div()
        .debug_selector(|| "session-title".into())
        .min_w_0()
        .w_full()
        .line_clamp(1)
        .text_ellipsis()
        .text_size(if secondary {
            theme().type_scale.body_small
        } else {
            theme().type_scale.body + theme().size(1.)
        })
        .line_height(theme().type_scale.line_body)
        .font_weight(if secondary {
            FontWeight::NORMAL
        } else if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if secondary || (archived && !selected) {
            theme().colors.muted
        } else {
            theme().colors.text
        })
        .child(title)
}

fn session_archive_action(
    id: &str,
    key: crate::sessions::SessionKey,
    is_archived: bool,
    action_group: String,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    archive_action(id, is_archived, action_group, move |apply, window, cx| {
        let _ = entity.update(cx, |this, cx| {
            this.request_rail_archive(key.clone(), apply, window, cx);
        });
    })
}

pub(super) fn archive_action(
    id: &str,
    is_archived: bool,
    action_group: String,
    on_press: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let label = if is_archived { "Restore" } else { "Archive" };
    let apply = !is_archived;
    let icon = if is_archived {
        AppIcon::ArrowCounterClockwise
    } else {
        AppIcon::Archive
    };
    div()
        .id(format!("archive-{id}"))
        .debug_selector(|| "session-archive-action".into())
        .role(Role::Button)
        .aria_label(format!("{label} session"))
        .tab_index(0)
        .on_mouse_down(
            MouseButton::Left,
            crate::app::ui::primitives::preserve_pointer_focus,
        )
        .flex_none()
        .w(theme().controls.icon_button)
        .h(theme().controls.icon_button)
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme().radius)
        .bg(theme().colors.highlight)
        .opacity(0.0)
        .group_hover(action_group, |button| button.opacity(1.0))
        .focus(|button| {
            button
                .opacity(1.0)
                .border(theme().border)
                .border_color(theme().colors.indicator)
        })
        .text_color(if is_archived {
            theme().colors.success
        } else {
            theme().colors.muted
        })
        .hover(|button| button.bg(theme().colors.highlight))
        .app_tooltip(format!("{label} session"))
        .child(app_icon(icon, AppIconSize::Control))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            on_press(apply, window, cx);
        })
        .into_any_element()
}

pub(super) fn archived_options(
    identity: &str,
    group: &str,
    menu: impl Fn(PopupMenu, &mut Window, &mut gpui::Context<PopupMenu>) -> PopupMenu + 'static,
) -> AnyElement {
    ContextMenuTrigger::new(
        format!("{identity}:options"),
        div().child("⋯").into_any_element(),
    )
    .debug_selector(|| "session-archived-options".into())
    .role(Role::Button)
    .aria_label("Archived session options")
    .tab_index(0)
    .size(theme().controls.icon_button)
    .flex_none()
    .flex()
    .items_center()
    .justify_center()
    .rounded(theme().radius)
    .opacity(0.0)
    .group_hover(group.to_owned(), |button| button.opacity(1.0))
    .focus(|button| {
        button
            .opacity(1.0)
            .border(theme().border)
            .border_color(theme().colors.indicator)
    })
    .app_tooltip("Archived session options")
    .dropdown_menu_with_anchor(gpui::Anchor::TopRight, menu)
    .into_any_element()
}

pub(super) fn row_context_menu(
    identity: &str,
    row: AnyElement,
    menu: impl Fn(PopupMenu, &mut Window, &mut gpui::Context<PopupMenu>) -> PopupMenu + 'static,
) -> AnyElement {
    ContextMenuTrigger::new(format!("{identity}:context-trigger"), row)
        .size_full()
        .context_menu(menu)
        .into_any_element()
}

impl SessionRailItem {
    fn menu(
        &self,
        entity: WeakEntity<FarcasterApp>,
    ) -> impl Fn(PopupMenu, &mut Window, &mut gpui::Context<PopupMenu>) -> PopupMenu + Clone + use<>
    {
        let session = &self.session;
        let kind = self.kind;
        let path = session.path.clone();
        let project = session.project.clone();
        let title = session.title.clone();
        let can_fork = crate::agents::supports_session_fork(session.harness);
        let can_move = crate::agents::supports_session_move(session.harness);
        let app_session_id = session.app_session_id;
        move |menu, window, cx| {
            let rename_path = path.clone();
            let rename_project = project.clone();
            let rename_title = title.clone();
            let rename_entity = entity.clone();
            let mut menu = menu
                .min_w(theme().size(190.0))
                .item(PopupMenuItem::new("Rename").on_click(move |_, window, cx| {
                    let _ = rename_entity.update(cx, |this, cx| {
                        this.begin_session_title_edit(
                            rename_path.clone(),
                            rename_project.clone(),
                            rename_title.clone(),
                            window,
                            cx,
                        );
                    });
                }))
                .when(can_move, |menu| {
                    let move_path = path.clone();
                    let move_project = project.clone();
                    let move_entity = entity.clone();
                    menu.item(PopupMenuItem::new("Move to project…").on_click(
                        move |_, window, cx| {
                            let _ = move_entity.update(cx, |this, cx| {
                                this.open_picker(
                                    PickerScope::Projects(ProjectPickerIntent::MoveSession {
                                        path: move_path.clone(),
                                        source_project: move_project.clone(),
                                    }),
                                    window,
                                    cx,
                                );
                            });
                        },
                    ))
                })
                .when(can_fork, |menu| {
                    let fork_path = path.clone();
                    let fork_project = project.clone();
                    let fork_entity = entity.clone();
                    menu.item(
                        PopupMenuItem::new("Fork session")
                            .icon(AppIcon::GitFork)
                            .on_click(move |_, window, cx| {
                                let _ = fork_entity.update(cx, |this, cx| {
                                    this.fork_session(
                                        fork_path.clone(),
                                        fork_project.clone(),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    )
                });

            let move_entity = entity.clone();
            let move_path = path.clone();
            let colour_entity = entity.clone();
            menu = menu
                .separator()
                .submenu("Colour", window, cx, move |menu, _, cx| {
                    let current = colour_entity.upgrade().and_then(|app| {
                        app.read(cx).sessions.folders.session_color(app_session_id)
                    });
                    color_menu(
                        menu,
                        current,
                        colour_entity.clone(),
                        ColorTarget::Session(app_session_id),
                    )
                });
            let show_folders = entity
                .upgrade()
                .is_some_and(|app| !app.read(cx).settings.group_sessions_by_project);
            if show_folders {
                menu = menu.submenu("Move to folder", window, cx, move |mut menu, _, cx| {
                    use crate::app::session_folders::FolderDestination;
                    let Some(app) = move_entity.upgrade() else {
                        return menu;
                    };
                    let folders = &app.read(cx).sessions.folders;
                    let current =
                        folders.destination(app_session_id, kind == SessionRailKind::Archived);
                    for (destination, label) in folders.destinations() {
                        let target_entity = move_entity.clone();
                        let target_path = move_path.clone();
                        menu = menu.item(
                            PopupMenuItem::new(label)
                                .checked(destination == current)
                                .disabled(
                                    destination == current
                                        || (app_session_id <= 0
                                            && matches!(destination, FolderDestination::Folder(_))),
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = target_entity.update(cx, |this, cx| {
                                        this.move_session_to_folder(
                                            app_session_id,
                                            target_path.clone(),
                                            destination,
                                            kind == SessionRailKind::Archived,
                                            window,
                                            cx,
                                        );
                                    });
                                }),
                        );
                    }
                    menu
                });
            }

            if kind == SessionRailKind::Archived {
                let delete_path = path.clone();
                let delete_entity = entity.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new("Delete permanently")
                        .icon(AppIcon::Trash)
                        .on_click(move |_, window, cx| {
                            let _ = delete_entity.update(cx, |this, cx| {
                                this.request_session_delete(delete_path.clone(), window, cx);
                            });
                        }),
                );
            }
            menu
        }
    }
}

pub(super) fn session_accessible_label(title: &str, state: &str, age: &str) -> String {
    format!("Resume session: {title}. State: {state}. Updated {age}")
}

pub(super) fn session_row_trailing(
    harness: impl Into<Option<Backend>>,
    status: Option<AnyElement>,
    action: AnyElement,
    options: Option<AnyElement>,
    reveal_group: String,
) -> AnyElement {
    let slot = || {
        div()
            .size(theme().controls.icon_button)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
    };
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(theme().space.xs)
        .children(options)
        .children(status)
        .child(
            slot()
                .debug_selector(|| "session-provider-slot".into())
                .relative()
                .child(
                    div()
                        .id(format!("{reveal_group}-provider"))
                        .text_color(theme().colors.muted)
                        .group_hover(reveal_group, |icon| icon.opacity(0.0))
                        .child(app_icon(AppIcon::for_harness(harness), AppIconSize::Inline)),
                )
                .child(div().absolute().inset_0().child(action)),
        )
        .into_any_element()
}

pub(super) fn session_status_icon(
    identity: &str,
    status: Option<RunStatus>,
    working: Option<&super::WorkingIcons>,
) -> Option<AnyElement> {
    let status = status?;
    let (icon, color) = run_status_visual(status)?;
    let tooltip = run_status_label(status);
    let icon = working.map_or_else(
        || app_icon(icon, AppIconSize::Inline).into_any_element(),
        |icons| icons.slot(),
    );
    Some(
        div()
            .id(format!("session-status-{identity}"))
            .debug_selector(|| "session-status-slot".into())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme().space.xs)
            .text_size(theme().type_scale.caption)
            .text_color(color)
            .app_tooltip(tooltip)
            .child(
                div()
                    .debug_selector(|| "session-status-glyph".into())
                    .child(icon),
            )
            .when(status != RunStatus::Done, |row| row.child(tooltip))
            .into_any_element(),
    )
}

pub(super) fn run_status_visual(status: RunStatus) -> Option<(AppIcon, Rgba)> {
    match status {
        RunStatus::Invalid => None,
        RunStatus::Done => Some((AppIcon::CheckCircle, theme().colors.success)),
        RunStatus::NeedsInput => Some((AppIcon::WarningCircle, theme().colors.warning)),
        RunStatus::Waiting => Some((AppIcon::Hourglass, theme().colors.indicator)),
        RunStatus::Failed => Some((AppIcon::XCircle, theme().colors.error)),
        RunStatus::Working => Some((AppIcon::SpinnerGap, theme().colors.indicator)),
        RunStatus::Compacting => Some((AppIcon::ArrowsClockwise, theme().colors.indicator)),
        RunStatus::Retrying => Some((AppIcon::Repeat, theme().colors.indicator)),
        RunStatus::Stopped => Some((AppIcon::Stop, theme().colors.indicator)),
        RunStatus::Draft => Some((AppIcon::PencilSimple, theme().colors.subtle)),
    }
}

pub(super) fn project_metadata(project: Option<AnyElement>, age: String) -> AnyElement {
    // Let the whole age wrap out of view before truncating the project.
    let height = theme().controls.icon_button;
    let age = if project.is_some() {
        format!("· {age}")
    } else {
        age
    };
    div()
        .debug_selector(|| "session-metadata".into())
        .w_full()
        .h(height)
        .overflow_hidden()
        .flex()
        .flex_wrap()
        .gap_x(theme().space.xs)
        .font_weight(FontWeight::NORMAL)
        .text_size(theme().type_scale.caption)
        .text_color(theme().colors.subtle)
        .when_some(project, |row, project| {
            row.child(
                div()
                    .min_w_0()
                    .max_w_full()
                    .h(height)
                    .flex()
                    .items_center()
                    .child(project),
            )
        })
        .child(
            div()
                .debug_selector(|| "session-age".into())
                .h(height)
                .flex_none()
                .flex()
                .items_center()
                .whitespace_nowrap()
                .child(age),
        )
        .into_any_element()
}

pub(super) fn project_badge(project: &Path) -> AnyElement {
    let path = project.display().to_string();
    div()
        .id(format!("project-badge:{path}"))
        .max_w_full()
        .flex()
        .items_center()
        .gap(theme().size(3.0))
        .text_size(theme().type_scale.caption)
        .text_color(theme().colors.subtle)
        .app_tooltip(path.clone())
        .child(
            div()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(project_label(project)),
        )
        .into_any_element()
}

pub(in crate::app) fn project_label(project: &Path) -> String {
    project
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .map_or_else(|| project.display().to_string(), str::to_owned)
}

pub(super) fn relative_age(modified: SystemTime) -> String {
    let age = SystemTime::now()
        .duration_since(modified)
        .unwrap_or(Duration::ZERO);
    if age < Duration::from_secs(60) {
        "now".into()
    } else if age < Duration::from_secs(60 * 60) {
        format!("{}m", age.as_secs() / 60)
    } else if age < Duration::from_secs(24 * 60 * 60) {
        format!("{}h", age.as_secs() / (60 * 60))
    } else {
        format!("{}d", age.as_secs() / (24 * 60 * 60))
    }
}

pub(super) fn session_row(
    id: String,
    selected: bool,
    variable_height: bool,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_selected(selected)
        .tab_index(0)
        .on_mouse_down(
            MouseButton::Left,
            crate::app::ui::primitives::preserve_pointer_focus,
        )
        .w_full()
        .when(!variable_height, |row| row.h(session_row_height()))
        .relative()
        .flex()
        .items_stretch()
        .px(theme().space.sm)
        .rounded(theme().size(6.0))
        .selection_style(selected)
        .when(!selected, |row| {
            row.hover(|row| row.bg(theme().colors.surface))
        })
        .focus(|row| {
            row.shadow(crate::app::ui::primitives::focus_outline(
                theme().colors.indicator,
            ))
        })
        .cursor(CursorStyle::PointingHand)
}

pub(in crate::app::views) fn session_row_height() -> Pixels {
    theme().controls.icon_button + theme().type_scale.line_body + theme().size(6.)
}

pub(super) fn session_row_content(
    layout: &RowLayout,
    question: bool,
    title: AnyElement,
    project: AnyElement,
    actions: AnyElement,
) -> AnyElement {
    let detail = |text: &Arc<str>| {
        div()
            .debug_selector(|| "session-detail".into())
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .line_clamp(if question { 3 } else { 2 })
            .text_ellipsis()
            .line_height(theme().type_scale.line_body)
            .text_color(theme().colors.muted)
            .text_size(theme().type_scale.caption)
            .when(question, |row| {
                row.font_weight(FontWeight::SEMIBOLD)
                    .text_size(theme().type_scale.body + theme().size(1.))
                    .text_color(theme().colors.text)
            })
            .child(text.split_whitespace().collect::<Vec<_>>().join(" "))
    };
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .justify_center()
        .when(layout.grouped, |row| {
            row.pl(crate::app::ui::grid::tree_indent(1))
        })
        .when_some(layout.detail.as_ref(), |row, text| {
            row.py(theme().space.sm)
                .when(question, |row| row.child(detail(text).mb(theme().space.xs)))
        })
        .child(div().min_w_0().w_full().overflow_hidden().child(title))
        .child(
            div()
                .w_full()
                .min_w_0()
                .h(theme().controls.icon_button)
                .flex()
                .items_center()
                .child(div().min_w_0().flex_1().overflow_hidden().child(project))
                .child(div().flex_none().pl(theme().space.xs).child(actions)),
        )
        .when_some(layout.detail.as_ref().filter(|_| !question), |row, text| {
            row.child(detail(text))
        })
        .into_any_element()
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
