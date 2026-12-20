use gpui::prelude::FluentBuilder as _;
use gpui::{IntoElement, ParentElement as _, Styled as _, div};
use gpui_component::kbd::Kbd;

use crate::app::ui::theme::theme;

fn command_help_rows(
    command: crate::app::ui::keybindings::Command,
) -> Vec<(String, Vec<String>, &'static str)> {
    if !command.show_in_help {
        return Vec::new();
    }
    let app_context = crate::app::ui::keybindings::app_condition();
    let mut rows: Vec<(String, Vec<String>, &'static str)> = Vec::new();
    for shortcut in command
        .bindings
        .into_iter()
        .filter(|shortcut| shortcut.show_in_help)
    {
        let section = if shortcut.condition == app_context {
            format!("App views · {}", command.section)
        } else if shortcut.condition
            == gpui::KeyBindingContextPredicate::Identifier("FarcasterApp".into())
        {
            format!("App · {}", command.section)
        } else {
            match command.section {
                "Application" => "Dialogs and pickers".to_owned(),
                "Work" => "Project work".to_owned(),
                section => section.to_owned(),
            }
        };
        if let Some((_, keys, _)) = rows.iter_mut().find(|(name, _, _)| name == &section) {
            keys.push(shortcut.keystroke);
        } else {
            rows.push((section, vec![shortcut.keystroke], command.label));
        }
    }
    rows
}

pub(super) fn render_help(voice_shortcut: &str, cx: &gpui::App) -> impl IntoElement {
    let shortcuts = crate::app::ui::navigation::help_shortcuts()
        .into_iter()
        .chain([
            (
                "Composer",
                "enter".into(),
                "Accept suggestion; otherwise send prompt or steer during a run",
            ),
            (
                "Composer",
                crate::app::ui::keybindings::application_key("enter"),
                "Send and open the next idle chat or a new draft",
            ),
            ("Composer", "shift-enter".into(), "Insert newline"),
            (
                "Composer",
                "up".into(),
                "Previous suggestion when suggestions are visible",
            ),
            (
                "Composer",
                "down".into(),
                "Next suggestion when suggestions are visible",
            ),
        ])
        .map(|(section, key, label)| (section.to_owned(), vec![key], label))
        .chain(std::iter::once((
            "App".into(),
            vec![voice_shortcut.to_owned()],
            "Hold to talk; double-tap to lock; press again to send (Hex)",
        )))
        .chain(
            crate::app::ui::keybindings::registry()
                .into_iter()
                .flat_map(command_help_rows),
        );
    let content = div()
        .flex()
        .flex_col()
        .gap(theme().space.md)
        .p(theme().space.md)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme().space.xs)
                .pb(theme().space.sm)
                .border_b(theme().border)
                .border_color(theme().colors.border)
                .child(
                    div()
                        .text_size(theme().type_scale.display)
                        .text_color(theme().colors.text)
                        .child("Keyboard shortcuts"),
                )
                .child(
                    div()
                        .text_size(theme().type_scale.body_small)
                        .text_color(theme().colors.muted)
                        .child("Ctrl+G activates app keys for 2 seconds; double Ctrl+G returns to the chat composer. After Ctrl+G, Ctrl+F/B scroll a page and Ctrl+U/D scroll half a page."),
                )
                .child(
                    div()
                        .text_size(theme().type_scale.body_small)
                        .text_color(theme().colors.muted)
                        .child("Cmd app shortcuts on macOS and Super app shortcuts on Linux also work in Neovim and the terminal. Cmd/Super+J/K switches sessions; add Shift to switch workers. These navigation keys pause while a dialog or picker is open. Ctrl app shortcuts and function keys work outside Neovim and the terminal. Composer keys require composer focus; completion keys require visible suggestions. Tab and Shift+Tab move focus elsewhere or select picker items. Esc dismisses dialogs. Project work navigation keys require focus outside search; Esc also works in search. Use the action picker to find app commands."),
                ),
        );
    let mut sections: Vec<(String, gpui::Div)> = Vec::new();
    for (section_name, keystroke, label) in shortcuts {
        let index = sections
            .iter()
            .position(|(name, _)| name == &section_name)
            .unwrap_or_else(|| {
                sections.push((
                    section_name.clone(),
                    div().flex().flex_col().gap(theme().space.xs).child(
                        div()
                            .mb(theme().space.xs)
                            .text_size(theme().type_scale.caption)
                            .text_color(theme().colors.accent)
                            .child(section_name),
                    ),
                ));
                sections.len() - 1
            });
        sections[index]
            .1
            .extend([shortcut_row(&keystroke, label, cx).into_any_element()]);
    }
    content.children(sections.into_iter().map(|(_, section)| section))
}

fn shortcut_row(keystrokes: &[String], label: &str, cx: &gpui::App) -> impl IntoElement {
    use gpui::InteractiveElement as _;
    let keys = div()
        .debug_selector(|| "shortcut-keys".into())
        .flex()
        .flex_wrap()
        .flex_none()
        .max_w_full()
        .items_center()
        .gap(theme().space.xs)
        .children(keystrokes.iter().enumerate().map(|(index, keystroke)| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(theme().space.xs)
                .when(index > 0, |row| row.child("or"))
                .children(keystroke.split_whitespace().map(|key| {
                    Kbd::new(
                        gpui::Keystroke::parse_with_os(key, cx.platform_info().os)
                            .expect("registered shortcut must parse"),
                    )
                    .into_any_element()
                }))
        }));
    div()
        .debug_selector(|| "shortcut-row".into())
        .w_full()
        .min_w_0()
        .flex()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(theme().space.md)
        .min_h(theme().controls.utility_row)
        .px(theme().space.sm)
        .py(theme().space.xs)
        .rounded(theme().radius)
        .bg(theme().colors.surface)
        .child(
            div()
                .debug_selector(|| "shortcut-label".into())
                .min_w_0()
                .max_w_full()
                .child(label.to_owned()),
        )
        .child(keys)
}

#[cfg(test)]
#[path = "keybindings_tests.rs"]
mod tests;
