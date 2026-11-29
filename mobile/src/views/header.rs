use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, Edges, FontWeight, InteractiveElement as _, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use crate::app::SessionScreen;
use crate::demo::{DemoSession, SessionKind};

use super::assets::{MobileIcon, icon};
use super::theme::MobileTheme;

pub(crate) fn render_header(
    session: &DemoSession,
    playing: bool,
    theme: &MobileTheme,
    insets: Edges<Pixels>,
    cx: &Context<SessionScreen>,
) -> Div {
    let colors = theme.colors;
    let session_title = session.title.clone();
    let is_replay = session.kind == SessionKind::Replay;
    let replay_finished = session.replay_finished();
    let subtitle = if playing {
        format!("{} · Streaming…", session.project)
    } else if is_replay && replay_finished {
        format!("{} · Replay complete", session.project)
    } else {
        format!("{} · {}", session.project, session.branch)
    };
    let status_dot_color = if playing {
        colors.indicator
    } else if !session.conversation.items.is_empty() {
        colors.success
    } else {
        colors.subtle
    };

    div()
        .w_full()
        .flex_none()
        .bg(colors.panel)
        .pt(insets.top)
        .pl(insets.left)
        .pr(insets.right)
        .border_b_1()
        .border_color(colors.border.alpha(0.45))
        .child(
            div()
                .h(px(56.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                // Left: Session drawer button
                .child(
                    div()
                        .id("open-drawer-btn")
                        .size(px(44.))
                        .flex_none()
                        .rounded(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(colors.muted)
                        .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
                        .child(icon(MobileIcon::SidebarSimple, px(21.)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_drawer(window, cx);
                        })),
                )
                // Center: Session title & project/status subtitle
                .child(
                    div()
                        .id("header-title-tap")
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(px(1.))
                        .child(
                            div()
                                .w_full()
                                .truncate()
                                .text_size(px(15.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.text)
                                .child(session_title),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .size(px(6.))
                                        .rounded_full()
                                        .flex_none()
                                        .bg(status_dot_color),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(12.))
                                        .text_color(colors.muted)
                                        .child(subtitle),
                                ),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_drawer(window, cx);
                        })),
                )
                // Right: Replay/Stop button (on Replay session) + Theme picker
                .when(is_replay, |bar| {
                    bar.child(
                        div()
                            .id("replay-action-btn")
                            .h(px(36.))
                            .px(px(12.))
                            .flex_none()
                            .rounded(px(10.))
                            .bg(if playing {
                                colors.highlight
                            } else {
                                colors.surface
                            })
                            .border_1()
                            .border_color(if playing {
                                colors.error.alpha(0.6)
                            } else {
                                colors.border.alpha(0.55)
                            })
                            .text_color(if playing { colors.error } else { colors.text })
                            .active(|btn| btn.bg(colors.highlight))
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(icon(
                                if playing {
                                    MobileIcon::Stop
                                } else {
                                    MobileIcon::ArrowsClockwise
                                },
                                px(15.),
                            ))
                            .child(if playing {
                                "Pause"
                            } else if replay_finished {
                                "Replay"
                            } else {
                                "Play"
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_replay(cx);
                            })),
                    )
                })
                .child(
                    div()
                        .id("open-theme-btn")
                        .relative()
                        .size(px(44.))
                        .flex_none()
                        .rounded(px(10.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(colors.muted)
                        .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
                        .child(icon(MobileIcon::PaintRoller, px(20.)))
                        .child(
                            div()
                                .absolute()
                                .bottom(px(9.))
                                .right(px(9.))
                                .size(px(7.))
                                .rounded_full()
                                .bg(colors.accent)
                                .border_1()
                                .border_color(colors.panel),
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_theme_sheet(window, cx);
                        })),
                ),
        )
}
