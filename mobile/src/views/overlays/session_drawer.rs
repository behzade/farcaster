use farcaster_mobile_core::catalog::{DrawerCatalog, DrawerEntry, DrawerSession, drawer_order};

use farcaster_conversation::RunStatus;
use farcaster_pairing::sessions::{MachineSessionId, RemoteRequest as Request, RemoteSession};
use gpui::component::button::{Button, ButtonVariants as _};
use gpui::component::input::{InputEvent, Textarea, TextareaState};
use gpui::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui::component::{Disableable as _, Sizable as _};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, BackGesturePhase, Edges, Entity, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, ease_in_out, px, relative,
    uniform_list,
};

use crate::app::MachineGroup;
use crate::app::{DRAWER_ANIMATION, PairingStatus, SessionScreen, SettingsTab};
use crate::views::assets::{FARSI_FONT_FAMILY, MobileIcon, icon, ui_font};
use crate::views::theme::MobileTheme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Project(usize, usize),
    Folder(usize, usize),
    Section(&'static str, usize),
    Session(usize, usize),
    Working(usize, usize),
    Archived(usize, usize),
    More,
    Empty,
}

fn drawer_entries(groups: &[MachineGroup], grouped: bool) -> Vec<Entry> {
    let catalogs = groups
        .iter()
        .map(|group| DrawerCatalog {
            sessions: group.sessions.iter().map(DrawerSession::from).collect(),
        })
        .collect();
    let sections = drawer_order(catalogs, grouped);
    let mut entries = Vec::new();
    let mut append = |heading: Option<&'static str>,
                      rows: Vec<DrawerEntry>,
                      session: fn(usize, usize) -> Entry| {
        if let Some(title) = heading
            && !rows.is_empty()
        {
            entries.push(Entry::Section(title, rows.len()));
        }
        entries.extend(rows.into_iter().map(|entry| match entry {
            DrawerEntry::Project { machine, index } => {
                Entry::Project(machine as usize, index as usize)
            }
            DrawerEntry::Folder { machine, index } => {
                Entry::Folder(machine as usize, index as usize)
            }
            DrawerEntry::Session { machine, index } => session(machine as usize, index as usize),
        }));
    };
    append(Some("Pinned"), sections.pinned, Entry::Session);
    append(None, sections.active, Entry::Session);
    append(
        Some(RunStatus::Working.label()),
        sections.working,
        Entry::Working,
    );
    append(Some("Archived"), sections.archived, Entry::Archived);
    if entries.is_empty() && !groups.is_empty() {
        entries.push(Entry::Empty);
    }
    if groups.iter().any(|group| group.more) {
        entries.push(Entry::More);
    }
    entries
}

// Touch menus offer the same relative move as a drag. A move stays within
// the current group, pin list and machine, even in an interleaved catalog.
fn move_targets(
    entries: &[Entry],
    groups: &[MachineGroup],
    index: usize,
) -> [Option<MachineSessionId>; 2] {
    let Entry::Session(machine, row) = entries[index] else {
        return [None; 2];
    };
    let sessions = &groups[machine].sessions;
    let Some(source) = sessions[row].sidebar.as_ref() else {
        return [None; 2];
    };
    [-1, 1].map(|step| {
        let mut i = index;
        loop {
            i = i.checked_add_signed(step)?;
            let Entry::Session(other, row) = *entries.get(i)? else {
                return None;
            };
            if other == machine {
                let target = &sessions[row];
                return (target.sidebar.as_ref()?.pin.is_some() == source.pin.is_some())
                    .then_some(target.id);
            }
        }
    })
}

fn session_title_text(title: &str) -> (String, bool) {
    let rtl = crate::rtl::is_rtl_paragraph(title);
    let text = if rtl {
        crate::rtl::anchor_rtl_line(title)
    } else {
        title.to_owned()
    };
    (text, rtl)
}

fn session_action(
    screen: &WeakEntity<SessionScreen>,
    id: MachineSessionId,
    label: &'static str,
    request: impl Fn(MachineSessionId) -> Request + 'static,
) -> PopupMenuItem {
    let screen = screen.clone();
    PopupMenuItem::new(label).on_click(move |_, _, cx| {
        let _ = screen.update(cx, |screen, cx| {
            screen.change_drawer_session(id, request(id), cx)
        });
    })
}

