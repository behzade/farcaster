use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, Div, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Role, Stateful, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    div, prelude::FluentBuilder as _,
};
use gpui_component::menu::PopupMenuItem;

use super::{
    FarcasterApp, RailActivity,
    rows::{project_label, run_status_visual},
};
use crate::{
    app::ui::{
        assets::AppIcon,
        primitives::{
            AppIconSize, AppTooltip as _, ButtonTone, ContextMenuTrigger, DropdownMenu as _,
            app_icon, icon_button_with_size, on_button_press, preserve_pointer_focus,
        },
        theme::theme,
    },
    app::{PickerScope, ProjectPickerIntent},
    runtime::RunStatus,
};

fn control(id: &'static str, label: impl Into<gpui::SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .min_w_0()
        .h(theme().controls.icon_button)
        .flex()
        .items_center()
        .gap(theme().space.xs)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, preserve_pointer_focus)
        .focus_visible(|c| {
            c.shadow(crate::app::ui::primitives::focus_outline(
                theme().colors.indicator,
            ))
        })
}

fn label(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .min_w_0()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text.into())
}

pub(super) fn session_heading(app: WeakEntity<FarcasterApp>, compact: bool) -> impl IntoElement {
    let t = theme();
    div()
        .debug_selector(|| "session-heading".into())
        .flex_none()
        .h(t.size(48.))
        .px(if compact {
            t.space.sm
        } else {
            super::rail_inset()
        })
        .flex()
        .items_center()
        .justify_between()
        .child(
            label("Sessions")
                .text_size(if compact { t.size(14.) } else { t.size(16.) })
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.colors.text),
        )
        .child(
            icon_button_with_size(
                "new-session",
                AppIcon::Plus,
                "New session",
                AppIconSize::Inline,
                ButtonTone::Quiet,
                move |window, cx| {
                    let _ = app.update(cx, |app, cx| {
                        app.open_picker(
                            PickerScope::Projects(ProjectPickerIntent::NewSession),
                            window,
                            cx,
                        );
                    });
                },
            )
            .debug_selector(|| "sidebar-new-session-control".into())
            .w_auto()
            .gap(t.space.xs)
            .text_size(if compact {
                t.type_scale.caption
            } else {
                t.type_scale.body
            })
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.colors.accent)
            .child("New session"),
        )
}

fn menu_trigger(
    id: &'static str,
    label: impl Into<gpui::SharedString>,
    content: impl IntoElement,
) -> ContextMenuTrigger {
    ContextMenuTrigger::new(id, content.into_any_element())
        .debug_selector(move || id.into())
        .role(Role::Button)
        .aria_label(label)
        .tab_index(0)
        .w_auto()
        .min_w_0()
        .h(theme().controls.icon_button)
        .flex()
        .items_center()
        .cursor_pointer()
        .hover(|c| c.text_color(theme().colors.text))
        .focus_visible(|c| {
            c.shadow(crate::app::ui::primitives::focus_outline(
                theme().colors.indicator,
            ))
        })
}

pub(super) fn view_menu(
    grouped: bool,
    can_create_folder: bool,
    activity: Rc<RailActivity>,
    app: WeakEntity<FarcasterApp>,
) -> impl IntoElement {
    menu_trigger(
        "session-view-menu",
        "Session grouping and status filters",
        app_icon(AppIcon::FunnelSimple, AppIconSize::Control),
    )
    .app_tooltip("Session grouping and status filters")
    .w(theme().controls.icon_button)
    .flex_none()
    .justify_center()
    .rounded(theme().radius)
    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
        let mut menu = menu.min_w(theme().size(196.));
        for (name, by_project) in [("List with folders", false), ("Group by project", true)] {
            let app = app.clone();
            menu = menu.item(
                PopupMenuItem::new(name)
                    .checked(grouped == by_project)
                    .on_click(move |_, _, cx| {
                        let _ = app.update(cx, |app, cx| {
                            if app.settings.group_sessions_by_project != by_project {
                                app.toggle_settings_project_groups(cx);
                                if let Some(error) = &app.settings.session_grouping_error {
                                    app.sessions.error =
                                        Some(format!("Couldn’t save session grouping. {error}"));
                                    app.notify_session_rail_shell(cx);
                                }
                            }
                        });
                    }),
            );
        }
        if can_create_folder {
            let app = app.clone();
            menu = menu.separator().item(
                PopupMenuItem::new("New folder")
                    .icon(AppIcon::FolderPlus)
                    .on_click(move |_, window, cx| {
                        let _ = app.update(cx, |app, cx| app.begin_folder_edit(None, window, cx));
                    }),
            );
        }
        let mut first = true;
        for status in [
            RunStatus::NeedsInput,
            RunStatus::Working,
            RunStatus::Failed,
            RunStatus::Compacting,
            RunStatus::Retrying,
            RunStatus::Waiting,
            RunStatus::Stopped,
            RunStatus::Draft,
            RunStatus::Done,
        ] {
            let count = activity.counts.count(status);
            if count == 0 {
                continue;
            }
            if first {
                menu = menu.separator().label("Show only");
                first = false;
            }
            let app = app.clone();
            let Some((icon, _)) = run_status_visual(status) else {
                continue;
            };
            menu = menu.item(
                PopupMenuItem::new(format!("{}  ·  {count}", status.label()))
                    .icon(icon)
                    .on_click(move |_, _, cx| {
                        let _ = app.update(cx, |app, cx| app.begin_status_filter(status, cx));
                    }),
            );
        }
        menu
    })
}

