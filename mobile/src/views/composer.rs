use farcaster_chat_ui::composer::{ComposerAction, composer_primary_action};
use farcaster_pairing::sessions::Delivery;
use gpui::component::Disableable as _;
use gpui::component::button::{Button, ButtonVariants as _};
use gpui::component::input::{Textarea, TextareaState};
use gpui::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Div, Edges, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Pixels, StatefulInteractiveElement as _, Styled as _, div, px, rgba,
};

use crate::app::SessionScreen;

use super::assets::{MobileIcon, icon, ui_font};
use super::theme::MobileTheme;

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_composer(
    composer: &Entity<TextareaState>,
    session: i64,
    focused: bool,
    connected: bool,
    running: bool,
    starting_chat: bool,
    queued: usize,
    steering: usize,
    error: Option<&str>,
    theme: &MobileTheme,
    insets: Edges<Pixels>,
    cx: &Context<SessionScreen>,
) -> Div {
    let colors = theme.colors;
    let has_content = !composer.read(cx).value().trim().is_empty();
    let action = composer_primary_action(has_content, connected && !starting_chat, false, running);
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
                .rounded(px(10.))
                .bg(colors.composer)
                .border_1()
                .border_color(if focused {
                    colors.focus_border.alpha(0.6)
                } else {
                    rgba(0)
                })
                .shadow(theme.surface_shadow())
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .when_some(error, |card, error| {
                    card.child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.error)
                            .child(error.to_owned()),
                    )
                })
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
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .when(queued > 0 || steering > 0, |bar| {
                            let status = match (steering, queued) {
                                (0, n) => format!("{n} queued"),
                                (n, 0) => format!("{n} steering"),
                                (s, q) => format!("{s} steering · {q} queued"),
                            };
                            bar.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(colors.muted)
                                    .child(status),
                            )
                        })
                        .child(div().flex_1())
                        .when(!connected, |row| {
                            row.child(
                                div()
                                    .id("reconnect-device")
                                    .px(px(12.))
                                    .py(px(8.))
                                    .text_color(colors.accent)
                                    .child("Reconnect")
                                    .on_click(
                                        cx.listener(|screen, _, _, cx| screen.connect_paired(cx)),
                                    ),
                            )
                        })
                        .child({
                            let primary = if running {
                                ComposerAction::Steer
                            } else {
                                ComposerAction::Send
                            };
                            let delivery = if primary == ComposerAction::Steer {
                                Delivery::Steer
                            } else {
                                Delivery::Queue
                            };
                            let enabled = action == Some(primary);
                            let button = Button::new("composer-primary-action")
                                .ghost()
                                .size(px(56.))
                                .p_0()
                                .accessibility_label(primary.label())
                                .disabled(!enabled)
                                .child(icon(MobileIcon::ArrowUp, px(18.)))
                                .on_click(cx.listener(move |screen, _, window, cx| {
                                    cx.stop_propagation();
                                    screen.send_from_composer(session, delivery, window, cx);
                                }));
                            if running && enabled {
                                let screen = cx.entity().downgrade();
                                button
                                    .context_menu(move |menu, _, _| {
                                        let screen = screen.clone();
                                        menu.item(PopupMenuItem::new("Queue").on_click(
                                            move |_, window, cx| {
                                                let _ = screen.update(cx, |screen, cx| {
                                                    screen.send_from_composer(
                                                        session,
                                                        Delivery::Queue,
                                                        window,
                                                        cx,
                                                    )
                                                });
                                            },
                                        ))
                                    })
                                    .into_any_element()
                            } else {
                                button.into_any_element()
                            }
                        }),
                ),
        )
}
