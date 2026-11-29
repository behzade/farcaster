use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Focusable, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Window, div, list, px,
};

use crate::views::assets::{MobileIcon, icon, ui_font};
use crate::views::composer::render_composer;
use crate::views::header::render_header;
use crate::views::overlays::{render_session_drawer, render_theme_sheet};
use crate::views::transcript::{render_empty_chat, render_transcript_row};

use super::{Overlay, SessionScreen};

impl Render for SessionScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let colors = theme.colors;
        let screen = cx.entity().downgrade();

        let visible = window.fully_visible_bounds();
        let viewport = window.viewport_size();
        let insets = gpui::Edges {
            top: visible.origin.y,
            left: visible.origin.x,
            right: (viewport.width - visible.right()).max(px(0.)),
            bottom: (viewport.height - visible.bottom()).max(px(0.)),
        };
        #[cfg(target_os = "android")]
        let insets = match self.android_insets {
            Some(insets) => insets.map(|&value| px(value as f32 / window.scale_factor())),
            None => crate::platform::android::with_content_insets(insets),
        };

        let session = self.store.active_session();
        let items = session.conversation.items.clone();
        let item_count = items.len();

        let composer_focused =
            self.composer_focused || self.composer.read(cx).focus_handle(cx).is_focused(window);
        let scrolled_away = item_count > 0
            && !self.rows.is_following_tail()
            && self.rows.is_scrolled_to_end() == Some(false);

        let viewport_width = f32::from(viewport.width - insets.left - insets.right);
        let expanded = self.expanded.clone();
        let playing = self.playing;
        let list_screen = screen.clone();
        let empty_screen = screen.clone();

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font(ui_font())
            .bg(colors.canvas)
            .text_color(colors.text)
            .child(render_header(session, playing, theme, insets, cx))
            // Transcript region + floating Jump-to-latest pill
            .child(
                div()
                    .id("transcript-region")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .pl(insets.left)
                    .pr(insets.right)
                    .when(composer_focused, |region| {
                        region.on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_keyboard(window, cx);
                            cx.notify();
                        }))
                    })
                    .child(if item_count == 0 {
                        render_empty_chat(theme, empty_screen)
                    } else {
                        list(self.rows.clone(), move |index, _, _| {
                            render_transcript_row(
                                index,
                                &items[index],
                                index + 1 == item_count,
                                playing,
                                &expanded,
                                viewport_width,
                                theme,
                                list_screen.clone(),
                            )
                        })
                        .size_full()
                        .into_any_element()
                    })
                    .when(scrolled_away, |container| {
                        container.child(
                            div()
                                .absolute()
                                .bottom(px(12.))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .id("jump-to-latest-pill")
                                        .h(px(38.))
                                        .px(px(14.))
                                        .rounded_full()
                                        .bg(colors.panel)
                                        .border_1()
                                        .border_color(colors.accent.alpha(0.75))
                                        .shadow(theme.subtle_shadow())
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(colors.text)
                                        .active(|pill| pill.bg(colors.highlight))
                                        .child(
                                            div()
                                                .text_color(colors.accent)
                                                .child(icon(MobileIcon::ArrowDown, px(15.))),
                                        )
                                        .child(if self.playing {
                                            "Follow live"
                                        } else {
                                            "Jump to latest"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.jump_to_latest(cx);
                                        })),
                                ),
                        )
                    }),
            )
            .child(render_composer(
                &self.composer,
                composer_focused,
                playing,
                theme,
                insets,
                cx,
            ))
            // Modal overlays (Drawer or Theme Sheet)
            .when(self.overlay == Overlay::Drawer, |root| {
                root.child(render_session_drawer(
                    &self.store,
                    theme,
                    insets,
                    screen.clone(),
                ))
            })
            .when(self.overlay == Overlay::ThemeSheet, |root| {
                root.child(render_theme_sheet(theme, insets, screen))
            })
    }
}
