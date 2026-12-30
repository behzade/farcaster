use std::time::{Duration, Instant};

use gpui::{
    Context, DispatchPhase, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    Styled as _, WeakEntity, canvas,
};

use super::FarcasterApp;
use crate::app::ui::layout::Sidebar;

pub(in crate::app) struct SidebarResize {
    sidebar: Sidebar,
    origin: Point<Pixels>,
    started: Instant,
    moved: bool,
}

impl SidebarResize {
    fn track(&mut self, position: Point<Pixels>) {
        let delta = position - self.origin;
        self.moved |= f32::from(delta.x).hypot(f32::from(delta.y)) >= 4.0;
    }

    fn is_click(&self, now: Instant) -> bool {
        !self.moved && now.duration_since(self.started) < Duration::from_millis(250)
    }
}

// Session details occlude the root hitbox. Follow active resizes at the window
// so the divider keeps tracking the pointer over the panel.
pub(super) fn resize_listener(app: WeakEntity<FarcasterApp>) -> impl IntoElement {
    let active = move |cx: &gpui::App| {
        app.upgrade().filter(|app| {
            let views = &app.read(cx).views;
            views.sidebar_resize.is_some()
                || views.working_panel.is_resizing()
                || views.archived_panel.is_resizing()
        })
    };
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            let drag = active.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && let Some(app) = drag(cx)
                {
                    app.update(cx, |app, cx| app.track_resize(event, cx));
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && let Some(app) = active(cx)
                {
                    app.update(cx, |app, cx| app.release_resize(event.position, cx));
                }
            });
        },
    )
    .absolute()
}

impl FarcasterApp {
    pub(super) fn begin_sidebar_resize(
        &mut self,
        sidebar: Sidebar,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.finish_resizes(cx);
        self.views.sidebar_resize = Some(SidebarResize {
            sidebar,
            origin: position,
            started: Instant::now(),
            moved: false,
        });
        match sidebar {
            Sidebar::Sessions => self.begin_session_rail_resize(position.x, cx),
            Sidebar::Details => self.begin_run_panel_resize(position.x, cx),
        }
    }

    fn track_resize(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.dragging() {
            self.update_sidebar_resize(event.position, cx);
            self.update_rail_panel_resize(event.position.y, cx);
        } else {
            self.finish_resizes(cx);
        }
    }

    fn update_sidebar_resize(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(resize) = self.views.sidebar_resize.as_mut() else {
            return;
        };
        resize.track(position);
        if !resize.moved {
            return;
        }
        match resize.sidebar {
            Sidebar::Sessions => self.update_session_rail_resize(position.x, cx),
            Sidebar::Details => self.update_run_panel_resize(position.x, cx),
        }
    }

    fn release_resize(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.update_sidebar_resize(position, cx);
        let click = self
            .views
            .sidebar_resize
            .take()
            .filter(|resize| resize.is_click(Instant::now()));
        self.finish_resizes(cx);
        if let Some(resize) = click {
            self.toggle_sidebar(resize.sidebar, cx);
        }
    }
}

#[cfg(test)]
#[path = "sidebar_resize_tests.rs"]
mod tests;