fn row_metadata(
    session: &RemoteSession,
    in_working_section: bool,
    targets: [Option<MachineSessionId>; 2],
    grouped: bool,
    reveal: &str,
    screen: WeakEntity<SessionScreen>,
    theme: &MobileTheme,
) -> impl IntoElement {
    let c = theme.colors;
    let id = session.id;
    let archived = session.archived();
    let pinned = session
        .sidebar
        .as_ref()
        .is_some_and(|item| item.pin.is_some());
    let can_pin = !archived && session.sidebar.is_some();
    let has_actions = id.local > 0 || can_pin || archived;
    let status = session.status.unwrap_or(if session.running {
        RunStatus::Working
    } else {
        RunStatus::Invalid
    });
    let (glyph, color) = match status {
        RunStatus::Invalid => (None, c.subtle),
        RunStatus::Draft => (Some(MobileIcon::Question), c.subtle),
        RunStatus::Done => (Some(MobileIcon::CheckCircle), c.success),
        RunStatus::Working if in_working_section => {
            (has_actions.then_some(MobileIcon::DotsThree), c.muted)
        }
        RunStatus::Working => (Some(MobileIcon::SpinnerGap), c.indicator),
        RunStatus::Compacting => (Some(MobileIcon::ArrowsClockwise), c.indicator),
        RunStatus::Retrying => (Some(MobileIcon::Repeat), c.indicator),
        RunStatus::NeedsInput => (Some(MobileIcon::WarningCircle), c.warning),
        RunStatus::Waiting => (Some(MobileIcon::Hourglass), c.indicator),
        RunStatus::Stopped => (Some(MobileIcon::Stop), c.indicator),
        RunStatus::Failed => (Some(MobileIcon::XCircle), c.error),
    };
    let status_icon = div()
        .text_color(color)
        .children(glyph.map(|g| icon(g, px(15.))));
    let mut metadata = div().flex_none().flex().items_center().gap(px(4.));
    if has_actions {
        let status_slot = div()
            .size(px(16.))
            .flex_none()
            .relative()
            .child(
                status_icon
                    .id("run-state")
                    .group_hover(reveal.to_owned(), |s| s.opacity(0.)),
            )
            .child(
                div()
                    .id("archive-glyph")
                    .absolute()
                    .inset_0()
                    .opacity(0.)
                    .group_hover(reveal.to_owned(), |s| s.opacity(1.))
                    .child(icon(MobileIcon::Archive, px(15.))),
            );
        let action = Button::new(format!("archive-session-{}-{}", id.machine, id.local))
            .ghost()
            .size(px(24.))
            .p_0()
            .accessibility_label(if status == RunStatus::Invalid {
                "Session actions".to_owned()
            } else {
                format!("{} · Session actions", status.label())
            })
            .child(status_slot)
            .dropdown_menu_with_anchor(gpui::Anchor::TopRight, move |menu, _, _| {
                let mut menu = menu;
                if can_pin {
                    let label = if pinned { "Unpin" } else { "Pin" };
                    menu = menu.item(session_action(&screen, id, label, move |session| {
                        Request::SetPinned {
                            session,
                            pinned: !pinned,
                        }
                    }));
                }
                for (target, after) in [(targets[0], false), (targets[1], true)] {
                    let Some(target) = target else { continue };
                    let label = if after { "Move down" } else { "Move up" };
                    menu = menu.item(session_action(&screen, id, label, move |session| {
                        Request::MoveSession {
                            session,
                            target,
                            after,
                            grouped,
                        }
                    }));
                }
                if archived || id.local > 0 {
                    let label = if archived {
                        "Restore session"
                    } else {
                        "Archive session"
                    };
                    let item = session_action(&screen, id, label, move |session| {
                        if archived {
                            Request::Restore { session }
                        } else {
                            Request::Archive { session }
                        }
                    });
                    menu = menu.item(item.icon(MobileIcon::Archive));
                }
                menu
            });
        metadata = metadata.child(
            div()
                .id(("session-actions", id.local as usize))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(action),
        );
    } else {
        metadata = metadata.child(status_icon);
    }
    metadata.child(
        div()
            .text_color(c.muted)
            .child(icon(MobileIcon::for_harness(&session.backend), px(15.))),
    )
}

#[cfg(test)]
#[path = "session_drawer_tests.rs"]
mod tests;

pub(crate) struct SessionDrawer<'a> {
    pub(crate) action_error: Option<String>,
    pub(crate) groups: Vec<MachineGroup>,
    pub(crate) grouped: bool,
    pub(crate) selected: Option<MachineSessionId>,
    pub(crate) closing: bool,
    pub(crate) search: &'a Entity<TextareaState>,
    pub(crate) pairing: &'a PairingStatus,
}

