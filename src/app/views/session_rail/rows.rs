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
    AnyElement, App, CursorStyle, Div, Entity, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, RenderOnce, Rgba, Role,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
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
        AppIconSize, AppTooltip as _, ContextMenuTrigger, ReorderPosition, app_icon, line_indicator,
    },
    app::ui::theme::theme,
    app::{FarcasterApp, PickerScope, ProjectPickerIntent},
};

#[derive(Default)]
pub(super) struct RowLayout {
    pub(super) pinned: bool,
    pub(super) working: bool,
    pub(super) grouped: bool,
    pub(super) filtered: bool,
    pub(super) recent: bool,
    pub(super) detail: Option<Arc<str>>,
}

impl RowLayout {
    pub(super) fn status(&self, status: Option<RunStatus>) -> Option<RunStatus> {
        match status {
            _ if self.filtered => None,
            Some(RunStatus::Working) if self.working => None,
            Some(RunStatus::Done) if !self.recent => None,
            _ => status,
        }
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
        let drag = DraggedSession {
            app_session_id: session.app_session_id,
            kind: item.kind,
            title: session.title.clone(),
            project: project_label(&session.project),
        };
        let age = relative_age(session.modified);
        let is_archived = item.kind == SessionRailKind::Archived;
        let status_text = status.map(run_status_label).unwrap_or_default();
        let accessible_state = if is_archived { "Archived" } else { status_text };
        let mut accessible_label = session_accessible_label(&session.title, accessible_state, &age);
        if layout.pinned {
            accessible_label.push_str(". Pinned");
        }
        if let Some(detail) = &layout.detail {
            accessible_label.push_str(". ");
            accessible_label.push_str(detail);
        }
        let hover_details = session_hover_details(session, accessible_state, &age, subagents);
        let actions = RowActions::new(&identity, selected, is_archived);
        let archive_action = {
            let key = open_key.clone();
            let entity = entity.clone();
            actions.archive(&identity, move |apply, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.request_rail_archive(key.clone(), apply, window, cx);
                });
            })
        };
        let menu = item.menu(entity.clone());
        let options = actions.archived_menu(&menu);
        let pin = if title_editor.is_none() {
            actions.pin(session.app_session_id, layout.pinned, entity.clone())
        } else {
            None
        };
        let row = session_row(identity.clone(), selected, variable_height)
            .aria_label(accessible_label)
            .group(actions.group)
            .when_some(color, |row, color| row.child(line_indicator(color)))
            .when(draggable, |row| {
                drag.bind(row, layout.working, drop_position, &entity)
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
                pin,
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
                session_row_trailing(layout.status(status), archive_action, options),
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
            theme().type_scale.body
        })
        .line_height(theme().type_scale.line_body)
        .font_weight(if selected && !secondary {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(if secondary || (archived && !selected) {
            theme().colors.muted
        } else {
            theme().colors.text
        })
        .child(title)
}

pub(super) struct RowActions<'a> {
    identity: &'a str,
    pub(super) group: gpui::SharedString,
    selected: bool,
    archived: bool,
}

impl<'a> RowActions<'a> {
    pub(super) fn new(identity: &'a str, selected: bool, archived: bool) -> Self {
        Self {
            identity,
            group: format!("{identity}:actions").into(),
            selected,
            archived,
        }
    }

    pub(super) fn button(&self, id: String, label: &'static str) -> gpui::Stateful<Div> {
        // Cover the title or status underneath using the row's own fill.
        let colors = theme().colors;
        let (resting, hovered) = if self.selected {
            (colors.selected_fill(), colors.selected_fill())
        } else {
            (colors.composer, colors.surface)
        };
        crate::app::ui::primitives::icon_control(id, label)
            .h(session_action_height())
            .opacity(0.)
            .focus(|button| button.opacity(1.).bg(resting))
            .group_hover(self.group.clone(), |button| button.opacity(1.).bg(hovered))
    }

