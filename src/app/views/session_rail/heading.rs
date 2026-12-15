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
            AppIconSize, AppTooltip as _, ContextMenuTrigger, DropdownMenu as _, app_icon,
            on_press_control, preserve_pointer_focus,
        },
        theme::theme,
    },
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

fn view_menu(
    grouped: bool,
    activity: Rc<RailActivity>,
    app: WeakEntity<FarcasterApp>,
) -> impl IntoElement {
    let title = if grouped { "By project" } else { "Sessions" };
    ContextMenuTrigger::new(
        "session-view-menu",
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(theme().space.xs)
            .child(label(title))
            .child(app_icon(AppIcon::CaretDown, AppIconSize::Inline))
            .into_any_element(),
    )
    .debug_selector(|| "session-view-menu".into())
    .role(Role::Button)
    .aria_label(format!("{title} — choose grouping or status"))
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
    .dropdown_menu_with_anchor(Anchor::TopLeft, move |menu, _, _| {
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
    icons: &super::WorkingIcons,
    app: WeakEntity<FarcasterApp>,
) -> impl IntoElement + use<> {
    let text = match status {
        RunStatus::NeedsInput if count == 1 => "1 needs input".to_owned(),
        RunStatus::NeedsInput => format!("{count} need input"),
        _ => format!("{count} {}", status.label().to_lowercase()),
    };
    let (icon, color) = run_status_visual(status).expect("visible session status");
    on_press_control(
        control(
            "session-status-shortcut",
            format!("{text}. Show matching sessions"),
        )
        .debug_selector(|| "session-status-shortcut".into())
        .text_color(color)
        .hover(|c| c.underline())
        .child(if status == RunStatus::Working {
            icons.slot()
        } else {
            app_icon(icon, AppIconSize::Inline).into_any_element()
        })
        .child(label(text))
        .child(app_icon(AppIcon::CaretRight, AppIconSize::Inline)),
        move |_, cx| {
            let _ = app.update(cx, |app, cx| app.begin_status_filter(status, cx));
        },
    )
}

impl FarcasterApp {
    pub(super) fn session_heading(
        &self,
        app: WeakEntity<Self>,
        activity: Rc<RailActivity>,
        count: usize,
    ) -> AnyElement {
        let mut heading = div()
            .flex_none()
            .flex()
            .flex_col()
            .px(super::rail_inset())
            .text_color(theme().colors.muted)
            .text_size(theme().type_scale.caption)
            .line_height(theme().type_scale.line_body);
        if let Some(project) = &self.sessions.project_filter {
            let clear = app.clone();
            let name = project_label(project);
            heading = heading.child(on_press_control(
                control(
                    "session-project-scope",
                    format!("Clear project filter for {name}"),
                )
                .debug_selector(|| "session-project-scope".into())
                .w_full()
                .text_color(theme().colors.indicator)
                .app_tooltip(project.display().to_string())
                .child(app_icon(AppIcon::Folder, AppIconSize::Inline))
                .child(label(name).flex_1())
                .child(app_icon(AppIcon::X, AppIconSize::Inline)),
                move |_, cx| {
                    let _ = clear.update(cx, |app, cx| app.set_session_project_filter(None, cx));
                },
            ));
        }
        let grouped = self.settings.group_sessions_by_project;
        let row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap(theme().space.xs)
            .h(theme().controls.icon_button + theme().size(6.))
            .font_weight(FontWeight::MEDIUM);
        let title = div()
            .min_w_0()
            .text_size(theme().type_scale.body_small)
            .font_weight(FontWeight::SEMIBOLD);
        let row = if let Some(status) = self.filtered_status() {
            let (icon, color) = run_status_visual(status).expect("visible session status");
            let back = control("back-to-sessions", "Back to sessions")
                .debug_selector(|| "back-to-sessions".into())
                .app_tooltip("Back to sessions (Esc)")
                .hover(|c| c.text_color(theme().colors.text))
                .child(app_icon(AppIcon::CaretLeft, AppIconSize::Inline))
                .child(label(if grouped { "By project" } else { "Sessions" }));
            row.child(title.child(on_press_control(back, move |_, cx| {
                let _ = app.update(cx, |app, cx| app.end_status_filter(cx));
            })))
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
            let priority = activity.counts.priority();
            row.child(title.child(view_menu(grouped, activity, app.clone())))
                .when_some(priority, |row, (status, count)| {
                    row.child(status_link(status, count, &self.views.working_icons, app))
                })
        };
        heading.child(row).into_any_element()
    }
}
