mod actions;
mod code_task_notice;
mod draft;
mod keybindings;
mod lifecycle;
mod overlays;
mod shell;
mod sidebar_resize;
pub(in crate::app::views) use actions::bind_actions as bind_overlay_actions;
pub(in crate::app) use sidebar_resize::SidebarResize;

use gpui::{
    InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, div,
};

use super::FarcasterApp;
use crate::app::ui::{
    layout::layout_mode,
    theme::{theme, ui_font},
};
use crate::app::{APP_INPUT_CONTEXT, AppSurface, NATIVE_INPUT_CONTEXT};

impl Render for FarcasterApp {
    fn render(
        &mut self,
        window: &mut gpui::Window,
        cx: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let _timing = crate::app::infrastructure::performance::Timing::new("render.root");
        self.prepare_root_render(window, cx);

        let mode = layout_mode(window.viewport_size().width);
        let session_rail_width = self.views.session_rail.read(cx).width();
        let run_panel_width = self.views.run_panel.read(cx).width();
        self.prepare_run_controls(mode, cx);
        let entity = cx.entity().downgrade();
        let key_context = if self.workspace.surface == AppSurface::Chat
            && !self.native_workspace_covered_by_overlay()
            && self.keyboard_overlay_focus(window, cx).is_none()
        {
            crate::app::CHAT_INPUT_CONTEXT
        } else if self.native_workspace_covered_by_overlay()
            || matches!(self.workspace.surface, AppSurface::Chat | AppSurface::Work)
        {
            APP_INPUT_CONTEXT
        } else {
            NATIVE_INPUT_CONTEXT
        };
        let work_active = self.workspace.surface == AppSurface::Work;
        let obscured = self.native_surface_obscured(window, cx);
        let main = self.render_workspace_main(
            entity.clone(),
            mode,
            window.viewport_size().height,
            self.composer_region_focused(window, cx),
            obscured,
            run_panel_width,
        );
        let shell = self.render_inline_shell(
            entity.clone(),
            mode,
            main,
            session_rail_width,
            run_panel_width,
            window.is_a11y_active(),
        );
        let picker = self.render_picker(entity.clone(), cx);
        let workspace_covered = work_active || self.native_workspace_covered_by_overlay();
        let shell = div()
            .id("workspace-content")
            .role(gpui::Role::Group)
            .aria_label("Workspace")
            .a11y_synthetic_children(move |builder| {
                if workspace_covered {
                    builder.parent_node().set_hidden();
                }
            })
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_workspace_bar(
                entity.clone(),
                mode,
                window.viewport_size().width,
                session_rail_width,
                run_panel_width,
            ))
            .child(shell);
        let root = div()
            .relative()
            .size_full()
            .bg(theme().colors.canvas)
            .font(ui_font())
            .key_context(key_context)
            .track_focus(&self.navigation.chat.focus)
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    if this.workspace.surface == AppSurface::Chat
                        && !window.default_prevented()
                        && this.keyboard_overlay_focus(window, cx).is_none()
                    {
                        this.composer_region_focus(cx).focus(window, cx);
                        window.prevent_default();
                    }
                }),
            )
            .capture_key_down(cx.listener(|this, event, window, cx| {
                this.capture_chat_navigation(event, window, cx);
            }))
            .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
                super::native_overlay::keyboard::release_passive_focus(window, cx);
                this.interrupt_voice_gesture(cx);
            }))
            .capture_key_up(cx.listener(|this, event, window, cx| {
                this.voice_key_up(event, window, cx);
                this.navigation_key_up(event, cx);
            }))
            .on_modifiers_changed(cx.listener(|this, event, window, cx| {
                this.voice_modifiers_changed(event, window, cx);
            }))
            .on_key_down(cx.listener(|this, event, window, cx| {
                if this.extensions.active.dialog.is_some()
                    && this.extensions.dialog_focus.contains_focused(window, cx)
                {
                    crate::app::ui::focus::traverse_tab(
                        event,
                        Some(&this.extensions.dialog_focus),
                        window,
                        cx,
                    );
                }
            }))
            .text_color(theme().colors.text)
            .text_size(theme().type_scale.body);
        let root = actions::bind(root, cx).child(shell);

        self.render_root_overlays(
            root,
            entity,
            picker,
            work_active,
            window.is_a11y_active(),
            cx,
        )
        .child(super::native_overlay::keyboard::input_proxy(
            window,
            &self.navigation.chat.focus,
            cx,
        ))
    }
}
