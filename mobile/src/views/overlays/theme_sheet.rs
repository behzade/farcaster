use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, Edges, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px,
};

use crate::app::SessionScreen;
use crate::views::assets::{MobileIcon, icon};
use crate::views::theme::{MobileTheme, built_in_themes};

use super::theme_swatches;

pub(crate) fn render_theme_sheet(
    active_theme: &'static MobileTheme,
    insets: Edges<Pixels>,
    screen: WeakEntity<SessionScreen>,
) -> AnyElement {
    let colors = active_theme.colors;
    let dismiss = screen.clone();
    let close_btn = screen.clone();

    div()
        .id("theme-sheet-scrim")
        .absolute()
        .inset_0()
        .bg(colors.backdrop)
        .flex()
        .flex_col()
        .justify_end()
        .on_click(move |_, _, cx| {
            let _ = dismiss.update(cx, |this, cx| this.close_overlays(cx));
        })
        .child(
            div()
                .id("theme-sheet-panel")
                .w_full()
                .rounded_t(px(20.))
                .bg(colors.panel)
                .border_t_1()
                .border_color(colors.border.alpha(0.65))
                .shadow(active_theme.surface_shadow())
                .pl(insets.left)
                .pr(insets.right)
                .pb(insets.bottom + px(14.))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                // Sheet drag handle
                .child(
                    div()
                        .w_full()
                        .pt(px(10.))
                        .pb(px(4.))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .w(px(36.))
                                .h(px(4.))
                                .rounded_full()
                                .bg(colors.border.alpha(0.8)),
                        ),
                )
                // Title row
                .child(
                    div()
                        .px(px(18.))
                        .py(px(8.))
                        .flex()
                        .items_center()
                        .justify_between()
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
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(colors.text)
                                        .child("Farcaster themes"),
                                ),
                        )
                        .child(
                            div()
                                .id("close-theme-sheet")
                                .size(px(38.))
                                .rounded(px(10.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(colors.muted)
                                .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
                                .child(icon(MobileIcon::X, px(18.)))
                                .on_click(move |_, _, cx| {
                                    let _ =
                                        close_btn.update(cx, |this, cx| this.close_overlays(cx));
                                }),
                        ),
                )
                // Theme cards
                .child(
                    div()
                        .px(px(14.))
                        .pt(px(4.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .children(built_in_themes().iter().enumerate().map(|(ix, candidate)| {
                            let selected = candidate.name == active_theme.name;
                            let screen = screen.clone();
                            div()
                                .id(("theme-option", ix))
                                .w_full()
                                .min_h(px(56.))
                                .rounded(px(12.))
                                .px(px(14.))
                                .py(px(10.))
                                .bg(if selected {
                                    colors.highlight
                                } else {
                                    colors.surface
                                })
                                .border_1()
                                .border_color(if selected {
                                    colors.accent
                                } else {
                                    colors.border.alpha(0.45)
                                })
                                .active(|row| row.bg(colors.highlight))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(12.))
                                        .child(theme_preview_chip(candidate))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(1.))
                                                .child(
                                                    div()
                                                        .text_size(px(14.))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(colors.text)
                                                        .child(candidate.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(12.))
                                                        .text_color(colors.muted)
                                                        .child(candidate.appearance.label()),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(theme_swatches(candidate))
                                        .child(
                                            div()
                                                .size(px(20.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(selected, |slot| {
                                                    slot.text_color(colors.accent).child(icon(
                                                        MobileIcon::CheckCircle,
                                                        px(18.),
                                                    ))
                                                }),
                                        ),
                                )
                                .on_click(move |_, _, cx| {
                                    let _ = screen
                                        .update(cx, |this, cx| this.select_theme(candidate, cx));
                                })
                        })),
                ),
        )
        .into_any_element()
}

fn theme_preview_chip(theme: &MobileTheme) -> AnyElement {
    let c = theme.colors;
    div()
        .w(px(36.))
        .h(px(32.))
        .rounded(px(8.))
        .bg(c.canvas)
        .border_1()
        .border_color(c.border)
        .p(px(4.))
        .flex()
        .flex_col()
        .justify_between()
        .child(div().w(px(18.)).h(px(4.)).rounded(px(2.)).bg(c.highlight))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().w(px(14.)).h(px(3.)).rounded(px(1.5)).bg(c.text))
                .child(div().size(px(6.)).rounded_full().bg(c.accent)),
        )
        .into_any_element()
}