fn status_link(
    status: RunStatus,
    count: usize,
    compact: bool,
    icons: &super::WorkingIcons,
    app: WeakEntity<FarcasterApp>,
) -> impl IntoElement + use<> {
    let text = match status {
        RunStatus::NeedsInput if count == 1 => "1 needs input".to_owned(),
        RunStatus::NeedsInput => format!("{count} need input"),
        _ => format!("{count} {}", status.label().to_lowercase()),
    };
    let (icon, color) = run_status_visual(status).expect("visible session status");
    on_button_press(
        control(
            "session-status-shortcut",
            format!("{text}. Show matching sessions"),
        )
        .debug_selector(|| "session-status-shortcut".into())
        .flex_none()
        .text_color(color)
        .hover(|c| c.underline())
        .child(if status == RunStatus::Working {
            icons.slot()
        } else {
            app_icon(icon, AppIconSize::Inline).into_any_element()
        })
        .app_tooltip(format!("Show matching sessions · {text}"))
        .child(label(text))
        .when(!compact, |link| {
            link.child(app_icon(AppIcon::CaretRight, AppIconSize::Inline))
        }),
        move |_, cx| {
            let _ = app.update(cx, |app, cx| app.begin_status_filter(status, cx));
        },
    )
}

impl FarcasterApp {
    pub(super) fn can_create_session_folder(&self) -> bool {
        !self.settings.group_sessions_by_project
            && self.filtered_status().is_none()
            && self.navigation.session_filter.is_empty()
    }

    fn session_project_scope(
        &self,
        filter_entity: WeakEntity<Self>,
        compact: bool,
    ) -> impl IntoElement + use<> {
        let selected = self.sessions.project_filter.clone();
        let name = selected
            .as_deref()
            .map_or_else(|| "All projects".into(), project_label);
        menu_trigger(
            "session-project-scope",
            format!("Filter sessions by project · {name}"),
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(theme().space.xs)
                .when(!compact, |row| {
                    row.child(app_icon(AppIcon::Folder, AppIconSize::Inline))
                })
                .child(label(name))
                .child(app_icon(AppIcon::CaretDown, AppIconSize::Inline)),
        )
        .w_full()
        .when_some(selected.as_ref(), |trigger, project| {
            trigger
                .text_color(theme().colors.indicator)
                .app_tooltip(project.display().to_string())
        })
        .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, cx| {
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
            let labels = super::folders::project_labels(projects.clone());
            for (target, label) in projects.into_iter().zip(labels) {
                let target_entity = filter_entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(selected.as_ref() == Some(&target))
                        .on_click(move |_, _, cx| {
                            let _ = target_entity.update(cx, |this, cx| {
                                this.set_session_project_filter(Some(target.clone()), cx);
                            });
                        }),
                );
            }
            menu
        })
    }

    pub(super) fn session_scope_row(
        &self,
        app: WeakEntity<Self>,
        activity: &RailActivity,
        count: usize,
        compact: bool,
    ) -> AnyElement {
        let grouped = self.settings.group_sessions_by_project;
        let row = div()
            .debug_selector(|| "session-scope-row".into())
            .flex_none()
            .px(if compact {
                theme().space.sm
            } else {
                super::rail_inset()
            })
            .text_color(theme().colors.muted)
            .text_size(theme().type_scale.caption)
            .line_height(theme().type_scale.line_body)
            .flex()
            .items_center()
            .justify_between()
            .gap(theme().space.xs)
            .h(theme().controls.utility_row)
            .font_weight(FontWeight::MEDIUM);
        let row = if let Some(status) = self.filtered_status() {
            let (icon, color) = run_status_visual(status).expect("visible session status");
            let back = control("back-to-sessions", "Back to sessions")
                .debug_selector(|| "back-to-sessions".into())
                .app_tooltip("Back to sessions (Esc)")
                .hover(|c| c.text_color(theme().colors.text))
                .child(app_icon(AppIcon::CaretLeft, AppIconSize::Inline))
                .child(label(if compact {
                    "Back"
                } else if grouped {
                    "By project"
                } else {
                    "Sessions"
                }));
            row.child(on_button_press(back, move |_, cx| {
                let _ = app.update(cx, |app, cx| app.end_status_filter(cx));
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme().space.xs)
                    .text_color(color)
                    .child(if status == RunStatus::Working && count > 0 {
                        self.views.working_icons.slot()
                    } else {
                        app_icon(icon, AppIconSize::Inline).into_any_element()
                    })
                    .child(label(format!("{} · {count}", status.label()))),
            )
        } else {
            row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(self.session_project_scope(app.clone(), compact)),
            )
            .when_some(activity.counts.priority(), |row, (status, count)| {
                row.child(status_link(
                    status,
                    count,
                    compact,
                    &self.views.working_icons,
                    app,
                ))
            })
        };
        row.into_any_element()
    }
}
