use gpui::component::button::{Button, ButtonVariants as _};
use gpui::component::input::{Input, InputState, Textarea, TextareaState};
use gpui::component::switch::Switch;
use gpui::component::{Disableable as _, Sizable as _, Size};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, BackGesturePhase, Div, Edges, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, RenderOnce, Rgba, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};

use crate::app::{ConfirmedPeer, PairingStatus, SessionScreen, SettingsTab};
use crate::views::assets::{MONO_FONT_FAMILY, MobileIcon, icon, qr_glyph, ui_font};
use crate::views::theme::{Colors, MobileTheme, built_in_themes};

use super::theme_swatches;

pub(crate) fn render_settings_sheet(
    active_tab: SettingsTab,
    active_theme: &'static MobileTheme,
    grouped: bool,
    pairing: &PairingStatus,
    pairing_input: &Entity<TextareaState>,
    recovery: Option<(&Entity<InputState>, bool, Option<&str>)>,
    machine_name: &Entity<InputState>,
    device_name: &Entity<InputState>,
    pairing_error: Option<&str>,
    insets: Edges<Pixels>,
    viewport_height: Pixels,
    screen: WeakEntity<SessionScreen>,
) -> AnyElement {
    let colors = active_theme.colors;
    let dismiss = screen.clone();
    let dismiss_back = screen.clone();
    let tab_connection = screen.clone();
    let tab_appearance = screen.clone();

    div()
        .id("settings-sheet-scrim")
        .occlude()
        .absolute()
        .inset_0()
        .bg(colors.backdrop)
        .flex()
        .flex_col()
        .justify_end()
        .pb(insets.bottom)
        .on_click(move |_, window, cx| {
            let _ = dismiss.update(cx, |this, cx| this.close_overlays(window, cx));
        })
        .on_back_gesture(move |event, window, cx| {
            if event.phase == BackGesturePhase::Committed {
                let _ = dismiss_back.update(cx, |this, cx| this.close_overlays(window, cx));
            }
        })
        .child(
            div()
                .id("settings-sheet-panel")
                .w_full()
                .max_h(px(600.).min((viewport_height - insets.top - insets.bottom).max(px(0.))))
                .rounded_t(px(16.))
                .bg(colors.panel)
                .border_t_1()
                .border_color(colors.border.alpha(0.6))
                .shadow(active_theme.surface_shadow())
                .pl(insets.left)
                .pr(insets.right)
                .pb(px(14.))
                .flex()
                .flex_col()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(settings_header(colors, screen.clone()))
                .child(
                    div()
                        .px(px(16.))
                        .pb(px(12.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(settings_tab_button(
                            "settings-tab-connection",
                            MobileIcon::Globe,
                            "Connection",
                            active_tab == SettingsTab::Connection,
                            active_theme,
                            move |window, cx| {
                                let _ = tab_connection.update(cx, |this, cx| {
                                    this.set_settings_tab(SettingsTab::Connection, window, cx)
                                });
                            },
                        ))
                        .child(settings_tab_button(
                            "settings-tab-appearance",
                            MobileIcon::PaintRoller,
                            "Appearance",
                            active_tab == SettingsTab::Appearance,
                            active_theme,
                            move |window, cx| {
                                let _ = tab_appearance.update(cx, |this, cx| {
                                    this.set_settings_tab(SettingsTab::Appearance, window, cx)
                                });
                            },
                        )),
                )
                // Active settings page
                .child(
                    div()
                        .id("settings-sheet-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px(px(16.))
                        .child(match active_tab {
                            SettingsTab::Connection => render_connection_tab(
                                active_theme,
                                pairing,
                                pairing_input,
                                recovery,
                                machine_name,
                                device_name,
                                pairing_error,
                                screen,
                            ),
                            SettingsTab::Appearance => {
                                render_appearance_tab(active_theme, grouped, screen)
                            }
                        }),
                ),
        )
        .into_any_element()
}

fn settings_header(colors: Colors, screen: WeakEntity<SessionScreen>) -> impl IntoElement {
    let swipe = screen.clone();
    div()
        .id("settings-sheet-header")
        .flex()
        .flex_col()
        .flex_none()
        .on_scroll(move |event, window, cx| {
            let _ = swipe.update(cx, |this, cx| this.swipe_settings(event, window, cx));
        })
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
                        .bg(colors.border.alpha(0.75)),
                ),
        )
        .child(
            div()
                .px(px(16.))
                .py(px(6.))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_color(colors.muted)
                                .child(icon(MobileIcon::GearSix, px(18.))),
                        )
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.text)
                                .child("Settings"),
                        ),
                )
                .child(
                    div()
                        .id("close-settings-sheet")
                        .role(Role::Button)
                        .aria_label("Close settings")
                        .size(px(44.))
                        .rounded(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(colors.muted)
                        .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
                        .child(icon(MobileIcon::X, px(18.)))
                        .on_click(move |_, window, cx| {
                            let _ = screen.update(cx, |this, cx| this.close_overlays(window, cx));
                        }),
                ),
        )
}

