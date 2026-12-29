use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ObjectFit, ParentElement as _, Pixels,
    Styled as _, StyledImage as _, WeakEntity, div, img, prelude::FluentBuilder as _,
};

use super::{super::FarcasterApp, draft, sidebar_resize::Sidebar};
use crate::app::{
    AppSurface,
    ui::{
        accessibility::cached_panel,
        layout::{
            ChatColumn, WorkspaceLayout, composer_bottom_clearance, layout_mode, shows_left_inline,
            shows_right_inline,
        },
        primitives::{
            AppTooltip as _, RaisedEdge, activates_button, icon_control, on_press_control,
            raised_edge_shadow,
        },
        theme::theme,
    },
};

const SIDEBAR_EDGE_WIDTH: f32 = 16.0;

impl FarcasterApp {
    pub(in crate::app::views) fn workspace_layout(
        &self,
        width: Pixels,
        cx: &gpui::App,
    ) -> WorkspaceLayout {
        let mode = layout_mode(width);
        WorkspaceLayout {
            width,
            mode,
            sessions: (shows_left_inline(mode) && !self.workspace.session_rail_hidden)
                .then(|| self.views.session_rail.read(cx).width()),
            details: (shows_right_inline(mode)
                && (!self.inspecting_run() || !self.workspace.run_panel_hidden))
                .then(|| self.views.run_panel.read(cx).width()),
        }
    }

    fn render_chat_main(
        &self,
        entity: WeakEntity<Self>,
        viewport: gpui::Size<Pixels>,
    ) -> AnyElement {
        let column = ChatColumn::for_window(viewport.width);
        let main = div()
            .debug_selector(|| "run-chat-area".into())
            .key_context("FarcasterChat")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col();
        if self.selected_draft_is_empty_and_unsubmitted() {
            let heading = self.editable_draft_project().map(|project| {
                draft::render_heading(self.project.label(&project), project, entity)
                    .into_any_element()
            });
            return main
                .child(draft::render_body(
                    column,
                    self.views.composer.clone(),
                    heading,
                    self.composer.focus.clone(),
                ))
                .into_any_element();
        }
        main.child(
            div()
                .id("chat-body")
                .flex_1()
                .min_h_0()
                .child(self.views.transcript.clone()),
        )
        .child(
            column
                .content()
                .pt(theme().space.sm)
                .pb(composer_bottom_clearance(viewport.height))
                .flex_none()
                .child(self.views.composer.clone()),
        )
        .into_any_element()
    }

    fn render_workspace_main(
        &self,
        entity: WeakEntity<Self>,
        layout: WorkspaceLayout,
        window: &gpui::Window,
        cx: &gpui::App,
    ) -> AnyElement {
        let native_surface = matches!(
            self.workspace.surface,
            AppSurface::Editor | AppSurface::Terminal
        );
        let native_surface_covered = native_surface
            && self.workspace.native_surface_covered
            && self.native_surface_obscured(window, cx);
        let main = if native_surface_covered {
            div()
                .size_full()
                .min_h_0()
                .when_some(
                    self.workspace.native_surface_snapshot.clone(),
                    |surface, snapshot| {
                        surface.child(img(snapshot).size_full().object_fit(ObjectFit::Fill))
                    },
                )
                .into_any_element()
        } else {
            match self.workspace.surface {
                AppSurface::Editor
                    if self.workspace.editor.view.is_some()
                        || self.workspace.editor.terminal_editor_view.is_some() =>
                {
                    self.render_editor_surface()
                }
                AppSurface::Terminal if self.workspace.terminal.view.is_some() => {
                    self.render_terminal_workspace()
                }
                _ => self.render_chat_main(entity.clone(), window.viewport_size()),
            }
        };
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when(native_surface, |center| {
                center
                    .border_t(theme().border)
                    .border_color(theme().colors.border.opacity(0.55))
                    .pt(theme().space.sm)
                    .when(layout.sessions_collapsed(), |center| {
                        center.pl(theme().size(SIDEBAR_EDGE_WIDTH))
                    })
                    .when(layout.details_collapsed(), |center| {
                        center.pr(theme().size(SIDEBAR_EDGE_WIDTH))
                    })
            })
            .child(main)
            .when(
                native_surface
                    && self.extensions.active.dialog.is_some()
                    && !self.modal_rendered_in_native_window(),
                |center| {
                    center.child(div().absolute().left_0().right_0().bottom_0().child(
                        self.render_composer_request(
                            entity,
                            self.composer_region_focused(window, cx),
                        ),
                    ))
                },
            )
            .when(layout.details.is_some() && self.inspecting_run(), |body| {
                body.child(raised_edge_shadow(
                    RaisedEdge::Right,
                    native_surface && !native_surface_covered,
                ))
            })
            .into_any_element()
    }

