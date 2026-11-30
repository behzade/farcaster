use gpui::{
    Context, Div, Edges, FontWeight, InteractiveElement as _, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use crate::app::SessionScreen;
use farcaster_pairing::sessions::RemoteSession as Session;

use super::assets::{MobileIcon, icon};
use super::theme::MobileTheme;

/// Desktop-aligned top workspace bar (`colors.composer` surface, sidebar toggle,
/// `Folder project / session` breadcrumb, without desktop's chat/editor/terminal tabs).
pub(crate) fn render_header(
    session: Option<&Session>,
    theme: &MobileTheme,
    insets: Edges<Pixels>,
    cx: &Context<SessionScreen>,
) -> Div {
    let colors = theme.colors;
    let project = session.map_or_else(|| "Farcaster".to_owned(), |session| session.project.clone());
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
                // Center: Desktop-style workspace breadcrumb: Folder project / session
                .child(
                    div()
                        .id("header-breadcrumb")
                        .flex_1()
                        .min_w_0()
                        .h(px(40.))
                        .px(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(
                            div()
                                .flex_none()
                                .text_color(colors.subtle)
                                .child(icon(MobileIcon::Folder, px(16.))),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(14.))
                                .text_color(colors.muted)
                                .child(project),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(14.))
                                .text_color(colors.subtle)
                                .child("/"),
                        )
                        .child(
                            div()
                                .flex_1()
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