fn settings_tab_button(
    id: &'static str,
    tab_icon: MobileIcon,
    label: &'static str,
    selected: bool,
    theme: &MobileTheme,
    on_press: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let colors = theme.colors;
    div()
        .id(id)
        .role(Role::Tab)
        .aria_label(label)
        .aria_selected(selected)
        .min_h(px(44.))
        .px(px(12.))
        .rounded(px(8.))
        .bg(if selected {
            colors.highlight
        } else {
            colors.surface
        })
        .border_1()
        .border_color(if selected {
            colors.focus_border
        } else {
            colors.border.alpha(0.4)
        })
        .text_color(if selected { colors.text } else { colors.muted })
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(13.))
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .active(|btn| btn.bg(colors.highlight))
        .child(icon(tab_icon, px(15.)))
        .child(label)
        .on_click(move |_, window, cx| on_press(window, cx))
        .into_any_element()
}

fn settings_field(
    id: &'static str,
    label: String,
    action: &'static str,
    disabled: bool,
    input: &Entity<InputState>,
    save: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .child(label.to_owned()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div().min_w_0().flex_1().child(
                        Input::new(input)
                            .with_size(Size::Large)
                            .aria_label(label)
                            .w_full(),
                    ),
                )
                .child(
                    Button::new(id)
                        .primary()
                        .with_size(px(44.))
                        .h(px(44.))
                        .disabled(disabled)
                        .label(action)
                        .on_click(move |_, window, cx| save(window, cx)),
                ),
        )
}

enum PairingAction {
    Cancel,
    Forget,
}

#[derive(IntoElement)]
struct PairingStatusHeader {
    colors: Colors,
    dot: Rgba,
    title: &'static str,
    action: Option<PairingAction>,
    screen: WeakEntity<SessionScreen>,
}

impl RenderOnce for PairingStatusHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            colors,
            dot,
            title,
            action,
            screen,
        } = self;
        let confirmation = window.use_keyed_state("settings-forget-confirm", cx, |_, _| {
            None::<(usize, ConfirmedPeer)>
        });
        let target = screen
            .read_with(cx, |this, _| {
                this.settings_forget_target()
                    .map(|(id, peer)| (id, peer.clone()))
            })
            .ok()
            .flatten();
        if let Some(confirmed) = confirmation.read(cx)
            && Some(confirmed) != target.as_ref()
        {
            confirmation.update(cx, |confirmed, _| *confirmed = None);
        }
        let show_confirmation = confirmation.read(cx).is_some();
        let button = action.map(|action| match action {
            PairingAction::Cancel => {
                let screen = screen.clone();
                pairing_action_button("disconnect-instance-btn", "Cancel", colors, false)
                    .aria_label("Cancel pairing")
                    .on_click(move |_, window, cx| {
                        let _ = screen.update(cx, |this, cx| this.cancel_pairing(window, cx));
                    })
            }
            PairingAction::Forget => {
                let confirmation = confirmation.clone();
                let target = target.clone();
                pairing_action_button("disconnect-instance-btn", "Forget", colors, true)
                    .aria_label("Forget paired machine")
                    .on_click(move |_, _, cx| {
                        confirmation.update(cx, |confirmed, cx| {
                            *confirmed = if confirmed.is_some() {
                                None
                            } else {
                                target.clone()
                            };
                            cx.notify();
                        });
                    })
            }
        });

        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().size(px(8.)).rounded_full().bg(dot))
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(colors.text)
                                    .child(title),
                            ),
                    )
                    .children(button),
            )
            .when_some(target.filter(|_| show_confirmation), |header, target| {
                header.child(forget_confirmation(colors, screen, confirmation, target))
            })
    }
}

