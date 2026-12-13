use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ObjectFit, ParentElement as _,
    Styled as _, StyledImage as _, WeakEntity, div, img, prelude::FluentBuilder as _,
};

use super::{super::FarcasterApp, draft, sidebar_resize::Sidebar};
use crate::app::{
    AppSurface,
    ui::{
        accessibility::cached_panel,
        layout::{
            LayoutMode, chat_column, composer_bottom_clearance, shows_left_inline,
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
    pub(super) fn render_chat_main(
        &self,
        entity: WeakEntity<Self>,
        viewport_height: gpui::Pixels,
    ) -> AnyElement {
        let has_conversation = !self.selected_draft_is_empty_and_unsubmitted();
        let editable_draft_project = (!has_conversation)
            .then(|| self.editable_draft_project())
            .flatten();

        div()
            .debug_selector(|| "run-chat-area".into())
            .key_context("FarcasterChat")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(if has_conversation {
                div()
                    .id("chat-body")
                    .flex_1()
                    .min_h_0()
                    .child(self.views.transcript.clone())
                    .into_any_element()
            } else {
                draft::render_body(
                    self.views.composer.clone(),
                    editable_draft_project.map(|project| {
                        draft::render_heading(project, entity.clone()).into_any_element()
                    }),
                    self.composer.focus.clone(),
                )
                .into_any_element()
            })
            .when(has_conversation, |main| {
                main.child(
                    chat_column()
                        .pt(theme().space.sm)
                        .pb(composer_bottom_clearance(viewport_height))
                        .flex_none()
                        .child(self.views.composer.clone()),
                )
            })
            .into_any_element()
    }
    pub(super) fn render_workspace_main(
        &self,
        entity: WeakEntity<Self>,
        mode: LayoutMode,
        viewport_height: gpui::Pixels,
        request_focused: bool,
        obscured: bool,
        run_panel_width: gpui::Pixels,
    ) -> AnyElement {
        let native_surface = matches!(
            self.workspace.surface,
            AppSurface::Editor | AppSurface::Terminal
        );
        let native_surface_covered =
            native_surface && self.workspace.native_surface_covered && obscured;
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
                _ => self.render_chat_main(entity.clone(), viewport_height),
            }
        };
        let inspector = shows_right_inline(mode) && self.inspecting_run();
        let shadows = [
            Some(RaisedEdge::Top),
            (shows_left_inline(mode) && !self.workspace.session_rail_hidden)
                .then_some(RaisedEdge::Left),
            (inspector && !self.workspace.run_panel_hidden).then_some(RaisedEdge::Right),
        ]
        .into_iter()
        .flatten()
        .map(|edge| raised_edge_shadow(edge, native_surface && !native_surface_covered));

        let content =
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .when(native_surface, |center| {
                    center
                        .when(
                            shows_left_inline(mode) && self.workspace.session_rail_hidden,
                            |center| center.pl(theme().size(SIDEBAR_EDGE_WIDTH)),
                        )
                        .when(inspector && self.workspace.run_panel_hidden, |center| {
                            center.pr(theme().size(SIDEBAR_EDGE_WIDTH))
                        })
                })
                .child(main)
                .when(
                    native_surface
                        && self.extensions.active.dialog.is_some()
                        && !self.modal_rendered_in_native_window(),
                    |center| {
                        center.child(
                            div().absolute().left_0().right_0().bottom_0().child(
                                self.render_composer_request(entity.clone(), request_focused),
                            ),
                        )
                    },
                );

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.render_workspace_bar(entity.clone(), mode))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(content)
                    .when(shows_right_inline(mode) && !inspector, |body| {
                        body.child(self.render_run_column(entity, run_panel_width))
                    })
                    .children(shadows),
            )
            .into_any_element()
    }

    fn render_run_column(
        &self,
        entity: WeakEntity<Self>,
        width: gpui::Pixels,
    ) -> impl gpui::IntoElement {
        div()
            .relative()
            .flex_none()
            .w(width)
            .h_full()
            .flex()
            .flex_col()
            .p(theme().space.md)
            .gap(theme().space.md)
            .child(self.render_run_controls(entity.clone()))
            .when(self.show_run_cards(), |column| {
                column.child(div().flex_1().min_h_0().child(self.views.run_panel.clone()))
            })
            .when(self.workspace.run_panels.has_expanded(), |column| {
                column.child(resize_handle(Sidebar::SourceControl, entity))
            })
    }

    pub(in crate::app) fn toggle_session_rail(&mut self, cx: &mut gpui::Context<Self>) {
        self.workspace.session_rail_hidden = !self.workspace.session_rail_hidden;
        self.save_panel_layout();
        cx.notify();
    }

    pub(in crate::app) fn toggle_run_panel(&mut self, cx: &mut gpui::Context<Self>) {
        if self.workspace.run_panels.has_expanded() {
            self.workspace.run_panels = Default::default();
            cx.notify();
            return;
        }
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
        };
        if let Err(error) = crate::app::infrastructure::persistence::open()
            .and_then(|store| store.save_panel_layout(&layout))
        {
            zlog::warn!("Save panel layout: {error}");
        }
    }

    pub(super) fn render_inline_shell(
        &self,
        entity: WeakEntity<Self>,
        mode: LayoutMode,
        main: AnyElement,
        session_rail_width: gpui::Pixels,
        run_panel_width: gpui::Pixels,
        accessibility_active: bool,
    ) -> AnyElement {
        let inspector = shows_right_inline(mode) && self.inspecting_run();
        div()
            .relative()
            .size_full()
            .flex()
            .when(
                shows_left_inline(mode) && !self.workspace.session_rail_hidden,
                |shell| {
                    shell.child(
                        div()
                            .relative()
                            .w(session_rail_width)
                            .min_w(theme().layout.session_rail_min)
                            .max_w(theme().layout.session_rail_max)
                            .flex_none()
                            .bg(theme().colors.composer)
                            .when(
                                !(self.modal_rendered_in_native_window()
                                    && self.overlays.view.sessions),
                                |panel| {
                                    panel.child(cached_panel(
                                        self.views.session_rail.clone(),
                                        accessibility_active,
                                    ))
                                },
                            )
                            .child(resize_handle(Sidebar::Sessions, entity.clone())),
                    )
                },
            )
            .child(main)
            .when(inspector && !self.workspace.run_panel_hidden, |shell| {
                shell.child(
                    div()
                        .relative()
                        .w(run_panel_width)
                        .min_w(theme().layout.run_panel_min)
                        .max_w(theme().layout.run_panel_max)
                        .flex_none()
                        .bg(theme().colors.composer)
                        .child(
                            if self.modal_rendered_in_native_window() && self.overlays.view.run {
                                div().into_any_element()
                            } else if self.views.workgraph_inspector_issue.is_some()
                                && self.visible_review().is_none()
                            {
                                self.views.workgraph_detail.clone().into_any_element()
                            } else {
                                cached_panel(self.views.run_panel.clone(), accessibility_active)
                            },
                        )
                        .child(resize_handle(Sidebar::SourceControl, entity.clone())),
                )
            })
            .when(
                shows_left_inline(mode) && self.workspace.session_rail_hidden,
                |shell| shell.child(expand_sidebar_control(Sidebar::Sessions, entity.clone())),
            )
            .when(inspector && self.workspace.run_panel_hidden, |shell| {
                shell.child(expand_sidebar_control(Sidebar::SourceControl, entity))
            })
            .into_any_element()
    }
}

fn resize_handle(sidebar: Sidebar, entity: WeakEntity<FarcasterApp>) -> impl gpui::IntoElement {
    let (id, right) = match sidebar {
        Sidebar::Sessions => ("session-rail-resize", true),
        Sidebar::SourceControl => ("run-panel-resize", false),
    };
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .app_tooltip("Drag to resize · Click to hide")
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
        .top(crate::app::ui::grid::header_height())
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