    pub(super) fn archive(
        &self,
        id: &str,
        on_press: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let colors = theme().colors;
        let (label, icon, color) = if self.archived {
            (
                "Restore session",
                AppIcon::ArrowCounterClockwise,
                colors.success,
            )
        } else {
            ("Archive session", AppIcon::Archive, colors.muted)
        };
        let apply = !self.archived;
        self.button(format!("archive-{id}"), label)
            .debug_selector(|| "session-archive-action".into())
            .text_color(color)
            .child(app_icon(icon, AppIconSize::Control))
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                on_press(apply, window, cx);
            })
            .into_any_element()
    }

    pub(super) fn archived_menu<F>(&self, menu: &F) -> Option<AnyElement>
    where
        F: Fn(PopupMenu, &mut Window, &mut gpui::Context<PopupMenu>) -> PopupMenu + Clone + 'static,
    {
        self.archived
            .then(|| archived_options(self.identity, &self.group, menu.clone()))
    }

    pub(super) fn pin(
        &self,
        id: i64,
        pinned: bool,
        entity: WeakEntity<FarcasterApp>,
    ) -> Option<AnyElement> {
        if self.archived || id <= 0 {
            return None;
        }
        let colors = theme().colors;
        let (label, color) = if pinned {
            ("Unpin session", colors.indicator)
        } else {
            ("Pin session", colors.muted)
        };
        let button = self
            .button(format!("pin-{}", self.identity), label)
            .debug_selector(move || format!("session-pin-{id}"))
            .absolute()
            .right_0()
            .top_0()
            .h(theme().type_scale.line_body)
            .text_color(color)
            .child(app_icon(AppIcon::PushPin, AppIconSize::Inline));
        Some(
            crate::app::ui::primitives::on_button_press(button, move |_, cx| {
                cx.stop_propagation();
                let _ = entity.update(cx, |app, cx| app.set_session_pinned(id, !pinned, cx));
            })
            .into_any_element(),
        )
    }
}

pub(super) fn pin_menu_item(
    menu: PopupMenu,
    id: i64,
    archived: bool,
    entity: WeakEntity<FarcasterApp>,
    cx: &App,
) -> PopupMenu {
    if archived || id <= 0 {
        return menu;
    }
    let pinned = entity
        .upgrade()
        .is_some_and(|app| app.read(cx).sessions.order.is_pinned(id));
    menu.item(
        PopupMenuItem::new(if pinned { "Unpin" } else { "Pin" })
            .icon(AppIcon::PushPin)
            .on_click(move |_, _, cx| {
                let _ = entity.update(cx, |app, cx| app.set_session_pinned(id, !pinned, cx));
            }),
    )
}

fn archived_options(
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
    .w(theme().controls.icon_button)
    .h(session_action_height())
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
            let menu = pin_menu_item(
                menu,
                app_session_id,
                kind == SessionRailKind::Archived,
                entity.clone(),
                cx,
            );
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
    status: Option<RunStatus>,
    action: AnyElement,
    options: Option<AnyElement>,
) -> AnyElement {
    let row = div()
        .flex_none()
        .flex()
        .items_center()
        .gap(theme().space.xs)
        .children(options);
    let Some((icon, color)) = status.and_then(run_status_visual) else {
        return row.child(action).into_any_element();
    };

    // The button sizes the slot and covers the glyph on hover or keyboard focus.
    let slot = div()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .absolute()
                .debug_selector(|| "session-status-glyph".into())
                .child(app_icon(icon, AppIconSize::Inline)),
        )
        .child(action);
    row.text_color(color)
        .text_size(theme().type_scale.caption)
        .font_weight(FontWeight::NORMAL)
        .when_some(status.filter(|s| *s != RunStatus::Done), |row, status| {
            row.child(
                div()
                    .debug_selector(|| "session-status-label".into())
                    .child(run_status_label(status)),
            )
        })
        .child(slot)
        .into_any_element()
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
    let height = theme().size(17.);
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
        .rounded(theme().size(5.0))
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

fn session_action_height() -> Pixels {
    theme().size(22.)
}

pub(in crate::app::views) fn session_row_height() -> Pixels {
    theme().layout.session_row_height
}

pub(super) fn session_row_content(
    layout: &RowLayout,
    question: bool,
    title: AnyElement,
    pin: Option<AnyElement>,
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
        .when(layout.grouped, |row| row.pl(theme().size(22.)))
        .when_some(layout.detail.as_ref(), |row, text| {
            row.py(theme().space.sm)
                .when(question, |row| row.child(detail(text).mb(theme().space.xs)))
        })
        .child(
            div()
                .relative()
                .min_w_0()
                .w_full()
                .overflow_hidden()
                .child(title)
                .children(pin),
        )
        .child(
            div()
                .w_full()
                .min_w_0()
                .min_h(session_action_height())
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