fn forget_confirmation(
    colors: Colors,
    screen: WeakEntity<SessionScreen>,
    confirmation: Entity<Option<(usize, ConfirmedPeer)>>,
    target: (usize, ConfirmedPeer),
) -> impl IntoElement {
    let cancel = confirmation.clone();
    div()
        .rounded(px(8.))
        .bg(colors.panel)
        .px(px(10.))
        .py(px(8.))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(13.))
                .text_color(colors.muted)
                .child("Forget this paired machine?"),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(
                    pairing_action_button("cancel-forget-machine", "Cancel", colors, false)
                        .aria_label("Cancel forgetting paired machine")
                        .on_click(move |_, _, cx| {
                            cancel.update(cx, |confirmed, cx| {
                                *confirmed = None;
                                cx.notify();
                            });
                        }),
                )
                .child(
                    pairing_action_button("confirm-forget-machine", "Forget", colors, true)
                        .aria_label("Confirm forgetting paired machine")
                        .on_click(move |_, window, cx| {
                            let approved = confirmation.update(cx, |confirmed, cx| {
                                if confirmed.as_ref() != Some(&target) {
                                    return false;
                                }
                                *confirmed = None;
                                cx.notify();
                                true
                            });
                            if approved {
                                let _ = screen.update(cx, |this, cx| {
                                    if this.settings_forget_target() == Some((target.0, &target.1))
                                    {
                                        this.disconnect_paired(window, cx);
                                    }
                                });
                            }
                        }),
                ),
        )
}

fn pairing_action_button(
    id: &'static str,
    label: &'static str,
    colors: Colors,
    destructive: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .min_h(px(44.))
        .px(px(14.))
        .rounded(px(6.))
        .bg(if destructive {
            colors.error.alpha(0.10)
        } else {
            colors.panel
        })
        .border_1()
        .border_color(colors.border.alpha(0.55))
        .flex()
        .items_center()
        .text_size(px(12.))
        .text_color(if destructive {
            colors.error
        } else {
            colors.text
        })
        .active(|btn| btn.bg(colors.highlight))
        .child(label)
}

fn address_recovery(
    peer: &ConfirmedPeer,
    input: &Entity<InputState>,
    connecting: bool,
    error: Option<&str>,
    colors: Colors,
    screen: WeakEntity<SessionScreen>,
) -> impl IntoElement {
    let submit = screen.clone();
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(settings_field(
            "connect-at-address",
            format!("LAN address for {}", peer.label()),
            if connecting {
                "Connecting…"
            } else {
                "Connect"
            },
            connecting,
            input,
            move |window, cx| {
                let _ = submit.update(cx, |this, cx| this.connect_at_address(window, cx));
            },
        ))
        .children(
            peer.addresses
                .iter()
                .filter(|ip| peer.is_address_enabled(ip))
                .enumerate()
                .map(|(index, ip)| {
                    let address = ip.to_string();
                    let input = input.clone();
                    let screen = screen.clone();
                    Button::new(("use-machine-address", index))
                        .ghost()
                        .h(px(44.))
                        .label(address.clone())
                        .disabled(connecting)
                        .on_click(move |_, window, cx| {
                            input.update(cx, |field, cx| {
                                field.set_value(address.clone(), window, cx)
                            });
                            let _ =
                                screen.update(cx, |this, cx| this.connect_at_address(window, cx));
                        })
                }),
        )
        .when_some(error, |field, message| {
            field.child(
                div()
                    .text_size(px(12.))
                    .text_color(colors.error)
                    .child(message.to_owned()),
            )
        })
}

