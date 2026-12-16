use gpui::{
    Anchor, Context, Div, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _,
};

use crate::app::{
    FarcasterApp, PickerScope, ProjectPickerIntent,
    ui::{
        assets::AppIcon,
        grid::header_height,
        layout::{WorkspaceLayout, narrow_toolbar, shows_left_inline, shows_right_inline},
        primitives::{
            AppIconSize, ButtonTone, Dropdown, DropdownItem, app_icon, icon_button_with_size,
        },
        theme::theme,
    },
};

pub(super) type SurfaceAction = fn(&mut FarcasterApp, &mut Window, &mut Context<FarcasterApp>);

pub(super) fn header(id: &'static str, entity: WeakEntity<FarcasterApp>) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .relative()
        .h(header_height())
        .flex_none()
        .flex()
        .items_center()
        .on_hover(move |hovered, _, cx| {
            let _ = entity.update(cx, |app, cx| app.set_workspace_bar_hovered(*hovered, cx));
        })
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            if !window.default_prevented() {
                window.start_window_move();
            }
        })
}

fn header_button(
    entity: WeakEntity<FarcasterApp>,
    id: &'static str,
    icon: AppIcon,
    hint: impl Into<SharedString>,
    caption: Option<&'static str>,
    action: impl Fn(&mut FarcasterApp, &mut Window, &mut Context<FarcasterApp>) + 'static,
) -> Stateful<Div> {
    let t = theme();
    let size = if caption.is_some() {
        AppIconSize::Inline
    } else {
        AppIconSize::Control
    };
    icon_button_with_size(
        id,
        icon,
        hint,
        size,
        ButtonTone::Quiet,
        move |window, cx| {
            let _ = entity.update(cx, |app, cx| action(app, window, cx));
        },
    )
    .debug_selector(move || id.into())
    .rounded(t.size(5.))
    .when_some(caption, |button, caption| {
        button
            .w_auto()
            .min_w_0()
            .flex_initial()
            .px(t.size(6.))
            .gap(t.space.xs)
            .text_size(t.type_scale.body)
            .font_weight(FontWeight::MEDIUM)
            .child(div().min_w_0().truncate().child(caption))
    })
}

pub(in crate::app::views) fn new_session_button(
    entity: WeakEntity<FarcasterApp>,
    compact: bool,
) -> Stateful<Div> {
    header_button(
        entity,
        "new-session",
        AppIcon::Plus,
        "New session",
        Some(if compact { "New" } else { "New session" }),
        |app, window, cx| {
            app.open_picker(
                PickerScope::Projects(ProjectPickerIntent::NewSession),
                window,
                cx,
            )
        },
    )
    .debug_selector(|| "sidebar-new-session-control".into())
    .text_color(theme().colors.accent)
}

impl FarcasterApp {
    pub(in crate::app::views) fn session_navigation(
        &self,
        entity: WeakEntity<Self>,
        layout: WorkspaceLayout,
    ) -> impl IntoElement {
        let t = theme();
        let open = layout.sessions.is_some();
        let toggle = header_button(
            entity.clone(),
            "workspace-sidebar-toggle",
            AppIcon::SidebarLeft,
            if open {
                "Hide sessions"
            } else {
                "Show sessions"
            },
            None,
            move |app, window, cx| {
                if shows_left_inline(layout.mode) {
                    app.toggle_session_rail(cx);
                } else {
                    app.open_sessions_sheet(window, cx);
                }
            },
        )
        .aria_expanded(open || self.overlays.view.sessions);
        header("workspace-navigation", entity.clone())
            .w(layout.navigation_width())
            .pl(layout.window_controls_inset())
            .justify_between()
            .child(toggle)
            .when_some(layout.sessions, |row, width| {
                row.bg(t.colors.composer)
                    .border_r(t.border)
                    .border_color(t.colors.border.opacity(0.55))
                    .pr(t.size(14.) - t.border)
                    .child(new_session_button(entity, width < t.size(260.)))
            })
    }

