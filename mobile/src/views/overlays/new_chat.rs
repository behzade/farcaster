use std::cell::Cell;

use gpui::component::button::{Button, ButtonVariants as _};
use gpui::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui::component::{Disableable as _, Selectable as _};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, BackGesturePhase, Context, Edges, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, ParentElement as _, Pixels, RenderOnce, Rgba, ScrollSource,
    StatefulInteractiveElement as _, Styled as _, TouchPhase, WeakEntity, Window, div, px,
    uniform_list,
};

use crate::app::{MachineGroup, NewChatPicker, SessionScreen};
use crate::views::assets::{MobileIcon, icon};
use crate::views::theme::MobileTheme;

pub(crate) fn render_new_chat(
    picker: &NewChatPicker,
    machines: Vec<MachineGroup>,
    theme: &MobileTheme,
    insets: Edges<Pixels>,
    viewport_height: Pixels,
    cx: &Context<SessionScreen>,
) -> impl gpui::IntoElement {
    let colors = theme.colors;
    let machine = picker.machine;
    let creating = picker.creating;
    let projects = picker.projects.clone();
    let screen = cx.entity().downgrade();
    let project_count = projects.len();

    div()
        .id("new-chat-scrim")
        .occlude()
        .absolute()
        .inset_0()
        .bg(colors.backdrop)
        .flex()
        .flex_col()
        .justify_end()
        .pb(insets.bottom)
        .on_click(cx.listener(|screen, _, window, cx| screen.close_overlays(window, cx)))
        .on_back_gesture(
            cx.listener(|screen, event: &gpui::BackGestureEvent, window, cx| {
                if event.phase == BackGesturePhase::Committed {
                    screen.close_overlays(window, cx);
                }
            }),
        )
        .child(
            div()
                .id("new-chat-sheet")
                .w_full()
                .h(px(470.).min((viewport_height - insets.top - insets.bottom).max(px(0.))))
                .rounded_t(px(16.))
                .bg(colors.panel)
                .border_t_1()
                .border_color(colors.border)
                .pl(insets.left + px(16.))
                .pr(insets.right + px(16.))
                .pb(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(NewChatHeader {
                    border: colors.border,
                    creating,
                    screen: screen.clone(),
                })
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors.muted)
                        .child("Machine"),
                )
                .child(
                    div()
                        .id("new-chat-machines")
                        .flex()
                        .flex_none()
                        .gap(px(6.))
                        .overflow_x_scroll()
                        .children(machines.into_iter().filter_map(|group| {
                            let key = group.key.parse::<farcaster_pairing::DeviceId>().ok()?;
                            Some(
                                Button::new(gpui::SharedString::from(format!(
                                    "new-chat-machine-{key}"
                                )))
                                .ghost()
                                .selected(key == machine)
                                .disabled(creating)
                                .flex_none()
                                .min_h(px(44.))
                                .min_w(px(44.))
                                .label(group.name)
                                .on_click(cx.listener(
                                    move |screen, _, _, cx| {
                                        screen.select_new_chat_machine(key, cx);
                                    },
                                )),
                            )
                        })),
                )
                .when(picker.options.is_none(), |sheet| {
                    sheet.child(
                        div()
                            .pt(px(6.))
                            .text_size(px(12.))
                            .text_color(colors.muted)
                            .child("Project"),
                    )
                })
                .when(picker.legacy, |sheet| {
                    sheet.child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.muted)
                            .child("Update Farcaster on this machine to see all its projects."),
                    )
                })
                .when_some(picker.error.as_deref(), |sheet, error| {
                    sheet.child(
                        div()
                            .text_size(px(13.))
                            .text_color(colors.error)
                            .child(error.to_owned()),
                    )
                })
                .when_some(picker.options.as_ref(), |sheet, options| {
                    let controls = &options.controls;
                    let chosen = controls.selected.as_ref().and_then(|(p, id)| {
                        controls
                            .models
                            .iter()
                            .find(|m| m.provider == *p && m.id == *id)
                    });
                    let current = options.harness;
                    sheet
                        .child(
                            Button::new("new-chat-project-back")
                                .ghost()
                                .disabled(creating)
                                .label(format!("‹  {}", options.project.label))
                                .on_click(cx.listener(|screen, _, _, cx| {
                                    screen.show_new_chat_projects(cx)
                                })),
                        )
                        .when(!options.harnesses.is_empty(), |s| {
                            s.child(setup_menu(
                                "new-chat-harness",
                                current
                                    .and_then(|i| options.harnesses.get(i))
                                    .map(|h| h.label.clone())
                                    .unwrap_or_else(|| "Choose harness or profile".into()),
                                options.harnesses.iter().map(|h| h.label.clone()).collect(),
                                creating,
                                cx,
                                |screen, index, cx| {
                                    screen.request_chat_options(Some(index), false, cx)
                                },
                            ))
                        })
                        .when(!controls.models.is_empty(), |s| {
                            s.child(setup_menu(
                                "new-chat-model",
                                chosen
                                    .map(|m| format!("{} / {}", m.provider, m.name))
                                    .unwrap_or_else(|| "Choose model".into()),
                                controls
                                    .models
                                    .iter()
                                    .map(|m| format!("{} / {}", m.provider, m.name))
                                    .collect(),
                                creating,
                                cx,
                                |screen, index, cx| screen.select_chat_model(index, cx),
                            ))
                        })
                        .when_some(chosen.filter(|m| !m.efforts.is_empty()), |s, m| {
                            let efforts = m.efforts.clone();
                            s.child(setup_menu(
                                "new-chat-effort",
                                format!(
                                    "Effort · {}",
                                    controls.effort.as_deref().unwrap_or("Default")
                                ),
                                efforts
                                    .iter()
                                    .map(|e| e.as_deref().unwrap_or("Default").to_owned())
                                    .collect(),
                                creating,
                                cx,
                                move |screen, i, cx| {
                                    screen.select_chat_effort(efforts[i].clone(), cx)
                                },
                            ))
                        })
                        .when(options.legacy, |s| {
                            s.child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(colors.muted)
                                    .child("Update the desktop to choose a harness and model."),
                            )
                        })
                        .when(picker.error.is_some() && !creating, |s| {
                            s.child(
                                Button::new("retry-chat-options")
                                    .ghost()
                                    .label("Retry")
                                    .on_click(cx.listener(move |screen, _, _, cx| {
                                        screen.request_chat_options(current, true, cx)
                                    })),
                            )
                        })
                        .child(
                            Button::new("create-chat")
                                .label(if options.legacy {
                                    "Use desktop defaults"
                                } else {
                                    "Create chat"
                                })
                                .disabled(
                                    creating
                                        || picker.loading()
                                        || (!options.legacy && chosen.is_none()),
                                )
                                .on_click(cx.listener(|screen, _, window, cx| {
                                    screen.open_configured_chat(window, cx)
                                })),
                        )
                })
                .when(picker.loading() || creating, |sheet| {
                    sheet.child(div().text_size(px(13.)).text_color(colors.muted).child(
                        if creating {
                            "Opening chat…"
                        } else if let Some(options) = picker.options.as_ref() {
                            if options.harness.is_some() {
                                "Loading models…"
                            } else {
                                "Loading harnesses…"
                            }
                        } else {
                            "Loading projects…"
                        },
                    ))
                })
                .when(
                    !picker.loading() && project_count == 0 && picker.error.is_none(),
                    |sheet| {
                        sheet.child(
                            div()
                                .text_size(px(13.))
                                .text_color(colors.muted)
                                .child("No projects on this machine."),
                        )
                    },
                )
                .when(picker.options.is_none() && project_count > 0, |sheet| {
                    sheet.child(
                        uniform_list(
                            gpui::SharedString::from(format!("new-chat-projects-{machine}")),
                            project_count,
                            move |range, _, _| {
                                range
                                    .map(|index| {
                                        let screen = screen.clone();
                                        div()
                                            .id(("new-chat-project", index))
                                            .w_full()
                                            .h(px(44.))
                                            .px(px(8.))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .rounded(px(6.))
                                            .role(gpui::Role::Button)
                                            .aria_label(projects[index].label().to_owned())
                                            .active(|row| row.bg(colors.highlight))
                                            .child(
                                                div()
                                                    .flex_none()
                                                    .text_color(colors.muted)
                                                    .child(icon(MobileIcon::Folder, px(16.))),
                                            )
                                            .child(
                                                div()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(px(14.))
                                                    .child(projects[index].label().to_owned()),
                                            )
                                            .on_click(move |_, window, cx| {
                                                let _ = screen.update(cx, |screen, cx| {
                                                    screen.create_selected_chat(
                                                        machine, index, window, cx,
                                                    )
                                                });
                                            })
                                    })
                                    .collect::<Vec<_>>()
                            },
                        )
                        .w_full()
                        .flex_1()
                        .min_h_0(),
                    )
                }),
        )
}