fn render_connection_tab(
    theme: &'static MobileTheme,
    pairing: &PairingStatus,
    pairing_input: &Entity<TextareaState>,
    recovery: Option<(&Entity<InputState>, bool, Option<&str>)>,
    machine_name: &Entity<InputState>,
    device_name: &Entity<InputState>,
    pairing_error: Option<&str>,
    screen: WeakEntity<SessionScreen>,
) -> AnyElement {
    let colors = theme.colors;
    let open_scan = screen.clone();
    let submit_manual = screen.clone();
    let rename = screen.clone();
    let name_phone = screen.clone();
    let (status_dot, status_title, action) = match pairing {
        PairingStatus::Unpaired => (colors.subtle, "Not connected", None),
        PairingStatus::Connecting => (colors.indicator, "Connecting…", Some(PairingAction::Cancel)),
        PairingStatus::PendingApproval { .. } => (
            colors.indicator,
            "Awaiting approval",
            Some(PairingAction::Cancel),
        ),
        PairingStatus::Paired(_) => (colors.success, "Device paired", Some(PairingAction::Forget)),
    };

    div()
        .pb(px(8.))
        .flex()
        .flex_col()
        .gap(px(14.))
        .when_some(pairing.confirmed_peer().zip(recovery), |section, (peer, (input, connecting, error))| {
            section.child(address_recovery(peer, input, connecting, error, colors, screen.clone()))
        })
        .child(settings_field("name-phone", "This device’s name".into(), "Save", false, device_name, move |window, cx| {
            let _ = name_phone.update(cx, |screen, cx| {
                screen.rename_device(cx);
                screen.dismiss_keyboard(window, cx);
            });
        }))
        // Instance status card
        .child(
            div()
                .w_full()
                .rounded(px(10.))
                .bg(colors.surface)
                .border_1()
                .border_color(colors.border.alpha(0.5))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(PairingStatusHeader { colors, dot: status_dot, title: status_title, action, screen })
                .when(matches!(pairing, PairingStatus::Paired(_)), |card| {
                    card.child(settings_field("rename-machine", "Paired machine name".into(), "Save", false, machine_name, move |window, cx| {
                        let _ = rename.update(cx, |screen, cx| {
                            screen.rename_machine(cx);
                            screen.dismiss_keyboard(window, cx);
                        });
                    }))
                })
                .child(match pairing {
                    PairingStatus::Paired(peer) => div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .font_family(MONO_FONT_FAMILY)
                                .text_size(px(12.))
                                .text_color(colors.link)
                                .child(icon(MobileIcon::Globe, px(13.)))
                                .child(peer.addresses.iter().map(ToString::to_string).collect::<Vec<_>>().join(", ")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .font_family(MONO_FONT_FAMILY)
                                .text_size(px(12.))
                                .text_color(colors.muted)
                                .child(icon(MobileIcon::Key, px(13.)))
                                .child(peer.short_peer_id()),
                        )
                        .into_any_element(),
                    PairingStatus::PendingApproval {
                        host,
                        verification_code,
                    } => div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .font_family(MONO_FONT_FAMILY)
                                        .text_size(px(12.))
                                        .text_color(colors.link)
                                        .child(icon(MobileIcon::Globe, px(13.)))
                                        .child(host.clone()),
                                )
                        )
                        .child(
                            div()
                                .rounded(px(8.))
                                .bg(colors.panel)
                                .border_1()
                                .border_color(colors.border.alpha(0.5))
                                .px(px(12.))
                                .py(px(10.))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(colors.muted)
                                        .child("Confirm code on desktop"),
                                )
                                .child(
                                    div()
                                        .font_family(MONO_FONT_FAMILY)
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(colors.text)
                                        .child(verification_code.clone()),
                                ),
                        )
                        .into_any_element(),
                    PairingStatus::Connecting => div()
                        .text_size(px(12.))
                        .text_color(colors.muted)
                        .child("Contacting the inviting device…")
                        .into_any_element(),
                    PairingStatus::Unpaired => div()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(colors.muted)
                        .child("Scan the QR code in Farcaster Desktop → Settings → Connections to pair over your network.")
                        .into_any_element(),
                }),
        )
        .when(matches!(pairing, PairingStatus::Unpaired | PairingStatus::Paired(_)), |section| section.when(cfg!(target_os="android"), |section| section.child(
            div()
                .id("open-qr-scanner-btn")
                .role(Role::Button)
                .aria_label("Scan QR code")
                .w_full()
                .h(px(46.))
                .rounded(px(10.))
                .bg(colors.accent)
                .text_color(colors.canvas)
                .px(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(14.))
                .active(|btn| btn.bg(colors.accent_active))
                .child(qr_glyph(18.0, colors.canvas))
                .child("Scan QR code")
                .on_click(move |_, window, cx| {
                    let _ = open_scan.update(cx, |this, cx| this.open_qr_scanner(window, cx));
                }),
        ))
        // Manual pairing URL entry
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.muted)
                        .child("Or paste the pairing URL"),
                )
                .child(
                    div()
                        .w_full()
                        .rounded(px(8.))
                        .bg(colors.composer)
                        .border_1()
                        .border_color(colors.border.alpha(0.6))
                        .px(px(10.))
                        .py(px(8.))
                        .child(
                            Textarea::new(pairing_input)
                                .appearance(false)
                                .bordered(false)
                                .w_full()
                                .font(ui_font())
                                .text_size(px(13.))
                                .line_height(px(19.))
                                .text_color(colors.text),
                        ),
                )
                .when_some(pairing_error, |section, error| {
                    section.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .text_size(px(12.))
                            .text_color(colors.error)
                            .child(icon(MobileIcon::WarningCircle, px(14.)))
                            .child(error.to_owned()),
                    )
                })
                .child(
                    div()
                        .id("submit-manual-pairing-btn")
                        .role(Role::Button)
                        .aria_label("Pair device")
                        .w_full()
                        .h(px(46.))
                        .rounded(px(8.))
                        .bg(colors.surface)
                        .border_1()
                        .border_color(colors.border.alpha(0.55))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(colors.text)
                        .active(|btn| btn.bg(colors.highlight))
                        .child("Pair device")
                        .on_click(move |_, window, cx| {
                            let _ = submit_manual
                                .update(cx, |this, cx| this.submit_manual_pairing(window, cx));
                        }),
                ),
        ))
        .into_any_element()
}

