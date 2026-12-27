use farcaster_chat_ui::composer::{ContextMeterColors, context_meter};
use farcaster_pairing::sessions::{Controls, Delivery};
use farcaster_sessions::{ComposerAction, composer_primary_action};
use gpui::component::Disableable as _;
use gpui::component::button::{Button, ButtonVariants as _};
use gpui::component::input::{Textarea, TextareaState};
use gpui::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui::component::popover::Popover;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, Context, Div, Edges, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, StatefulInteractiveElement as _, Styled as _,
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
    connecting: bool,
    running: bool,
    starting_chat: bool,
    stopping: bool,
    controls: &Controls,
    context_percent: Option<u8>,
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
    let voice_control = cfg!(target_os = "android") && (!starting_chat || voice_active);
    // Let an active recording finish before a text submission starts the same chat.
    let text_disabled = session.local < 0 && voice_active;
    let show_stop = controls.can_stop && action == Some(ComposerAction::Stop) && !voice_active;
    let action_size = px(48.);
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
                .shadow(theme.subtle_shadow())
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
                            .when_some(attachment.inline(), |row, inline| {
                                row.child(
                                    delivery_button("composer-file-delivery", inline)
                                        .disabled(voice_active || starting_chat)
                                        .on_click(cx.listener(move |screen, _, _, cx| {
                                            screen.toggle_attachment_inline(session, cx);
                                        })),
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
                        .gap(px(2.))
                        .when(cfg!(target_os = "android"), |bar| {
                            bar.child(attach_button(session, cx))
                        })
                        .child(control_bar(
                            session,
                            controls,
                            context_percent,
                            connected && !running && !starting_chat,
                            theme,
                            cx,
                        ))
                        .when(!connected && !connecting, |row| {
                            row.child(
                                div()
                                    .id("reconnect-device")
                                    .role(gpui::Role::Button)
                                    .aria_label("Find paired machine")
                                    .flex_none()
                                    .min_h(px(44.))
                                    .rounded(px(8.))
                                    .flex()
                                    .items_center()
                                    .px(px(12.))
                                    .text_color(colors.accent)
                                    .active(|button| button.bg(colors.highlight))
                                    .child("Find machine")
                                    .on_click(cx.listener(|screen, _, window, cx| {
                                        screen.open_settings(
                                            crate::app::SettingsTab::Connection,
                                            window,
                                            cx,
                                        )
                                    })),
                            )
                        })
                        .when(voice_control, |row| {
                            row.child(
                                Button::new("composer-dictate")
                                    .ghost()
                                    .size(px(44.))
                                    .flex_none()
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
                                            .size(px(32.))
                                            .rounded_full()
                                            .border_1()
                                            .border_color(colors.accent)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(microphone(colors.accent))
                                            .into_any_element()
                                    } else if voice_active {
                                        progress_icon("voice-progress", colors.accent)
                                    } else {
                                        microphone(colors.text).into_any_element()
                                    })
                                    .on_click(cx.listener(move |screen, _, window, cx| {
                                        cx.stop_propagation();
                                        if screen.remote_selected_key() == Some(session) {
                                            screen.toggle_dictation(window, cx);
                                        }
                                    })),
                            )
                        })
                        .when(show_stop, |row| {
                            row.child(
                                Button::new("composer-stop-run")
                                    .ghost()
                                    .size(action_size)
                                    .flex_none()
                                    .p_0()
                                    .disabled(stopping)
                                    .accessibility_label(ComposerAction::Stop.label())
                                    .child(
                                        div()
                                            .rounded_full()
                                            .p(px(6.))
                                            .bg(colors.highlight)
                                            .text_color(colors.error)
                                            .child(icon(MobileIcon::Stop, px(18.))),
                                    )
                                    .on_click(cx.listener(move |screen, _, _, cx| {
                                        cx.stop_propagation();
                                        screen.stop_run(session, cx);
                                    })),
                            )
                        })
                        .when(!show_stop, |row| match action {
                            Some(primary @ (ComposerAction::Send | ComposerAction::Steer)) => {
                                let steer = primary == ComposerAction::Steer;
                                let delivery = if steer {
                                    Delivery::Steer
                                } else {
                                    Delivery::Queue
                                };
                                let button = Button::new("composer-primary-action")
                                    .min_h(px(44.))
                                    .flex_none()
                                    .disabled(text_disabled)
                                    .accessibility_label(primary.label())
                                    .when(steer, |button| {
                                        button
                                            .primary()
                                            .px(px(10.))
                                            .rounded(px(8.))
                                            .child(div().text_size(px(12.)).child(primary.label()))
                                    })
                                    .when(!steer, |button| {
                                        button
                                            .ghost()
                                            .size(action_size)
                                            .p_0()
                                            .child(icon(MobileIcon::ArrowUp, px(18.)))
                                    })
                                    .on_click(cx.listener(move |screen, _, window, cx| {
                                        cx.stop_propagation();
                                        screen.send_from_composer(session, delivery, window, cx);
                                    }));
                                let actions =
                                    div().flex_none().flex().items_center().gap(px(6.)).when(
                                        steer,
                                        |actions| {
                                            actions.child(
                                                Button::new("composer-queue")
                                                    .secondary()
                                                    .min_h(px(44.))
                                                    .px(px(10.))
                                                    .rounded(px(8.))
                                                    .flex_none()
                                                    .disabled(text_disabled)
                                                    .accessibility_label("Queue message")
                                                    .child(div().text_size(px(12.)).child("Queue"))
                                                    .on_click(cx.listener(
                                                        move |screen, _, window, cx| {
                                                            cx.stop_propagation();
                                                            screen.send_from_composer(
                                                                session,
                                                                Delivery::Queue,
                                                                window,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                            )
                                        },
                                    );
                                row.child(actions.child(button))
                            }
                            _ if !voice_control => row.child(div().flex_none().w(action_size)),
                            _ => row,
                        }),
                ),
        )
        .when(queued > 0 || steering > 0, |composer| {
            let status = match (steering, queued) {
                (0, n) => format!("{n} queued"),
                (n, 0) => format!("{n} steering"),
                (s, q) => format!("{s} steering · {q} queued"),
            };
            composer.child(
                div()
                    .pt(px(4.))
                    .text_size(px(12.))
                    .text_color(colors.muted)
                    .child(status),
            )
        })
}

fn control_bar(
    session: farcaster_pairing::sessions::MachineSessionId,
    controls: &Controls,
    percent: Option<u8>,
    enabled: bool,
    theme: &MobileTheme,
    cx: &Context<SessionScreen>,
) -> impl IntoElement {
    let selected = controls.models.iter().find(|m| {
        controls
            .selected
            .as_ref()
            .is_some_and(|(p, id)| p == &m.provider && id == &m.id)
    });
    let screen = cx.entity().downgrade();
    let models = controls.models.clone();
    let model_screen = screen.clone();
    let model_btn = Button::new("mobile-model")
        .ghost()
        .min_h(px(44.))
        .px(px(8.))
        .flex_none()
        .accessibility_label("Model")
        .disabled(!enabled || models.is_empty())
        .label(
            selected
                .map(|m| m.name.clone())
                .or_else(|| controls.selected.as_ref().map(|(_, id)| id.clone()))
                .unwrap_or_else(|| "Model".into()),
        )
        .dropdown_menu_with_anchor(gpui::Anchor::BottomRight, move |menu, _, _| {
            let mut menu = menu.scrollable(true);
            for m in &models {
                let s = model_screen.clone();
                let model = m.clone();
                let effort = m.efforts.first().cloned().flatten();
                menu = menu.item(
                    PopupMenuItem::new(format!("{} / {}", m.provider, m.name)).on_click(
                        move |_, _, cx| {
                            let _ = s.update(cx, |screen, cx| {
                                screen.set_controls(
                                    session,
                                    model.provider.clone(),
                                    model.id.clone(),
                                    effort.clone(),
                                    cx,
                                )
                            });
                        },
                    ),
                );
            }
            menu
        });
    let show_effort =
        controls.effort.is_some() || selected.is_some_and(|model| !model.efforts.is_empty());
    let model = selected.cloned();
    let effort = Button::new("mobile-effort")
        .ghost()
        .min_h(px(44.))
        .px(px(8.))
        .flex_none()
        .accessibility_label("Reasoning effort")
        .disabled(!enabled || model.as_ref().is_none_or(|m| m.efforts.is_empty()))
        .label(controls.effort.clone().unwrap_or_else(|| "Default".into()))
        .dropdown_menu_with_anchor(gpui::Anchor::BottomRight, move |menu, _, _| {
            let mut menu = menu.scrollable(true);
            if let Some(m) = &model {
                for level in &m.efforts {
                    let s = screen.clone();
                    let p = m.provider.clone();
                    let id = m.id.clone();
                    let level = level.clone();
                    menu = menu.item(
                        PopupMenuItem::new(level.clone().unwrap_or_else(|| "Default".into()))
                            .on_click(move |_, _, cx| {
                                let _ = s.update(cx, |screen, cx| {
                                    screen.set_controls(
                                        session,
                                        p.clone(),
                                        id.clone(),
                                        level.clone(),
                                        cx,
                                    )
                                });
                            }),
                    );
                }
            }
            menu
        });
    div()
        .id("mobile-composer-controls")
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .overflow_x_scroll()
        .child(div().min_w_0().flex_1())
        .when_some(percent, |bar, percent| {
            let label = format!("Context · {percent}%");
            let colors = theme.colors;
            bar.child(
                Popover::new("mobile-context-details")
                    .anchor(gpui::Anchor::BottomLeft)
                    .trigger(
                        Button::new("mobile-context")
                            .ghost()
                            .flex_none()
                            .min_w(px(40.))
                            .h(px(44.))
                            .p_0()
                            .accessibility_label(label.clone())
                            .child(context_meter(
                                Some(f64::from(percent)),
                                px(18.),
                                ContextMeterColors {
                                    track: colors.border,
                                    normal: colors.text,
                                    warning: colors.warning,
                                    error: colors.error,
                                },
                            )),
                    )
                    .content(move |_, _, _| div().text_size(px(13.)).child(label.clone())),
            )
        })
        .child(model_btn)
        .when(show_effort, |bar| bar.child(effort))
}

pub(super) fn delivery_button(id: &'static str, inline: bool) -> Button {
    Button::new(id)
        .ghost()
        .label(if inline { "Inline" } else { "Link" })
        .accessibility_label(if inline {
            "Send as a file reference"
        } else {
            "Send contents inline"
        })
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

fn progress_icon(id: &'static str, color: gpui::Rgba) -> gpui::AnyElement {
    icon(MobileIcon::SpinnerGap, px(20.))
        .text_color(color)
        .with_animation(
            id,
            Animation::new(std::time::Duration::from_millis(800)).repeat(),
            |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
}
