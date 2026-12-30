use gpui::{
    ClickEvent, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _,
    Styled as _, WeakEntity,
};
use gpui_component::text::TextView;

use crate::app::{
    FarcasterApp,
    attachment::{self, AttachmentSource},
    ui::{
        assets::AppIcon,
        primitives::{AppIconSize, ButtonTone, icon_button, icon_button_with_size},
    },
};

pub(super) fn with_file_links(text: TextView, entity: WeakEntity<FarcasterApp>) -> TextView {
    with_code_actions(text, entity, false)
}

fn with_code_actions(
    text: TextView,
    entity: WeakEntity<FarcasterApp>,
    allow_run: bool,
) -> TextView {
    let code_entity = entity.clone();
    text.code_block_actions(move |block, _, _| {
        let code = block.code();
        let language = block.lang();
        let mut actions = gpui::div()
            .flex()
            .gap_1()
            .child(super::copy_code::CopyCodeButton::new(code.clone()));
        if allow_run
            && !code.trim().is_empty()
            && language.as_deref().is_some_and(|lang| {
                matches!(
                    lang.to_ascii_lowercase().as_str(),
                    "shell" | "sh" | "bash" | "zsh" | "fish"
                )
            })
        {
            let command = code.clone();
            let entity = code_entity.clone();
            actions = actions.child(
                icon_button_with_size(
                    "run-in-terminal",
                    AppIcon::TerminalWindow,
                    "Run in terminal…",
                    AppIconSize::Control,
                    ButtonTone::Quiet,
                    move |window, cx| {
                        cx.stop_propagation();
                        let _ = entity.update(cx, |app, cx| {
                            app.review_terminal_command(command.clone(), window, cx)
                        });
                    },
                )
                .debug_selector(|| "run-in-terminal".into()),
            );
        }
        if let Some(rule) =
            language.map(|language| attachment::resolve(AttachmentSource::Code(&language)))
            && let Some(source_action) = rule.source
        {
            for (id, icon, label, action) in [
                (
                    "open-html-browser",
                    AppIcon::Eye,
                    "Open HTML in browser",
                    rule.open,
                ),
                (
                    "edit-html-source",
                    AppIcon::Code,
                    "Edit HTML source",
                    source_action,
                ),
            ] {
                let entity = code_entity.clone();
                let source = code.clone();
                actions = actions.child(icon_button(
                    id,
                    icon,
                    label,
                    ButtonTone::Quiet,
                    move |window, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.open_html_code(source.to_string(), action, window, cx)
                        });
                    },
                ));
            }
        }
        actions.into_any_element()
    })
    .on_link_click(move |url, event, window, cx| {
        let activate = match event {
            ClickEvent::Mouse(click) => {
                matches!(click.up.button, MouseButton::Left | MouseButton::Middle)
            }
            ClickEvent::Keyboard(_) => true,
            ClickEvent::Touch(click) => !click.long_press,
        };
        if !activate || url.is_empty() || url.starts_with('#') {
            return;
        }
        let _ = entity.update(cx, |this, cx| {
            this.open_transcript_link(url, window, cx);
        });
    })
}

pub(super) fn with_transcript_images(
    text: TextView,
    entity: WeakEntity<FarcasterApp>,
    allow_run: bool,
    cx: &gpui::App,
) -> TextView {
    let project = entity
        .upgrade()
        .map(|entity| entity.read(cx).workspace_project())
        .unwrap_or_default();
    with_code_actions(text, entity, allow_run)
        .image_source(move |uri| crate::app::workspace::files::image_source(uri.as_ref(), &project))
}