fn render_appearance_tab(
    active_theme: &'static MobileTheme,
    grouped: bool,
    screen: WeakEntity<SessionScreen>,
) -> AnyElement {
    let colors = active_theme.colors;
    let grouping = screen.clone();
    div()
        .pb(px(8.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            Switch::new("group-sessions-by-project")
                .min_h(px(44.))
                .label("Group sessions by project")
                .checked(grouped)
                .color(colors.accent)
                .on_change(move |checked, _, cx| {
                    let _ = grouping.update(cx, |this, cx| this.set_session_grouping(*checked, cx));
                }),
        )
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .child("Theme"),
        )
        .children(built_in_themes().iter().enumerate().map(|(ix, candidate)| {
            let selected = candidate.name == active_theme.name;
            let screen = screen.clone();
            div()
                .id(("theme-option", ix))
                .role(Role::Button)
                .aria_label(candidate.name.clone())
                .aria_selected(selected)
                .w_full()
                .min_h(px(54.))
                .rounded(px(10.))
                .px(px(12.))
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
                                    slot.text_color(colors.accent)
                                        .child(icon(MobileIcon::CheckCircle, px(18.)))
                                }),
                        ),
                )
                .on_click(move |_, _, cx| {
                    let _ = screen.update(cx, |this, cx| this.select_theme(candidate, cx));
                })
        }))
        .into_any_element()
}

fn theme_preview_chip(theme: &MobileTheme) -> AnyElement {
    let c = theme.colors;
    div()
        .w(px(36.))
        .h(px(32.))
        .rounded(px(6.))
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
