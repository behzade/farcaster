use gpui::component::input::{Textarea, TextareaState};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, Edges, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, div, px,
};

use crate::app::SessionScreen;

use super::assets::{MobileIcon, icon, ui_font};
use super::theme::MobileTheme;

pub(crate) fn render_composer(
    composer: &Entity<TextareaState>,
    composer_focused: bool,
    playing: bool,
    theme: &MobileTheme,
    insets: Edges<Pixels>,
    cx: &Context<SessionScreen>,
) -> Div {
    let colors = theme.colors;
    let has_draft = !composer.read(cx).value().trim().is_empty();

    div()
        .w_full()
        .flex_none()
        .bg(colors.canvas)
        .pl(insets.left + px(12.))
        .pr(insets.right + px(12.))
        .pt(px(6.))
        .pb(insets.bottom + px(10.))
        .child(
            div()
                .w_full()
                .rounded(px(16.))
                .bg(colors.composer)
                .border_1()
                .border_color(if composer_focused {
                    colors.focus_border
                } else {
                    colors.border.alpha(0.6)
                })
                .shadow(theme.surface_shadow())
                .px(px(12.))
                .pt(px(8.))
                .pb(px(8.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    Textarea::new(composer)
                        .appearance(false)
                        .bordered(false)
                        .w_full()
                        .font(ui_font())
                        .text_size(px(15.))
                        .line_height(px(22.))
                        .text_color(colors.text),
                )
                // Composer footer row (status pill + clear + Send/Stop)
                .child(
                    div()
                        .w_full()
                        .h(px(36.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .id("composer-theme-chip")
                                        .h(px(28.))
                                        .px(px(9.))
                                        .rounded(px(8.))
                                        .bg(colors.surface)
                                        .flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .text_size(px(12.))
                                        .text_color(colors.muted)
                                        .active(|chip| chip.bg(colors.highlight))
                                        .child(div().size(px(6.)).rounded_full().bg(colors.accent))
                                        .child(theme.name.clone())
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_theme_sheet(window, cx);
                                        })),
                                )
                                .when(has_draft, |bar| {
                                    bar.child(
                                        div()
                                            .id("clear-draft-btn")
                                            .h(px(28.))
                                            .px(px(8.))
                                            .rounded(px(8.))
                                            .flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .text_size(px(12.))
                                            .text_color(colors.subtle)
                                            .active(|btn| {
                                                btn.bg(colors.highlight).text_color(colors.text)
                                            })
                                            .child(icon(MobileIcon::Eraser, px(13.)))
                                            .child("Clear")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.clear_composer(window, cx);
                                            })),
                                    )
                                }),
                        )
                        .child(if playing && !has_draft {
                            div()
                                .id("composer-stop-btn")
                                .size(px(36.))
                                .rounded_full()
                                .bg(colors.highlight)
                                .border_1()
                                .border_color(colors.error.alpha(0.65))
                                .text_color(colors.error)
                                .flex()
                                .items_center()
                                .justify_center()
                                .active(|btn| btn.bg(colors.surface))
                                .child(icon(MobileIcon::Stop, px(16.)))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.stop_streaming(cx);
                                }))
                                .into_any_element()
                        } else {
                            div()
                                .id("composer-send-btn")
                                .size(px(36.))
                                .rounded_full()
                                .bg(if has_draft {
                                    colors.accent
                                } else {
                                    colors.surface
                                })
                                .text_color(if has_draft {
                                    colors.canvas
                                } else {
                                    colors.subtle
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(has_draft, |btn| {
                                    btn.active(|btn| btn.bg(colors.accent_active)).on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.send_from_composer(window, cx);
                                        }),
                                    )
                                })
                                .child(icon(MobileIcon::ArrowUp, px(17.)))
                                .into_any_element()
                        }),
                ),
        )
}