    pub(in crate::app::views) fn project_tools(
        &self,
        entity: WeakEntity<Self>,
        layout: WorkspaceLayout,
    ) -> impl IntoElement {
        let t = theme();
        let inline = layout.details.is_some();
        let narrow = narrow_toolbar(layout.width);
        let width = layout.tools_width();
        let tight = width < t.size(244.);
        let notices = self.worker_notices.count(&self.project.path);
        let tools = header("workspace-project-tools", entity.clone()).w(width);
        let tools = if inline {
            tools
                .justify_between()
                .gap(t.size(if tight { 6. } else { 10. }))
                .bg(t.colors.composer)
                .border_l(t.border)
                .border_color(t.colors.border.opacity(0.55))
                .pl(t.size(14.) - t.border)
                .pr(t.size(14.))
        } else {
            tools
                .justify_end()
                .pr(t.size(if narrow { 12. } else { 14. }))
                .gap(t.size(if narrow { 2. } else { 4. }))
                .child(
                    div()
                        .flex_none()
                        .w(t.border)
                        .h(t.icons.inline)
                        .mr(t.space.xs)
                        .bg(t.colors.border.opacity(0.55)),
                )
        };
        let tools = if !inline && narrow {
            tools.child(project_menu(entity.clone(), notices))
        } else {
            let button = |tool: ProjectTool, hint: SharedString| {
                header_button(
                    entity.clone(),
                    tool.id,
                    tool.icon,
                    hint,
                    inline.then_some(tool.label),
                    tool.action,
                )
                .when(inline && !tight, |button| button.gap(t.size(6.)))
            };
            tools.child(button(PLAN, PLAN.label.into())).child(
                button(NOTICES, format!("Worker notices — {notices} active").into())
                    .relative()
                    .when(notices > 0, |button| button.child(notice_dot(inline))),
            )
        };
        tools.when(!inline, |tools| {
            tools.child(header_button(
                entity,
                "open-run",
                AppIcon::List,
                "Session details",
                None,
                move |app, window, cx| {
                    if shows_right_inline(layout.mode) {
                        app.toggle_run_panel(cx);
                    } else {
                        app.open_run_sheet(window, cx);
                    }
                },
            ))
        })
    }
}

struct ProjectTool {
    id: &'static str,
    icon: AppIcon,
    label: &'static str,
    action: SurfaceAction,
}

const PLAN: ProjectTool = ProjectTool {
    id: "open-project-work",
    icon: AppIcon::ListChecks,
    label: "Project plan",
    action: FarcasterApp::open_workgraph_surface,
};
const NOTICES: ProjectTool = ProjectTool {
    id: "open-worker-notices",
    icon: AppIcon::Chats,
    label: "Notices",
    action: FarcasterApp::open_worker_notices,
};

fn project_menu(entity: WeakEntity<FarcasterApp>, notices: usize) -> impl IntoElement {
    let t = theme();
    let items = [PLAN, NOTICES]
        .into_iter()
        .map(|tool| {
            let entity = entity.clone();
            DropdownItem::new(tool.label, move |window, cx| {
                let _ = entity.update(cx, |app, cx| {
                    if !app.route_overlay_action(window, cx, tool.action) {
                        (tool.action)(app, window, cx);
                    }
                });
            })
            .icon(tool.icon)
        })
        .collect();
    div()
        .relative()
        .flex_none()
        .debug_selector(|| "workspace-project-menu".into())
        .child(
            Dropdown::with_content(
                "workspace-project-menu",
                "Project plan and notices",
                app_icon(AppIcon::DotsThree, AppIconSize::Control),
                items,
            )
            .tone(ButtonTone::Quiet)
            .caret(false)
            .anchor(Anchor::TopRight)
            .auto_menu_width()
            .size(t.controls.icon_button)
            .px_0(),
        )
        .when(notices > 0, |menu| menu.child(notice_dot(false)))
}

fn notice_dot(inline: bool) -> Div {
    let t = theme();
    div()
        .absolute()
        .top(t.size(2.))
        .right(t.size(2.))
        .size(t.size(6.))
        .rounded_full()
        .bg(t.colors.indicator)
        .border(t.border)
        .border_color(if inline {
            t.colors.composer
        } else {
            t.colors.canvas
        })
}

pub(super) fn recording_indicator(width: Pixels) -> impl IntoElement {
    let t = theme();
    div()
        .id("voice-recording")
        .debug_selector(|| "voice-recording".into())
        .role(gpui::Role::Status)
        .aria_label("Recording")
        .absolute()
        .left(gpui::relative(0.5))
        .bottom(t.size(5.))
        .ml(-width / 2.)
        .w(width)
        .h(t.size(20.))
        .flex()
        .items_center()
        .justify_center()
        .gap(t.size(2.))
        .children([6., 12., 18., 10., 6.].map(|height| {
            div()
                .w(t.size(2.))
                .h(t.size(height))
                .rounded(t.size(1.))
                .bg(t.colors.error)
        }))
}
