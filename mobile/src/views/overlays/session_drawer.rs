use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Edges, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px,
};

use crate::app::SessionScreen;
use crate::demo::{SessionKind, SessionStore};
use crate::views::assets::{MobileIcon, brand_mark, icon};
use crate::views::theme::MobileTheme;

use super::theme_swatches;

pub(crate) fn render_session_drawer(
    sessions: &SessionStore,
    theme: &'static MobileTheme,
    insets: Edges<Pixels>,
    screen: WeakEntity<SessionScreen>,
) -> AnyElement {
    let colors = theme.colors;
    let dismiss = screen.clone();
    let close_btn = screen.clone();
    let new_chat = screen.clone();
    let open_themes = screen.clone();

    div()
        .id("drawer-scrim")
        .absolute()
        .inset_0()
        .bg(colors.backdrop)
        .flex()
        .on_click(move |_, _, cx| {
            let _ = dismiss.update(cx, |this, cx| this.close_overlays(cx));
        })
        .child(
            div()
                .id("session-drawer-panel")
                .h_full()
                .w(px(304.))
                .max_w(px(320.))
                .bg(colors.panel)
                .border_r_1()
                .border_color(colors.border.alpha(0.6))
                .shadow(theme.surface_shadow())
                .pt(insets.top)
                .pb(insets.bottom)
                .pl(insets.left)
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                // Drawer header
                .child(
                    div()
                        .h(px(60.))
                        .flex_none()
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .border_b_1()
                        .border_color(colors.border.alpha(0.45))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(brand_mark(28.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .text_size(px(16.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(colors.text)
                                                .child("Farcaster"),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.))
                                                .py(px(2.))
                                                .rounded(px(6.))
                                                .bg(colors.surface)
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(colors.muted)
                                                .child("Demo"),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .id("close-drawer")
                                .size(px(40.))
                                .rounded(px(10.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(colors.muted)
                                .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
                                .child(icon(MobileIcon::X, px(18.)))
                                .on_click(move |_, _, cx| {
                                    let _ = close_btn.update(cx, |this, cx| {
                                        this.close_overlays(cx);
                                    });
                                }),
                        ),
                )
                // Primary "+ New chat" action
                .child(
                    div().px(px(14.)).pt(px(14.)).pb(px(10.)).child(
                        div()
                            .id("new-chat-btn")
                            .w_full()
                            .h(px(46.))
                            .rounded(px(12.))
                            .bg(colors.accent)
                            .text_color(colors.canvas)
                            .px(px(14.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(8.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(14.))
                            .active(|btn| btn.bg(colors.accent_active))
                            .child(icon(MobileIcon::Plus, px(17.)))
                            .child("New chat")
                            .on_click(move |_, window, cx| {
                                let _ = new_chat
                                    .update(cx, |this, cx| this.new_local_chat(window, cx));
                            }),
                    ),
                )
                // Section label
                .child(
                    div()
                        .px(px(18.))
                        .pt(px(6.))
                        .pb(px(6.))
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(colors.subtle)
                        .child("SESSIONS"),
                )
                // Session list
                .child(
                    div()
                        .id("drawer-session-list")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(sessions.sessions.iter().enumerate().map(|(index, session)| {
                            let active = index == sessions.active;
                            let screen = screen.clone();
                            let session_icon = match session.kind {
                                SessionKind::Replay => MobileIcon::ArrowsClockwise,
                                SessionKind::Showcase => MobileIcon::Chats,
                                SessionKind::Local => MobileIcon::ChatCircle,
                            };
                            let status_color = if session.is_streaming() {
                                colors.indicator
                            } else if !session.conversation.items.is_empty() {
                                colors.success
                            } else {
                                colors.subtle
                            };
                            let preview = session.preview_text();

                            div()
                                .id(("drawer-session", index))
                                .w_full()
                                .rounded(px(10.))
                                .px(px(12.))
                                .py(px(10.))
                                .when(active, |row| {
                                    row.bg(colors.highlight)
                                        .border_1()
                                        .border_color(colors.focus_border.alpha(0.55))
                                })
                                .when(!active, |row| row.active(|row| row.bg(colors.surface)))
                                .flex()
                                .items_start()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .pt(px(3.))
                                        .flex_none()
                                        .text_color(if active { colors.accent } else { colors.muted })
                                        .child(icon(session_icon, px(16.))),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .text_size(px(14.))
                                                        .font_weight(if active {
                                                            FontWeight::SEMIBOLD
                                                        } else {
                                                            FontWeight::MEDIUM
                                                        })
                                                        .text_color(colors.text)
                                                        .child(session.title.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .size(px(7.))
                                                        .rounded_full()
                                                        .flex_none()
                                                        .bg(status_color),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .truncate()
                                                .text_size(px(12.))
                                                .text_color(colors.muted)
                                                .when(crate::rtl::is_rtl_paragraph(&preview), |el| {
                                                    el.font_family(crate::views::assets::FARSI_FONT_FAMILY)
                                                        .text_right()
                                                })
                                                .child(if crate::rtl::is_rtl_paragraph(&preview) {
                                                    crate::rtl::anchor_rtl_line(&preview)
                                                } else {
                                                    preview
                                                }),
                                        ),
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = screen.update(cx, |this, cx| {
                                        this.select_session(index, window, cx)
                                    });
                                })
                        })),
                )
                // Footer theme shortcut
                .child(
                    div()
                        .flex_none()
                        .p(px(12.))
                        .border_t_1()
                        .border_color(colors.border.alpha(0.45))
                        .child(
                            div()
                                .id("drawer-theme-button")
                                .w_full()
                                .min_h(px(48.))
                                .rounded(px(12.))
                                .bg(colors.surface)
                                .border_1()
                                .border_color(colors.border.alpha(0.5))
                                .px(px(12.))
                                .py(px(8.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .active(|btn| btn.bg(colors.highlight))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(
                                            div()
                                                .text_color(colors.accent)
                                                .child(icon(MobileIcon::PaintRoller, px(18.))),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .text_size(px(11.))
                                                        .text_color(colors.subtle)
                                                        .child("Theme"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(13.))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(colors.text)
                                                        .child(theme.name.clone()),
                                                ),
                                        ),
                                )
                                .child(theme_swatches(theme))
                                .on_click(move |_, window, cx| {
                                    let _ = open_themes
                                        .update(cx, |this, cx| this.open_theme_sheet(window, cx));
                                }),
                        ),
                ),
        )
        .into_any_element()
}
