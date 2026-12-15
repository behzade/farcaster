use std::{cell::RefCell, rc::Rc, time::Instant};

use gpui::{
    AnyElement, Bounds, ContentMask, IntoElement, ParentElement as _, Pixels, Styled as _,
    TransformationMatrix, canvas, div, radians,
};
use gpui_component::IconNamed as _;

use super::FarcasterApp;
use crate::app::ui::{accessibility::cached_panel, assets::AppIcon, theme::theme};

struct Slot {
    bounds: Bounds<Pixels>,
    mask: ContentMask<Pixels>,
}

// The rail is cached while the transcript streams. Record visible slots when it
// paints, then rotate just the SVG on frames the window was already drawing.
#[derive(Clone)]
pub(in crate::app) struct WorkingIcons {
    slots: Rc<RefCell<Vec<Slot>>>,
    start: Instant,
    #[cfg(test)]
    pub(in crate::app::views) paints: Rc<std::cell::Cell<usize>>,
}

impl Default for WorkingIcons {
    fn default() -> Self {
        Self {
            slots: Default::default(),
            start: Instant::now(),
            #[cfg(test)]
            paints: Default::default(),
        }
    }
}

impl WorkingIcons {
    #[cfg(test)]
    pub(in crate::app::views) fn visible_count(&self) -> usize {
        self.slots.borrow().len()
    }

    pub(super) fn clear(&self) {
        self.slots.borrow_mut().clear();
    }

    pub(super) fn slot(&self) -> AnyElement {
        let slots = self.slots.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let mask = window.content_mask();
                if mask.bounds.intersects(&bounds) {
                    slots.borrow_mut().push(Slot { bounds, mask });
                }
            },
        )
        .size(theme().icons.inline)
        .flex_none()
        .into_any_element()
    }

    fn paint(&self, window: &mut gpui::Window, cx: &gpui::App) {
        let slots = self.slots.borrow();
        if slots.is_empty() {
            return;
        }
        let phase = if cx.reduce_motion() {
            0.
        } else {
            (self.start.elapsed().as_millis() % 1200) as f32 / 1200.
        };
        let icon = AppIcon::SpinnerGap.path();
        let scale = window.scale_factor();
        for Slot { bounds, mask } in slots.iter() {
            let transform = TransformationMatrix::unit()
                .translate(bounds.center().scale(scale))
                .rotate(radians(phase * std::f32::consts::TAU))
                .translate(bounds.center().scale(-scale));
            window.with_content_mask(Some(*mask), |window| {
                #[cfg(test)]
                self.paints.set(self.paints.get() + 1);
                let _ = window.paint_svg(
                    *bounds,
                    icon.clone(),
                    None,
                    transform,
                    theme().colors.indicator.into(),
                    cx,
                );
            });
        }
    }
}

impl FarcasterApp {
    pub(in crate::app::views) fn session_rail_panel(
        &self,
        accessibility_active: bool,
    ) -> AnyElement {
        let icons = self.views.working_icons.clone();
        div()
            .size_full()
            .relative()
            .child(cached_panel(
                self.views.session_rail.clone(),
                accessibility_active,
            ))
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, cx| icons.paint(window, cx),
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}
