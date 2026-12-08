use gpui::{AnyElement, IntoElement, Rgba, Styled as _, div};

use crate::app::ui::theme::theme;

pub(crate) fn focus_outline(color: Rgba) -> Vec<gpui::BoxShadow> {
    vec![gpui::BoxShadow {
        color: color.into(),
        offset: gpui::point(gpui::px(0.0), gpui::px(0.0)),
        blur_radius: gpui::px(0.0),
        spread_radius: theme().border,
        inset: true,
    }]
}

pub(crate) fn line_indicator(color: Rgba) -> AnyElement {
    div()
        .absolute()
        .left_0()
        .top_0()
        .bottom_0()
        .w(theme().size(2.0))
        .bg(color)
        .into_any_element()
}
