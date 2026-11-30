use farcaster_chat_ui::composer::{ComposerAction, composer_primary_action};
use farcaster_pairing::sessions::Delivery;
use gpui::component::Disableable as _;
use gpui::component::button::{Button, ButtonVariants as _};
use gpui::component::input::{Textarea, TextareaState};
use gpui::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, Context, Div, Edges, Entity, InteractiveElement as _,
    IntoElement as _, ParentElement as _, Pixels, StatefulInteractiveElement as _, Styled as _,
    Transformation, div, img, percentage, px, rgba,
};

use crate::app::{DictationStatus, DraftAttachment, SessionScreen};

use super::assets::{MobileIcon, icon, microphone, ui_font};
use super::theme::MobileTheme;

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_composer(
    composer: &Entity<TextareaState>,
    attachment: Option<&DraftAttachment>,
    session: farcaster_pairing::sessions::MachineSessionId,
    focused: bool,
    connected: bool,
    running: bool,
    starting_chat: bool,
    dictation: Option<DictationStatus>,
    queued: usize,
    steering: usize,
    error: Option<&str>,
    theme: &MobileTheme,
    insets: Edges<Pixels>,
    cx: &Context<SessionScreen>,
) -> Div {
    let colors = theme.colors;
    let has_content = attachment.is_some() || !composer.read(cx).value().trim().is_empty();
    let action = composer_primary_action(has_content, connected && !starting_chat, false, running);
    let dictating = dictation == Some(DictationStatus::Recording);
    let voice_active = dictation.is_some();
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
                .when(dictating, |card| {
                    card.child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.muted)
                            .child("Recording"),
                    )
                })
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
                .when_some(attachment, |card, attachment| {
                    card.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .when_some(attachment.preview.as_ref(), |row, preview| {
                                row.child(img(preview.clone()).w(px(76.)).h(px(56.)))
                            })
                            .when_some(attachment.file_name(), |row, filename| {
                                row.child(icon(MobileIcon::Paperclip, px(16.))).child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(13.))
                                        .child(filename.to_owned()),
                                )
                            })
                            .child(
                                Button::new("remove-composer-attachment")
                                    .ghost()
                                    .size(px(44.))
                                    .accessibility_label("Remove attachment")
                                    .child(icon(MobileIcon::X, px(16.)))
                                    .on_click(cx.listener(move |screen, _, _, cx| {
                                        screen.remove_attachment(session, cx);
                                    })),
                            ),
                    )
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap(px(8.))
                        .when(cfg!(target_os = "android"), |bar| {
                            bar.child(attach_button(session, cx))
                        })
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
                        .child(
                            if cfg!(target_os = "android")
                                && (!has_content || voice_active)
                                && !starting_chat
                            {
                                Button::new("composer-dictate")
                                    .ghost()
                                    .size(px(56.))
                                    .p_0()
                                    .disabled(!dictating && voice_active)
                                    .accessibility_label(if dictating {
                                        "Send voice message"
                                    } else if voice_active {
                                        "Saving voice message"
                                    } else {
                                        "Record voice message"
                                    })
                                    .child(if dictating {
                                        div()
                                            .text_color(colors.accent)
                                            .child(icon(MobileIcon::Stop, px(20.)))
                                            .into_any_element()
                                    } else if voice_active {
                                        progress_icon("voice-progress")
                                    } else {
                                        microphone(colors.text).into_any_element()
                                    })
                                    .on_click(cx.listener(move |screen, _, window, cx| {
                                        cx.stop_propagation();
                                        if screen.remote_selected_key() == Some(session) {
                                            screen.toggle_dictation(window, cx);
                                        }
                                    }))
                                    .into_any_element()
                            } else {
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
                            },
                        ),
                ),
        )
}

fn attach_button(
    session: farcaster_pairing::sessions::MachineSessionId,
    cx: &Context<SessionScreen>,
) -> impl gpui::IntoElement {
    Button::new("attach-composer-file")
        .ghost()
        .size(px(48.))
        .p_0()
        .accessibility_label("Attach file")
        .child(icon(MobileIcon::Paperclip, px(18.)))
        .on_click(cx.listener(move |screen, _, _, cx| screen.choose_attachment(session, cx)))
}

fn progress_icon(id: &'static str) -> gpui::AnyElement {
    icon(MobileIcon::SpinnerGap, px(20.))
        .with_animation(
            id,
            Animation::new(std::time::Duration::from_millis(800)).repeat(),
            |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
}
