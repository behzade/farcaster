use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px,
};

use crate::app::SessionScreen;
use crate::demo::STARTER_PROMPTS;
use crate::rtl::is_rtl_paragraph;
use crate::views::assets::{MobileIcon, brand_mark, icon};
use crate::views::theme::MobileTheme;

pub(crate) fn render_empty_chat(
    theme: &'static MobileTheme,
    screen: WeakEntity<SessionScreen>,
) -> AnyElement {
    let colors = theme.colors;
    div()
        .id("empty-chat-scroll")
        .size_full()
        .overflow_y_scroll()
        .child(
            div()
                .w_full()
                .min_h_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .px(px(24.))
                .py(px(24.))
                .gap(px(20.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.))
                        .child(brand_mark(56.0))
                        .child(
                            div()
                                .text_size(px(20.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.text)
                                .child("Farcaster"),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
                                .text_color(colors.muted)
                                .text_center()
                                .child("Local mobile preview · tap a prompt or start typing below"),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .max_w(px(360.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .children(STARTER_PROMPTS.iter().enumerate().map(|(ix, prompt)| {
                            let prompt_text = (*prompt).to_owned();
                            let screen = screen.clone();
                            let rtl = is_rtl_paragraph(prompt);
                            let display_prompt = if rtl {
                                crate::rtl::anchor_rtl_line(prompt)
                            } else {
                                prompt_text.clone()
                            };
                            div()
                                .id(("starter-prompt", ix))
                                .w_full()
                                .min_h(px(46.))
                                .rounded(px(12.))
                                .bg(colors.panel)
                                .border_1()
                                .border_color(colors.border.alpha(0.5))
                                .px(px(14.))
                                .py(px(11.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(10.))
                                .active(|btn| btn.bg(colors.highlight))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(14.))
                                        .text_color(colors.text)
                                        .when(rtl, |text| text.text_right())
                                        .child(display_prompt),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(colors.accent)
                                        .child(icon(MobileIcon::ArrowUp, px(15.))),
                                )
                                .on_click(move |_, window, cx| {
                                    let _ = screen.update(cx, |this, cx| {
                                        this.send_prompt(prompt_text.clone(), window, cx);
                                    });
                                })
                        })),
                ),
        )
        .into_any_element()
}