fn setup_menu(
    id: &'static str,
    label: String,
    items: Vec<String>,
    disabled: bool,
    cx: &Context<SessionScreen>,
    select: impl Fn(&mut SessionScreen, usize, &mut Context<SessionScreen>) + 'static,
) -> impl IntoElement {
    let select = std::rc::Rc::new(select);
    let screen = cx.entity().downgrade();
    Button::new(id)
        .ghost()
        .min_h(px(44.))
        .label(label)
        .disabled(disabled)
        .dropdown_menu_with_anchor(gpui::Anchor::BottomLeft, move |menu, _, _| {
            let mut menu = menu.scrollable(true);
            for (index, label) in items.iter().enumerate() {
                let screen = screen.clone();
                let select = select.clone();
                menu = menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| {
                    let _ = screen.update(cx, |screen, cx| select(screen, index, cx));
                }));
            }
            menu
        })
}

#[derive(IntoElement)]
struct NewChatHeader {
    border: Rgba,
    creating: bool,
    screen: WeakEntity<SessionScreen>,
}

impl RenderOnce for NewChatHeader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let close = self.screen.clone();
        div()
            .flex_none()
            .flex()
            .flex_col()
            .when(!self.creating, |header| {
                let swipe =
                    window.use_keyed_state("new-chat-swipe", cx, |_, _| Cell::new(None::<Pixels>));
                header.on_scroll(move |event, window, cx| {
                    if event.source != ScrollSource::Touch {
                        return;
                    }
                    let delta = event.delta.pixel_delta(px(1.));
                    let swipe = swipe.read(cx);
                    match event.touch_phase {
                        TouchPhase::Started => {
                            swipe.set((delta.y > delta.x.abs()).then_some(delta.y));
                        }
                        TouchPhase::Moved => {
                            swipe.set(swipe.get().map(|distance| distance + delta.y));
                        }
                        TouchPhase::Ended => {
                            if swipe
                                .take()
                                .is_some_and(|distance| distance + delta.y >= px(48.))
                            {
                                cx.stop_propagation();
                                let _ = self.screen.update(cx, |screen, cx| {
                                    screen.close_overlays(window, cx);
                                });
                            }
                        }
                        TouchPhase::Cancelled => swipe.set(None),
                    }
                })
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
                            .bg(self.border.alpha(0.75)),
                    ),
            )
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("New chat"))
                    .child(
                        Button::new("close-new-chat")
                            .ghost()
                            .size(px(44.))
                            .disabled(self.creating)
                            .accessibility_label("Close new chat")
                            .child(icon(MobileIcon::X, px(18.)))
                            .on_click(move |_, window, cx| {
                                let _ = close.update(cx, |screen, cx| {
                                    screen.close_overlays(window, cx);
                                });
                            }),
                    ),
            )
    }
}
