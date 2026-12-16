use gpui::{
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};

use crate::app::{
    FarcasterApp, PickerScope, ProjectPickerIntent,
    ui::{
        assets::AppIcon,
        grid::header_height,
        layout::{
            LayoutMode, TRAFFIC_LIGHT_INSET, shows_left_inline, shows_right_inline,
            shows_run_sheet_button, shows_session_sheet_button, transcript_column_inset,
        },
        primitives::{AppIconSize, ButtonTone, icon_button_with_size},
        theme::theme,
    },
    views::session_rail::project_label,
    workspace::editor::effective_editor_choice,
};

impl FarcasterApp {
    pub(in crate::app::views) fn render_workspace_bar(
        &self,
        entity: WeakEntity<Self>,
        mode: LayoutMode,
        width: Pixels,
        session_width: Pixels,
        run_width: Pixels,
    ) -> impl IntoElement {
        let t = theme();
        // Keep navigation stationary when the session rail is hidden.
        let left = if shows_left_inline(mode) {
            session_width
        } else {
            t.layout.session_rail_min
        };
        let right = if shows_right_inline(mode) {
            run_width
        } else {
            gpui::px(0.)
        };
        let compact = left < t.size(320.);
        let project = self.workspace_project();
        let editor = effective_editor_choice(self.settings.editor_choice, &project);
        let bar_entity = entity.clone();
        let toggle = entity.clone();
        let sidebar_open = shows_left_inline(mode) && !self.workspace.session_rail_hidden;
        let navigation = div()
            .debug_selector(|| "workspace-navigation".into())
            .flex()
            .flex_none()
            .w(left)
            .h_full()
            .items_center()
            .pl(t.size(if cfg!(target_os = "macos") {
                TRAFFIC_LIGHT_INSET
            } else {
                12.
            }))
            .gap(t.size(if compact { 10. } else { 14. }))
            .child(
                icon_button_with_size(
                    "workspace-sidebar-toggle",
                    AppIcon::SidebarLeft,
                    if sidebar_open {
                        "Hide sessions"
                    } else {
                        "Show sessions"
                    },
                    AppIconSize::Control,
                    ButtonTone::Quiet,
                    move |window, cx| {
                        let _ = toggle.update(cx, |app, cx| {
                            if shows_session_sheet_button(mode) {
                                app.open_sessions_sheet(window, cx);
                            } else {
                                app.toggle_session_rail(cx);
                            }
                        });
                    },
                )
                .debug_selector(|| "workspace-sidebar-toggle".into())
                .aria_expanded(sidebar_open || self.overlays.view.sessions),
            )
            .child(self.render_surface_switcher(entity.clone(), editor, compact));

        let inset = transcript_column_inset(width - left - right);
        let recording = self.workspace.voice.recording();
        div()
            .id("workspace-bar")
            .debug_selector(|| "workspace-bar".into())
            .relative()
            .h(header_height())
            .flex_none()
            .flex()
            .items_center()
            .bg(t.colors.composer)
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(t.border)
                    .bg(t.colors.border.opacity(0.5)),
            )
            .on_hover(move |hovered, _window, cx| {
                let _ = bar_entity.update(cx, |app, cx| {
                    app.set_workspace_bar_hovered(*hovered, cx);
                });
            })
            .on_mouse_down(MouseButton::Left, |_, window, _| {
                if !window.default_prevented() {
                    window.start_window_move();
                }
            })
            .child(navigation)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when(!recording, |area| {
                        area.pl(inset + crate::app::ui::grid::transcript_inset())
                            .pr(t.space.sm)
                            .child(self.workspace_identity(editor, compact))
                    }),
            )
            .child(self.project_tools(entity, project_label(&project), mode, right, width))
            .when(recording, |bar| bar.child(recording_indicator()))
    }

    fn project_tools(
        &self,
        entity: WeakEntity<Self>,
        project: String,
        mode: LayoutMode,
        right: Pixels,
        width: Pixels,
    ) -> impl IntoElement {
        let t = theme();
        let compact = right < t.size(310.);
        let button = |id: &'static str,
                      icon,
                      caption: &'static str,
                      hint: String,
                      action: super::surface_switcher::SurfaceAction| {
            let entity = entity.clone();
            icon_button_with_size(
                id,
                icon,
                hint,
                if compact {
                    AppIconSize::Control
                } else {
                    AppIconSize::Inline
                },
                ButtonTone::Quiet,
                move |window, cx| {
                    let _ = entity.update(cx, |app, cx| action(app, window, cx));
                },
            )
            .debug_selector(move || id.to_string())
            .when(!compact, |button| {
                button
                    .w_auto()
                    .px(t.size(6.))
                    .gap(t.size(6.))
                    .child(caption)
            })
        };
        let projects = entity.clone();
        let notices = self.worker_notices.count(&self.project.path);
        let plan = button(
            "open-project-work",
            AppIcon::ListChecks,
            "Plan",
            "Project plan".into(),
            Self::open_workgraph_surface,
        );
        let notices_button = button(
            "open-worker-notices",
            AppIcon::Chats,
            "Notices",
            format!("Worker notices — {notices} active"),
            Self::open_worker_notices,
        )
        .relative()
        .when(notices > 0, |button| {
            button.child(
                div()
                    .absolute()
                    .top(t.size(2.))
                    .right(t.size(2.))
                    .size(t.size(6.))
                    .rounded_full()
                    .bg(t.colors.indicator)
                    .border(t.border)
                    .border_color(t.colors.composer),
            )
        });
        div()
            .debug_selector(|| "workspace-project-tools".into())
            .flex()
            .flex_none()
            .items_center()
            .min_w(right)
            .pl(if compact { t.space.xs } else { t.size(10.) })
            .pr(if compact { t.space.sm } else { t.size(14.) })
            .gap(t.size(6.))
            .child(
                icon_button_with_size(
                    "open-projects",
                    AppIcon::Folder,
                    format!("Switch project · {project}"),
                    AppIconSize::Inline,
                    ButtonTone::Quiet,
                    move |window, cx| {
                        let _ = projects.update(cx, |app, cx| {
                            app.open_picker(
                                PickerScope::Projects(ProjectPickerIntent::Switch),
                                window,
                                cx,
                            )
                        });
                    },
                )
                .debug_selector(|| "open-projects".into())
                .when(width >= t.size(580.), |button| {
                    button
                        .w_auto()
                        .max_w(t.size(if compact { 168. } else { 216. }))
                        .px(t.size(5.))
                        .gap(t.size(6.))
                        .child(
                            div()
                                .min_w_0()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child(project),
                        )
                }),
            )
            .child(
                div()
                    .ml_auto()
                    .w(t.border)
                    .h(t.icons.inline)
                    .bg(t.colors.border),
            )
            .child(plan)
            .child(notices_button)
            .when(shows_run_sheet_button(mode), |tools| {
                tools.child(
                    icon_button_with_size(
                        "open-run",
                        AppIcon::List,
                        "Session details",
                        AppIconSize::Control,
                        ButtonTone::Quiet,
                        move |window, cx| {
                            let _ = entity.update(cx, |app, cx| app.open_run_sheet(window, cx));
                        },
                    )
                    .debug_selector(|| "open-run".into()),
                )
            })
    }
}

fn recording_indicator() -> impl IntoElement {
    let t = theme();
    div()
        .id("voice-recording")
        .debug_selector(|| "voice-recording".into())
        .role(gpui::Role::Status)
        .aria_label("Recording")
        .absolute()
        .left(gpui::relative(0.5))
        .ml(-t.size(18.))
        .w(t.size(36.))
        .h(t.controls.icon_button)
        .rounded(t.radius)
        .bg(t.colors.canvas)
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
