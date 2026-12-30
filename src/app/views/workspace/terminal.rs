use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, StyledImage as _, WeakEntity, div, img,
    prelude::FluentBuilder as _,
};
use gpui_libghostty::ProgramState;

use crate::app::{
    FarcasterApp,
    ui::{
        assets::AppIcon,
        primitives::{AppTooltip as _, ButtonTone, button, icon_button},
        theme::{MONO_FONT_FAMILY, theme},
    },
    workspace::terminal::TerminalPane,
};

pub(super) fn status_color(state: ProgramState) -> gpui::Rgba {
    let colors = theme().colors;
    match state {
        ProgramState::Blocked => colors.warning,
        ProgramState::Error => colors.error,
        ProgramState::Working => colors.accent,
        ProgramState::Done => colors.success,
        ProgramState::Idle => colors.muted,
    }
}

fn run_here(
    pane: &TerminalPane,
    entity: WeakEntity<FarcasterApp>,
) -> gpui_component::button::Button {
    let id = pane.view.entity_id();
    button(
        ("run-terminal-command", id),
        "Run here",
        ButtonTone::Accent,
        !pane.busy(),
        move |window, cx| {
            let _ = entity.update(cx, |app, cx| app.run_reviewed_command(id, window, cx));
        },
    )
}

fn command_preview(
    text: gpui::SharedString,
    panes: &[TerminalPane],
    entity: WeakEntity<FarcasterApp>,
) -> impl IntoElement {
    let t = theme();
    let cancel = entity.clone();
    let hint = match text.lines().count() {
        1 => gpui::SharedString::from("Run only at an empty shell prompt."),
        n => format!("Review all {n} lines. Use an empty prompt.").into(),
    };
    let actions = div()
        .flex()
        .items_center()
        .gap(t.space.sm)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(t.type_scale.body_small)
                .text_color(t.colors.muted)
                .child(hint),
        )
        .child(button(
            "cancel-terminal-command",
            "Cancel",
            ButtonTone::Quiet,
            true,
            move |window, cx| {
                let _ = cancel.update(cx, |app, cx| app.show_chat_surface(window, cx));
            },
        ));
    let actions = if let [pane] = panes {
        let run = run_here(pane, entity.clone());
        actions
            .child(
                button(
                    "split-terminal",
                    "New split",
                    ButtonTone::Neutral,
                    true,
                    move |window, cx| {
                        let _ =
                            entity.update(cx, |app, cx| app.split_terminal_for_command(window, cx));
                    },
                )
                .app_tooltip("Open a second shell in the project folder"),
            )
            .child(run)
    } else {
        actions
    };
    div()
        .flex()
        .flex_col()
        .flex_none()
        .mx(t.space.sm)
        .p(t.space.sm)
        .gap(t.space.xs)
        .bg(t.colors.surface)
        .rounded_md()
        .child(
            div()
                .id("terminal-command-preview")
                .role(gpui::Role::Label)
                .aria_label("Command from chat")
                .aria_value(text.clone())
                .max_h(t.size(108.))
                .overflow_y_scroll()
                .font_family(MONO_FONT_FAMILY)
                .text_size(t.type_scale.body)
                .child(text),
        )
        .child(actions)
}

impl FarcasterApp {
    pub(in crate::app::views) fn render_terminal_workspace(
        &self,
        entity: WeakEntity<Self>,
        covered: bool,
    ) -> AnyElement {
        let state = &self.workspace.terminal;
        let panes = state.panes();
        div()
            .key_context("FarcasterTerminal")
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(theme().space.sm)
            .when_some(state.review.as_ref(), |column, review| {
                column.child(command_preview(review.text.clone(), panes, entity.clone()))
            })
            .children(panes.iter().enumerate().map(|(index, pane)| {
                let label = match (panes.len(), index) {
                    (1, _) => "Terminal",
                    (_, 0) => "Top terminal",
                    _ => "Bottom terminal",
                };
                self.render_terminal_pane(label, pane, entity.clone(), covered)
            }))
            .into_any_element()
    }

    fn render_terminal_pane(
        &self,
        label: &'static str,
        pane: &TerminalPane,
        entity: WeakEntity<Self>,
        covered: bool,
    ) -> impl IntoElement {
        let t = theme();
        let state = &self.workspace.terminal;
        let id = pane.view.entity_id();
        let split = state.panes().len() > 1;
        let active = state.view() == Some(&pane.view);
        let header = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(t.space.sm)
            .px(t.space.sm)
            .pb(t.space.xs)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(t.type_scale.body_small)
                    .when_some(pane.status.as_ref(), |label, status| {
                        label
                            .text_color(status_color(status.state))
                            .child(status.label.clone())
                    }),
            );
        let header = if state.review.is_some() {
            header.when(split, |row| row.child(run_here(pane, entity)))
        } else {
            let close = entity.clone();
            header
                .child(
                    button(
                        ("terminal-add-to-chat", id),
                        "Add selection to chat",
                        ButtonTone::Quiet,
                        true,
                        move |window, cx| {
                            let _ = entity
                                .update(cx, |app, cx| app.add_terminal_selection(id, window, cx));
                        },
                    )
                    .app_tooltip(if cfg!(target_os = "macos") {
                        "Add selection to chat (Cmd+Shift+L)"
                    } else {
                        "Add selection to chat (Ctrl+Shift+L)"
                    }),
                )
                .when(split, |row| {
                    row.child(icon_button(
                        ("close-terminal", id),
                        AppIcon::X,
                        "Close terminal pane",
                        ButtonTone::Quiet,
                        move |window, cx| {
                            let _ =
                                close.update(cx, |app, cx| app.close_terminal_pane(id, window, cx));
                        },
                    ))
                })
        };
        let body = div().flex_1().min_h_0();
        let body = if covered {
            body.when_some(pane.snapshot.clone(), |body, snapshot| {
                body.child(img(snapshot).size_full().object_fit(ObjectFit::Fill))
            })
        } else {
            body.child(pane.view.clone())
        };
        div()
            .id(("terminal-pane", id))
            .role(gpui::Role::Group)
            .aria_label(label)
            .track_focus(&pane.focus)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .when(split, |pane| {
                pane.border_t(t.border)
                    .border_color(if active {
                        t.colors.accent
                    } else {
                        t.colors.border
                    })
                    .pt(t.space.xs)
            })
            .when(
                split || state.review.is_none() || pane.status.is_some(),
                |pane| pane.child(header),
            )
            .child(body)
    }
}
