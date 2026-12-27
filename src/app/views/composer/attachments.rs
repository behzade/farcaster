use crate::app::ui::{
    assets::AppIcon,
    primitives::{
        AppIconSize, AppTooltip as _, ButtonPressExt as _, ButtonTone, icon_button_with_size,
    },
};
use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _,
    WeakEntity, div, prelude::FluentBuilder as _,
};
use gpui_component::{
    Sizable as _, Size,
    button::{Button, ButtonVariants as _},
};

use super::super::{
    FarcasterApp,
    attachments::{format_bytes, open_card},
};
use crate::app::{composer::files::Preview, ui::theme::theme};

pub(super) fn attach_button(entity: WeakEntity<FarcasterApp>) -> AnyElement {
    icon_button_with_size(
        "composer-attach",
        AppIcon::Paperclip,
        "Attach files",
        AppIconSize::Control,
        ButtonTone::Quiet,
        move |window, cx| {
            let _ = entity.update(cx, |app, cx| app.choose_composer_attachments(window, cx));
        },
    )
    .debug_selector(|| "composer-attach".into())
    .into_any_element()
}

pub(in crate::app::views) fn render(
    app: &FarcasterApp,
    entity: WeakEntity<FarcasterApp>,
) -> Option<AnyElement> {
    let files = app.current_composer_files();
    if files.is_empty() {
        return None;
    }
    Some(
        div()
            .id("composer-attachments")
            .px(theme().space.sm)
            .py(theme().space.sm)
            .flex()
            .flex_wrap()
            .items_start()
            .gap(theme().space.sm)
            .children(files.iter().enumerate().map(|(index, file)| {
                let open = entity.clone();
                let size = format_bytes(file.byte_len);
                let name = file.name();
                let name = if name == "pasted-text.txt" {
                    "Pasted text".into()
                } else {
                    name
                };
                let detail = match &file.preview {
                    Preview::Loading => "Copying…".into(),
                    Preview::Image(image) => format!(
                        "{} · {size}",
                        image
                            .format()
                            .mime_type()
                            .trim_start_matches("image/")
                            .to_uppercase()
                    ),
                    Preview::Text { lines: 1 } => format!("1 line · {size}"),
                    Preview::Text { lines } => format!("{lines} lines · {size}"),
                    Preview::Binary => size,
                    Preview::Missing { .. } => "Missing file".into(),
                };
                let group = format!("composer-file-{index}");
                open_card(
                    ("composer-file", index),
                    name,
                    detail,
                    file.image().cloned().map(Into::into),
                    move |window, cx| {
                        let _ =
                            open.update(cx, |this, cx| this.open_composer_file(index, window, cx));
                    },
                )
                .flex()
                .items_center()
                .pr(theme().size(24.0))
                .group(group.clone())
                .debug_selector(|| "composer-attachment-card".into())
                .when(file.can_inline(), |card| {
                    card.child(delivery_button(entity.clone(), index, file.inline))
                })
                .child(remove_button(entity.clone(), index, group))
            }))
            .into_any_element(),
    )
}

fn delivery_button(entity: WeakEntity<FarcasterApp>, index: usize, inline: bool) -> Button {
    let label = if inline {
        "Send as a file reference"
    } else {
        "Send contents inline"
    };
    Button::new(("composer-file-delivery", index))
        .label(if inline { "Inline" } else { "Link" })
        .with_size(Size::XSmall)
        .ghost()
        .accessibility_label(label)
        .app_tooltip(label)
        .debug_selector(|| "composer-file-delivery".into())
        .on_press(true, move |_, cx| {
            cx.stop_propagation();
            let _ = entity.update(cx, |this, cx| this.toggle_composer_inline(index, cx));
        })
}

fn remove_button(entity: WeakEntity<FarcasterApp>, index: usize, group: String) -> Button {
    let tooltip = "Remove attachment";
    Button::new(("remove-composer-file", index))
        .label("×")
        .app_tooltip(tooltip)
        .with_size(Size::XSmall)
        .ghost()
        .absolute()
        .top_0()
        .right_0()
        .opacity(0.0)
        .group_hover(group, |button| button.opacity(1.0))
        .focus_visible(|button| button.opacity(1.0))
        .accessibility_label(tooltip)
        .on_press(true, move |_, cx| {
            cx.stop_propagation();
            let _ = entity.update(cx, |this, cx| this.remove_composer_file(index, cx));
        })
}
