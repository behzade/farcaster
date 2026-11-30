use gpui::component::button::{Button, ButtonVariants as _};
use gpui::component::input::{Textarea, TextareaState};
use gpui::component::{Disableable as _, Sizable as _};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, BackGesturePhase, Edges, Entity, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, ease_in_out, px, uniform_list,
};

use crate::app::MachineGroup;
use crate::app::{DRAWER_ANIMATION, PairingStatus, SessionScreen, SettingsTab};
use crate::views::assets::{FARSI_FONT_FAMILY, MobileIcon, icon, ui_font};
use crate::views::theme::MobileTheme;

enum Entry {
    Machine(usize),
    Session(usize, usize),
    More,
    Empty,
}

/// Desktop-aligned left session rail (`colors.composer` surface, top search field
/// with new-session icon button, project-grouped session rows, and bottom settings
/// gear footer).
pub(crate) fn render_session_drawer(
    groups: Vec<MachineGroup>,
    selected: Option<farcaster_pairing::sessions::MachineSessionId>,
    can_create: bool,
    closing: bool,
    pinned: bool,
    width: Pixels,
    search: &Entity<TextareaState>,
    pairing: &PairingStatus,
    theme: &'static MobileTheme,
    insets: Edges<Pixels>,
    screen: WeakEntity<SessionScreen>,
    _cx: &App,
) -> AnyElement {
    let colors = theme.colors;
    let dismiss = screen.clone();
    let dismiss_back = screen.clone();
    let close_btn = screen.clone();
    let new_chat = screen.clone();
    let owner = pairing.confirmed_peer().and_then(|p| p.device_id());
    let open_settings = screen.clone();
    let open_connection = screen.clone();
    let load_more = screen.clone();
    let (connection_label, connection_color) = match pairing {
        PairingStatus::Paired(peer) => (peer.label(), colors.success),
        PairingStatus::Connecting => ("Connecting…".to_owned(), colors.indicator),
        PairingStatus::PendingApproval { .. } => ("Pending approval".to_owned(), colors.indicator),
        PairingStatus::Unpaired => ("Unpaired".to_owned(), colors.subtle),
    };

    let mut entries = Vec::new();
    for (g, group) in groups.iter().enumerate() {
        entries.push(Entry::Machine(g));
        entries.extend((0..group.sessions.len()).map(|i| Entry::Session(g, i)));
        if group.sessions.is_empty() {
            entries.push(Entry::Empty);
        }
        if group.active && group.more {
            entries.push(Entry::More);
        }
    }

    div()
        .id("drawer-scrim")
        .absolute()
        .inset_0()
        .when(pinned, |el| el.right_auto().w(width))
        .flex()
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
                .id("session-drawer-panel")
                .absolute()
                .top_0()
                .bottom_0()
                .w(width)
                .bg(colors.composer)
                .border_r_1()
                .border_color(colors.border.alpha(0.45))
                .shadow(theme.surface_shadow())
                .pt(insets.top)
                .pb(insets.bottom)
                .pl(insets.left)
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                // Top search & new-session row (mirrors desktop session-search-header)
                .child(
                    div()
                        .flex_none()
                        .px(px(12.))
                        .pt(px(10.))
                        .pb(px(10.))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(38.))
                                .rounded(px(6.))
                                .bg(colors.panel)
                                .border_1()
                                .border_color(colors.border.alpha(0.45))
                                .px(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_none()
                                        .text_color(colors.subtle)
                                        .child(icon(MobileIcon::MagnifyingGlass, px(15.))),
                                )
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Textarea::new(search)
                                            .appearance(false)
                                            .bordered(false)
                                            .w_full()
                                            .font(ui_font())
                                            .text_size(px(13.))
                                            .line_height(px(18.))
                                            .text_color(colors.text),
                                    ),
                                ),
                        )
                        .child(
                            Button::new("new-chat")
                                .ghost()
                                .with_size(px(38.))
                                .disabled(!can_create)
                                .accessibility_label("New chat")
                                .child(icon(MobileIcon::Plus, px(17.)))
                                .on_click(move |_, window, cx| {
                                    let _ = new_chat.update(cx, |screen, cx| {
                                        if let Some(owner) = owner {
                                            screen.start_new_chat(owner, window, cx)
                                        }
                                    });
                                }),
                        )
                        .when(!pinned, |row| {
                            row.child(
                                div()
                                    .id("close-drawer")
                                    .size(px(38.))
                                    .flex_none()
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(colors.muted)
                                    .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
                                    .child(icon(MobileIcon::X, px(17.)))
                                    .on_click(move |_, window, cx| {
                                        let _ = close_btn.update(cx, |this, cx| {
                                            this.close_overlays(window, cx);
                                        });
                                    }),
                            )
                        }),
                )
                .child({
                    uniform_list("drawer-session-list", entries.len(), move |range, _, _| {
                        range
                            .map(|index| {
                                let (group, session) = match entries[index] {
                                    Entry::Session(g, i) => (&groups[g], &groups[g].sessions[i]),
                                    Entry::Machine(g) => {
                                        let group = &groups[g];
                                        let screen = screen.clone();
                                        let key = group.key.clone();
                                        return div()
                                            .id(("drawer-machine", index))
                                            .h(px(53.))
                                            .px(px(12.))
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .truncate()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .child(group.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .text_color(colors.muted)
                                                    .child(group.status),
                                            )
                                            .on_click(move |_, window, cx| {
                                                let _ = screen.update(cx, |this, cx| {
                                                    this.switch_machine(&key, window, cx)
                                                });
                                            })
                                            .into_any_element();
                                    }
                                    Entry::Empty => {
                                        return div()
                                            .h(px(53.))
                                            .px(px(12.))
                                            .text_color(colors.muted)
                                            .child("No sessions loaded")
                                            .into_any_element();
                                    }
                                    Entry::More => {
                                        let load_more = load_more.clone();
                                        return div()
                                            .h(px(53.))
                                            .px(px(8.))
                                            .child(
                                                div()
                                                    .id("more-sessions")
                                                    .p(px(12.))
                                                    .text_color(colors.accent)
                                                    .child("More sessions")
                                                    .on_click(move |_, _, cx| {
                                                        let _ = load_more.update(cx, |this, cx| {
                                                            if this.machine_id() == owner {
                                                                this.refresh_catalog(true, cx);
                                                            }
                                                        });
                                                    }),
                                            )
                                            .into_any_element();
                                    }
                                };
                                let id = session.id;
                                let active = group.active && selected == Some(id);
                                let screen = screen.clone();
                                let status_color = if session.running {
                                    colors.indicator
                                } else {
                                    colors.subtle
                                };
                                let preview = if session.preview.is_empty() {
                                    session.project.clone()
                                } else {
                                    format!("{} · {}", session.project, session.preview)
                                };
                                let rtl_preview = crate::rtl::is_rtl_paragraph(&preview);

                                let row = div()
                                    .id(format!("drawer-session-{}-{}", id.machine, id.local))
                                    .w_full()
                                    .h(px(50.))
                                    .rounded(px(6.))
                                    .px(px(12.))
                                    .py(px(8.))
                                    .bg(if active {
                                        colors.highlight
                                    } else {
                                        colors.panel
                                    })
                                    .active(|row| row.bg(colors.highlight))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.))
                                            .child(
                                                div()
                                                    .w_full()
                                                    .truncate()
                                                    .text_size(px(13.))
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
                                                    .w_full()
                                                    .truncate()
                                                    .text_size(px(12.))
                                                    .text_color(colors.subtle)
                                                    .when(rtl_preview, |el| {
                                                        el.font_family(FARSI_FONT_FAMILY)
                                                            .text_right()
                                                    })
                                                    .child(if rtl_preview {
                                                        crate::rtl::anchor_rtl_line(&preview)
                                                    } else {
                                                        preview
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .size(px(7.))
                                            .rounded_full()
                                            .flex_none()
                                            .bg(status_color),
                                    )
                                    .on_click(move |_, window, cx| {
                                        let _ = screen.update(cx, |this, cx| {
                                            this.select_session(id, window, cx)
                                        });
                                    });
                                div().h(px(53.)).px(px(8.)).child(row).into_any_element()
                            })
                            .collect()
                    })
                    .flex_1()
                    .min_h_0()
                    .into_any_element()
                })
                // Bottom sidebar footer (mirrors desktop session-sidebar-footer with GearSix)
                .child(
                    div()
                        .flex_none()
                        .h(px(52.))
                        .px(px(10.))
                        .border_t_1()
                        .border_color(colors.border.alpha(0.35))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("sidebar-settings-btn")
                                .h(px(38.))
                                .px(px(10.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(colors.muted)
                                .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
                                .child(icon(MobileIcon::GearSix, px(18.)))
                                .child("Settings")
                                .on_click(move |_, window, cx| {
                                    let _ = open_settings.update(cx, |this, cx| {
                                        this.open_settings(SettingsTab::Connection, window, cx)
                                    });
                                }),
                        )
                        .child(
                            div()
                                .id("sidebar-connection-status")
                                .h(px(32.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(12.))
                                .text_color(colors.subtle)
                                .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
                                .child(
                                    div()
                                        .size(px(6.))
                                        .rounded_full()
                                        .flex_none()
                                        .bg(connection_color),
                                )
                                .child(div().max_w(px(128.)).truncate().child(connection_label))
                                .on_click(move |_, window, cx| {
                                    let _ = open_connection.update(cx, |this, cx| {
                                        this.open_settings(SettingsTab::Connection, window, cx)
                                    });
                                }),
                        ),
                )
                .with_animation(
                    ("drawer-panel-motion", usize::from(closing)),
                    Animation::new(DRAWER_ANIMATION).with_easing(ease_in_out),
                    move |panel, progress| {
                        let visible = if closing { 1.0 - progress } else { progress };
                        panel.left(if pinned {
                            px(0.)
                        } else {
                            -width * (1.0 - visible)
                        })
                    },
                ),
        )
        .with_animation(
            ("drawer-scrim-motion", usize::from(closing)),
            Animation::new(DRAWER_ANIMATION).with_easing(ease_in_out),
            move |scrim, progress| {
                let visible = if closing { 1.0 - progress } else { progress };
                scrim.bg(colors.backdrop.alpha(if pinned {
                    0.
                } else {
                    colors.backdrop.a * visible
                }))
            },
        )
        .into_any_element()
}
