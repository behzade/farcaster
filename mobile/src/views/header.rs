use farcaster_pairing::sessions::RemoteSession;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, Edges, FontWeight, InteractiveElement as _, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use super::{
    assets::{MobileIcon, icon},
    theme::MobileTheme,
};
use crate::app::SessionScreen;

pub(crate) fn render_header(
    session: Option<&RemoteSession>,
    machine: Option<String>,
    checkout_label: String,
    file_count: Option<usize>,
    theme: &MobileTheme,
    insets: Edges<Pixels>,
    cx: &Context<SessionScreen>,
) -> Div {
    let colors = theme.colors;
    let context = match (machine, session) {
        (Some(machine), Some(session)) => Some(format!("{machine} · {}", session.project)),
        (machine, _) => machine,
    };
    div()
        .w_full()
        .flex_none()
        .bg(colors.composer)
        .pt(insets.top)
        .pl(insets.left + px(14.))
        .pr(insets.right + px(14.))
        .flex()
        .flex_col()
        .child(
            div()
                .id("header-sessions")
                .min_h(px(44.))
                .flex()
                .flex_col()
                .justify_center()
                .when_some(context, |header, label| {
                    header.child(
                        div()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(colors.muted)
                            .child(label),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(
                                    session
                                        .map_or_else(|| "Sessions".to_owned(), |s| s.title.clone()),
                                ),
                        )
                        .child(icon(MobileIcon::CaretDown, px(13.))),
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_drawer(window, cx))),
        )
        .when(session.is_some(), |header| {
            let (label, color) = match file_count {
                None => ("Diff".into(), colors.muted),
                Some(0) => ("Clean".into(), colors.muted),
                Some(1) => ("1 file".into(), colors.accent),
                Some(count) => (format!("{count} files"), colors.accent),
            };
            header.child(
                div()
                    .id("header-checkout")
                    .min_h(px(44.))
                    .flex()
                    .items_center()
                    .text_size(px(13.))
                    .text_color(color)
                    .role(gpui::Role::Button)
                    .aria_label(checkout_label)
                    .child(label)
                    .on_click(cx.listener(|this, _, window, cx| this.open_checkout(window, cx))),
            )
        })
}
