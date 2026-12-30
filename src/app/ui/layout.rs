use gpui::{Div, Pixels, Styled as _, div};

use crate::app::ui::theme::theme;

#[derive(Clone, Copy)]
pub(crate) struct ChatColumn {
    padding: Pixels,
    max_width: Pixels,
}

impl ChatColumn {
    pub(crate) fn for_window(width: Pixels) -> Self {
        let t = theme();
        Self {
            padding: t.size(if width < t.size(580.) { 20. } else { 40. }),
            max_width: t.layout.conversation_width,
        }
    }

    pub(crate) fn content(self) -> Div {
        div()
            .w_full()
            .max_w(self.max_width)
            .mx_auto()
            .px(self.padding)
    }

    pub(crate) fn transcript(self) -> Div {
        // Individual transcript rows already include a gutter for their controls.
        self.content()
            .px((self.padding - super::grid::transcript_inset()).max(gpui::px(0.)))
    }

    pub(crate) fn inset(self, pane_width: Pixels) -> Pixels {
        self.padding + (pane_width - self.max_width).max(gpui::px(0.)) / 2.
    }
}

pub(crate) fn narrow_toolbar(width: Pixels) -> bool {
    width < theme().size(620.)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LayoutMode {
    Wide,
    Compact,
    Narrow,
}

pub(crate) fn wide_min_width() -> f32 {
    f32::from(theme().layout.wide_min_width)
}

pub(crate) fn compact_min_width() -> f32 {
    f32::from(theme().layout.compact_min_width)
}

pub(crate) fn composer_bottom_clearance(height: Pixels) -> Pixels {
    let ratio = 0.06;
    gpui::px(
        ((f32::from(height) - f32::from(theme().size(400.0))) * ratio)
            .clamp(f32::from(theme().size(12.0)), f32::from(theme().size(28.0))),
    )
}

pub(crate) fn layout_mode(width: Pixels) -> LayoutMode {
    let width = f32::from(width);
    if width >= wide_min_width() {
        LayoutMode::Wide
    } else if width >= compact_min_width() {
        LayoutMode::Compact
    } else {
        LayoutMode::Narrow
    }
}

pub(crate) const fn shows_left_inline(mode: LayoutMode) -> bool {
    !matches!(mode, LayoutMode::Narrow)
}

pub(crate) const fn shows_right_inline(mode: LayoutMode) -> bool {
    matches!(mode, LayoutMode::Wide)
}

#[derive(Clone, Copy)]
pub(crate) enum Sidebar {
    Sessions,
    Details,
}

#[derive(Clone, Copy)]
pub(crate) struct WorkspaceLayout {
    pub width: Pixels,
    pub fullscreen: bool,
    pub mode: LayoutMode,
    pub sessions: Option<Pixels>,
    pub details: Option<Pixels>,
}

impl WorkspaceLayout {
    pub fn sessions_collapsed(self) -> bool {
        shows_left_inline(self.mode) && self.sessions.is_none()
    }

    pub fn details_collapsed(self) -> bool {
        shows_right_inline(self.mode) && self.details.is_none()
    }

    pub fn center_width(self) -> Pixels {
        self.width - self.sessions.unwrap_or_default() - self.details.unwrap_or_default()
    }

    // When a pane is absent its controls share the center header.
    pub fn navigation_width(self) -> Pixels {
        self.sessions
            .unwrap_or_else(|| self.window_controls_inset() + theme().controls.icon_button)
    }

    pub fn window_controls_inset(self) -> Pixels {
        let t = theme();
        if !cfg!(target_os = "macos") || self.fullscreen {
            super::grid::sidebar_inset()
        } else if narrow_toolbar(self.width) {
            t.size(76.)
        } else {
            t.size(88.)
        }
    }

    pub fn tools_width(self) -> Pixels {
        self.details.unwrap_or_else(|| {
            let narrow = narrow_toolbar(self.width);
            theme().size(if narrow { 82. } else { 116. })
        })
    }
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
