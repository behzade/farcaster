use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, Edges, FontWeight, InteractiveElement as _, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, div, px, relative,
};

use crate::app::SessionScreen;
use farcaster_pairing::sessions::RemoteSession as Session;

use super::assets::{MobileIcon, icon};
use super::theme::MobileTheme;

pub(crate) fn render_header(
    session: Option<&Session>,
    machine: Option<String>,
    theme: &MobileTheme,
    insets: Edges<Pixels>,
    cx: &Context<SessionScreen>,
) -> Div {
    let colors = theme.colors;
    let title = session.map_or_else(|| "Sessions".to_owned(), |session| session.title.clone());

    div()
        .w_full()
        .flex_none()
        .bg(colors.composer)
        .pt(insets.top)
        .pl(insets.left)
        .pr(insets.right)
        .child(
            div()
                .h(px(48.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                // Left: Sidebar toggle (opens desktop-style left session rail)
                .child(
                    div()
                        .id("open-drawer-btn")
                        .size(px(40.))
                        .flex_none()
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(colors.muted)
                        .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
                        .child(icon(MobileIcon::SidebarSimple, px(19.)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_drawer(window, cx);
                        })),
                )
                .child(
                    div()
                        .id("header-breadcrumb")
                        .flex_1()
                        .min_w_0()
                        .h(px(40.))
                        .px(px(4.))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .overflow_hidden()
                        .when_some(machine, |header, machine| {
                            header.child(
                                div()
                                    .h(px(16.))
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(px(12.))
                                    .text_color(colors.muted)
                                    .child(
                                        div()
                                            .min_w_0()
                                            .when(session.is_some(), |name| {
                                                name.max_w(relative(0.46))
                                            })
                                            .truncate()
                                            .child(machine),
                                    )
                                    .when_some(session, |location, session| {
                                        location.child(div().flex_none().child("·")).child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .child(session.project.clone()),
                                        )
                                    }),
                            )
                        })
                        .child(
                            div()
                                .h(px(19.))
                                .min_w_0()
                                .truncate()
                                .text_size(px(14.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(colors.text)
                                .child(title),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_drawer(window, cx);
                        })),
                ),
        )
}
