use farcaster_pairing::sessions::RemoteSession;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, Edges, FontWeight, InteractiveElement as _, ParentElement as _, Pixels, Rgba,
    Role, StatefulInteractiveElement as _, Styled as _, Svg, div, px, svg,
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
    let can_edit = session.is_some_and(RemoteSession::can_edit);
    let context = match (machine, session) {
        (Some(machine), Some(session)) => Some(format!("{machine} · {}", session.project)),
        (None, Some(session)) => Some(session.project.clone()),
        (machine, _) => machine,
    };
    div()
        .w_full()
        .flex_none()
        .bg(colors.composer)
        .pt(insets.top)
        .pl(insets.left + px(14.))
        .pr(insets.right + px(14.))
        .child(
            div()
                .min_h(px(52.))
                .py(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .id("header-sessions")
                        .flex_1()
                        .min_w_0()
                        .min_h(px(44.))
                        .rounded(px(8.))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .role(Role::Button)
                        .aria_label("Open sessions")
                        .active(|button| button.bg(colors.highlight))
                        .when_some(context, |button, label| {
                            button.child(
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
                                        .child(session.map_or_else(
                                            || "Sessions".to_owned(),
                                            |session| session.title.clone(),
                                        )),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(colors.muted)
                                        .child(icon(MobileIcon::CaretDown, px(13.))),
                                ),
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.open_drawer(window, cx))),
                )
                .when(can_edit, |row| {
                    let (label, color) = match file_count {
                        None => ("Diff".into(), colors.muted),
                        Some(0) => ("Clean".into(), colors.muted),
                        Some(1) => ("1 file".into(), colors.accent),
                        Some(count) => (format!("{count} files"), colors.accent),
                    };
                    row.child(
                        div()
                            .id("header-checkout")
                            .flex_none()
                            .min_h(px(44.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .bg(colors.surface)
                            .border_1()
                            .border_color(colors.border.alpha(0.5))
                            .flex()
                            .items_center()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color)
                            .role(Role::Button)
                            .aria_label(checkout_label)
                            .active(|button| button.bg(colors.highlight))
                            .child(label)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_checkout(window, cx)),
                            ),
                    )
                }),
        )
}

pub(crate) fn git_branch_icon(size: Pixels, color: Rgba) -> Svg {
    svg()
        .data(include_bytes!(
            "../../../assets/phosphor-icons/git-branch.svg"
        ))
        .size(size)
        .flex_none()
        .text_color(color)
}