    pub(in crate::app::views) fn inspecting_run(&self) -> bool {
        self.visible_review().is_some() || self.views.workgraph_inspector_issue.is_some()
    }

    pub(in crate::app) fn toggle_session_rail(&mut self, cx: &mut gpui::Context<Self>) {
        self.workspace.session_rail_hidden = !self.workspace.session_rail_hidden;
        self.save_panel_layout();
        cx.notify();
    }

    pub(in crate::app) fn toggle_run_panel(&mut self, cx: &mut gpui::Context<Self>) {
        self.workspace.run_panel_hidden = !self.workspace.run_panel_hidden;
        self.save_panel_layout();
        cx.notify();
    }

    pub(in crate::app) fn finish_resizes(&mut self, cx: &mut gpui::Context<Self>) {
        self.views.sidebar_resize = None;
        self.finish_session_rail_resize(cx);
        self.finish_run_panel_resize(cx);
        self.finish_rail_panel_resize(cx);
    }

    pub(in crate::app) fn save_panel_layout(&self) {
        let layout = crate::app::infrastructure::persistence::PanelLayout {
            session_rail_hidden: self.workspace.session_rail_hidden,
            run_panel_hidden: self.workspace.run_panel_hidden,
            archived_expanded: self.sessions.archived_expanded,
            archived_height: self.views.archived_panel.stored_height(),
            working_height: self.views.working_panel.stored_height(),
        };
        if let Err(error) = crate::app::infrastructure::persistence::open()
            .and_then(|store| store.save_panel_layout(&layout))
        {
            zlog::warn!("Save panel layout: {error}");
        }
    }