pub(crate) fn render_session_drawer(
    drawer: SessionDrawer<'_>,
    width: Pixels,
    theme: &'static MobileTheme,
    insets: Edges<Pixels>,
    screen: WeakEntity<SessionScreen>,
    cx: &App,
) -> AnyElement {
    let SessionDrawer {
        action_error,
        groups,
        grouped,
        selected,
        closing,
        search,
        pairing,
    } = drawer;
    let colors = theme.colors;
    let dismiss = screen.clone();
    let dismiss_back = screen.clone();
    let swipe = screen.clone();
    let close_btn = screen.clone();
    let new_chat = screen.clone();
    let owner = pairing.confirmed_peer().map(|peer| peer.peer_id);
    let open_settings = screen.clone();
    let open_connection = screen.clone();
    let load_more = screen.clone();
    let (connection_label, connection_color) = match pairing {
        PairingStatus::Paired(peer) => (peer.label(), colors.success),
        PairingStatus::Connecting => ("Connecting…".to_owned(), colors.indicator),
        PairingStatus::PendingApproval { .. } => ("Pending approval".to_owned(), colors.indicator),
        PairingStatus::Unpaired => ("Unpaired".to_owned(), colors.subtle),
    };

    let entries = drawer_entries(&groups, grouped);
    let list_id = if grouped {
        "drawer-grouped"
    } else {
        "drawer-flat"
    };

    div()
        .id("drawer-scrim")
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .on_click(move |_, window, cx| {
            let _ = dismiss.update(cx, |this, cx| this.close_overlays(window, cx));
        })
        .when(!closing, |drawer| {
            drawer.on_scroll(move |event, window, cx| {
                let _ = swipe.update(cx, |this, cx| this.swipe_drawer(event, window, cx));
            })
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
                                .h(px(44.))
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
                                            .aria_label("Search sessions")
                                            .w_full()
                                            .font(ui_font())
                                            .text_size(px(13.))
                                            .line_height(px(18.))
                                            .text_color(colors.text),
                                    ),
                                )
                                .when(!search.read(cx).value().is_empty(), |field| {
                                    let search = search.clone();
                                    field.child(
                                        div()
                                            .id("clear-drawer-search")
                                            .role(gpui::Role::Button)
                                            .aria_label("Clear search")
                                            .size(px(36.))
                                            .flex_none()
                                            .rounded(px(6.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(colors.muted)
                                            .active(|btn| {
                                                btn.bg(colors.highlight).text_color(colors.text)
                                            })
                                            .child(icon(MobileIcon::X, px(14.)))
                                            .on_click(move |_, window, cx| {
                                                search.update(cx, |s, cx| {
                                                    s.set_value("", window, cx);
                                                    // GPUI's set_value does not emit a change event.
                                                    cx.emit(InputEvent::Change);
                                                });
                                            }),
                                    )
                                }),
                        )
                        .child(
                            Button::new("new-chat")
                                .ghost()
                                .with_size(px(44.))
                                .size(px(44.))
                                .disabled(!pairing.is_paired())
                                .accessibility_label("New chat")
                                .child(icon(MobileIcon::Plus, px(17.)))
                                .on_click(move |_, window, cx| {
                                    let _ = new_chat.update(cx, |screen, cx| {
                                        screen.open_new_chat_picker(window, cx);
                                    });
                                }),
                        )
                        .child(
                            div()
                                .id("close-drawer")
                                .role(gpui::Role::Button)
                                .aria_label("Close sessions")
                                .size(px(44.))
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
                        ),
                )
                .when_some(action_error, |drawer, error| {
                    drawer.child(
                        div()
                            .px(px(12.))
                            .text_size(px(12.))
                            .text_color(colors.error)
                            .child(error),
                    )
                })
                .child({
                    uniform_list(list_id, entries.len(), move |range, _, _| {
                        range
                            .map(|index| {
                                let (group, session) = match entries[index] {
                                    Entry::Session(g, i)
                                    | Entry::Working(g, i)
                                    | Entry::Archived(g, i) => (&groups[g], &groups[g].sessions[i]),
                                    Entry::Section(title, count) => {
                                        return div()
                                            .h(px(53.))
                                            .px(px(12.))
                                            .flex()
                                            .items_center()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(colors.muted)
                                            .when(title == RunStatus::Working.label(), |header| {
                                                header
                                                    .gap(px(6.))
                                                    .child(icon(MobileIcon::SpinnerGap, px(15.)))
                                            })
                                            .child(format!("{title} · {count}"))
                                            .into_any_element();
                                    }
                                    Entry::Project(g, i) | Entry::Folder(g, i) => {
                                        let session = &groups[g].sessions[i];
                                        let project = if matches!(entries[index], Entry::Folder(..))
                                        {
                                            session
                                                .sidebar
                                                .as_ref()
                                                .and_then(|item| item.folder.as_ref())
                                                .map(|folder| &folder.name)
                                                .unwrap_or(&session.project)
                                        } else {
                                            &session.project
                                        };
                                        return div()
                                            .h(px(53.))
                                            .px(px(12.))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .text_color(colors.muted)
                                            .child(icon(MobileIcon::Folder, px(15.)))
                                            .child(div().truncate().child(project.clone()))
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
                                                    .role(gpui::Role::Button)
                                                    .aria_label("More sessions")
                                                    .h(px(44.))
                                                    .px(px(12.))
                                                    .flex()
                                                    .items_center()
                                                    .text_color(colors.accent)
                                                    .child("More sessions")
                                                    .on_click(move |_, _, cx| {
                                                        let _ = load_more.update(cx, |this, cx| {
                                                            if this.machine_id() == owner {
                                                                this.load_more_sessions(cx);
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
                                let (title, rtl) = session_title_text(&session.title);
                                let title = div()
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .text_size(px(13.))
                                    .text_color(colors.text)
                                    .when(rtl, |line| {
                                        line.font_family(FARSI_FONT_FAMILY).text_right()
                                    })
                                    .child(title);
                                let reveal = format!("drawer-metadata-{}-{}", id.machine, id.local);
                                let metadata = row_metadata(
                                    session,
                                    matches!(entries[index], Entry::Working(..)),
                                    move_targets(&entries, &groups, index),
                                    grouped,
                                    &reveal,
                                    screen.clone(),
                                    theme,
                                );
                                let content = if grouped
                                    && !session.archived()
                                    && session
                                        .sidebar
                                        .as_ref()
                                        .is_none_or(|item| item.pin.is_none())
                                {
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .child(title)
                                        .child(
                                            div()
                                                .max_w(px(76.))
                                                .truncate()
                                                .text_size(px(11.))
                                                .text_color(colors.subtle)
                                                .child(group.name.clone()),
                                        )
                                        .child(metadata)
                                } else {
                                    let details = div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .text_size(px(12.))
                                        .text_color(colors.subtle)
                                        .child(
                                            div()
                                                .truncate()
                                                .max_w(relative(0.55))
                                                .child(group.name.clone()),
                                        )
                                        .child(div().flex_none().child("·"))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .child(session.project.clone()),
                                        )
                                        .child(metadata);
                                    div()
                                        .flex()
                                        .flex_col()
                                        .justify_center()
                                        .gap(px(2.))
                                        .child(details)
                                        .child(title.flex_none().w_full())
                                };

                                let row = div()
                                    .id(format!("drawer-session-{}-{}", id.machine, id.local))
                                    .group(reveal)
                                    .role(gpui::Role::Button)
                                    .aria_label(session.title.clone())
                                    .aria_selected(active)
                                    .w_full()
                                    .h(px(50.))
                                    .rounded(px(6.))
                                    .px(px(12.))
                                    .py(px(3.))
                                    .bg(if active {
                                        colors.highlight
                                    } else {
                                        colors.panel
                                    })
                                    .active(|row| row.bg(colors.highlight))
                                    .flex()
                                    .items_center()
                                    .when(grouped, |row| row.ml(px(8.)).w_auto())
                                    .child(content.flex_1().min_w_0())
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
                        .h(px(56.))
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
                                .role(gpui::Role::Button)
                                .aria_label("Open settings")
                                .h(px(44.))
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
                                .role(gpui::Role::Button)
                                .aria_label(format!("Connection: {connection_label}"))
                                .min_w_0()
                                .h(px(44.))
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
                        panel.left(-width * (1.0 - visible))
                    },
                ),
        )
        .with_animation(
            ("drawer-scrim-motion", usize::from(closing)),
            Animation::new(DRAWER_ANIMATION).with_easing(ease_in_out),
            move |scrim, progress| {
                let visible = if closing { 1.0 - progress } else { progress };
                scrim.bg(colors.backdrop.alpha(colors.backdrop.a * visible))
            },
        )
        .into_any_element()
}
