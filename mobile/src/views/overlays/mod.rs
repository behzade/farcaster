use gpui::{AnyElement, IntoElement as _, ParentElement as _, Styled as _, div, px};

use super::theme::MobileTheme;

mod new_chat;
mod session_drawer;
mod settings_sheet;

pub(crate) use new_chat::render_new_chat;
pub(crate) use session_drawer::{SessionDrawer, render_session_drawer};
pub(crate) use settings_sheet::{ConnectionSettings, render_settings_sheet};

fn theme_swatches(theme: &MobileTheme) -> AnyElement {
    let c = theme.colors;
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .children(
            [c.canvas, c.highlight, c.accent, c.code, c.link]
                .into_iter()
                .map(|color| {
                    div()
                        .size(px(10.))
                        .rounded_full()
                        .bg(color)
                        .border_1()
                        .border_color(c.border.alpha(0.6))
                }),
        )
        .into_any_element()
}