    pub(super) fn render_inline_shell(
        &self,
        window: &gpui::Window,
        cx: &gpui::Context<Self>,
    ) -> AnyElement {
        let entity = cx.entity().downgrade();
        let layout = self.workspace_layout(window.viewport_size().width, cx);
        let accessibility_active = window.is_a11y_active();
        let native_modal = self.modal_rendered_in_native_window();
        let pane = |width| {
            div()
                .relative()
                .flex_none()
                .w(width)
                .h_full()
                .flex()
                .flex_col()
        };
        let body = || div().relative().flex_1().min_h_0();
        div()
            .relative()
            .size_full()
            .flex()
            .when_some(layout.sessions, |shell, width| {
                shell.child(
                    pane(width)
                        .child(self.session_navigation(entity.clone(), layout))
                        .child(body().when(
                            !(native_modal && self.overlays.view.sessions),
                            |panel| {
                                panel.child(cached_panel(
                                    self.views.session_rail.clone(),
                                    accessibility_active,
                                ))
                            },
                        ))
                        .child(resize_handle(Sidebar::Sessions, entity.clone(), true)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(self.render_workspace_bar(entity.clone(), layout))
                    .child(self.render_workspace_main(entity.clone(), layout, window, cx)),
            )
            .when_some(layout.details, |shell, width| {
                let inspector = self.inspecting_run();
                let covered = self.overlays.view.run && (!inspector || native_modal);
                shell.child(
                    pane(width)
                        .child(self.project_tools(entity.clone(), layout))
                        .child(body().bg(theme().colors.composer).when(!covered, |panel| {
                            if self.views.workgraph_inspector_issue.is_some()
                                && self.visible_review().is_none()
                            {
                                panel.child(self.views.workgraph_detail.clone())
                            } else {
                                panel.child(cached_panel(
                                    self.views.run_panel.clone(),
                                    accessibility_active,
                                ))
                            }
                        }))
                        .child(resize_handle(
                            Sidebar::SourceControl,
                            entity.clone(),
                            inspector,
                        )),
                )
            })
            .when(layout.sessions_collapsed(), |shell| {
                shell.child(expand_sidebar_control(Sidebar::Sessions, entity.clone()))
            })
            .when(layout.details_collapsed(), |shell| {
                shell.child(expand_sidebar_control(Sidebar::SourceControl, entity))
            })
            .into_any_element()
    }
}

fn resize_handle(
    sidebar: Sidebar,
    entity: WeakEntity<FarcasterApp>,
    collapsible: bool,
) -> impl gpui::IntoElement {
    let (id, right) = match sidebar {
        Sidebar::Sessions => ("session-rail-resize", true),
        Sidebar::SourceControl => ("run-panel-resize", false),
    };
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .app_tooltip(if collapsible {
            "Drag to resize · Click to hide"
        } else {
            "Drag to resize"
        })
        .absolute()
        .top_0()
        .bottom_0()
        .when(right, |handle| handle.right(gpui::px(-4.0)))
        .when(!right, |handle| handle.left(gpui::px(-4.0)))
        .w(theme().size(7.0))
        .cursor_col_resize()
        .group(id)
        .on_mouse_down(gpui::MouseButton::Left, move |event, _, cx| {
            cx.stop_propagation();
            let _ = entity.update(cx, |app, cx| {
                app.begin_sidebar_resize(sidebar, event.position, cx)
            });
        })
        .child(
            div()
                .ml(theme().size(3.0))
                .w(theme().border)
                .h_full()
                .opacity(0.0)
                .bg(theme().colors.muted)
                .group_hover(id, |line| line.opacity(1.0)),
        )
}

fn expand_sidebar_control(
    sidebar: Sidebar,
    entity: WeakEntity<FarcasterApp>,
) -> impl gpui::IntoElement {
    let (group, id, label) = match sidebar {
        Sidebar::Sessions => ("session-rail-edge", "toggle-session-rail", "Show sessions"),
        Sidebar::SourceControl => ("run-panel-edge", "toggle-run-panel", "Show source control"),
    };
    let click = entity.clone();
    let expand = move |entity: &WeakEntity<FarcasterApp>, cx: &mut gpui::App| {
        let _ = entity.update(cx, |app, cx| match sidebar {
            Sidebar::Sessions => app.toggle_session_rail(cx),
            Sidebar::SourceControl => app.toggle_run_panel(cx),
        });
    };
    div()
        .id(group)
        .debug_selector(move || group.into())
        .absolute()
        .top_0()
        .bottom_0()
        .when(matches!(sidebar, Sidebar::Sessions), |edge| edge.left_0())
        .when(matches!(sidebar, Sidebar::SourceControl), |edge| {
            edge.right_0()
        })
        .w(theme().size(SIDEBAR_EDGE_WIDTH))
        .flex()
        .items_center()
        .justify_center()
        .group(group)
        .child(
            on_press_control(
                icon_control(id, label)
                    .debug_selector(move || id.into())
                    .w(theme().size(6.0))
                    .h(theme().size(64.0))
                    .max_h_full()
                    .rounded(theme().size(3.0))
                    .bg(theme().colors.border)
                    .opacity(0.45)
                    .group_hover(group, |button| button.opacity(1.0).bg(theme().colors.muted))
                    .focus_visible(|button| {
                        button
                            .opacity(1.0)
                            .bg(theme().colors.muted)
                            .border(theme().border)
                            .border_color(theme().colors.focus_border)
                    })
                    .hover(|button| button.bg(theme().colors.text)),
                move |_, cx| expand(&click, cx),
            )
            .on_key_down(move |event, _, cx| {
                if activates_button(event) {
                    cx.stop_propagation();
                    expand(&entity, cx);
                }
            }),
        )
}
