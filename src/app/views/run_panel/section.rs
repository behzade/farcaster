use gpui::{
    Div, FontWeight, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};

use crate::app::{
    RunPanelView,
    ui::{
        assets::AppIcon,
        grid,
        primitives::{AppIconSize, app_icon, on_button_press, preserve_pointer_focus},
        theme::theme,
    },
};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::app::views) enum Section {
    Agents,
    Plan,
    Jobs,
    Changes,
}

impl Section {
    pub(super) fn heading(
        self,
        panel: WeakEntity<RunPanelView>,
        collapsed: bool,
        title: &str,
        detail: Option<String>,
        attention: bool,
    ) -> Div {
        let id = match self {
            Self::Agents => "run-section-agents",
            Self::Plan => "run-section-plan",
            Self::Jobs => "run-section-jobs",
            Self::Changes => "run-section-changes",
        };
        let label = match &detail {
            Some(detail) => format!("{title}, {detail}"),
            None => title.to_owned(),
        };
        let caret = if collapsed {
            AppIcon::CaretRight
        } else {
            AppIcon::CaretDown
        };
        let heading = div()
            .id(id)
            .debug_selector(move || id.into())
            .role(gpui::Role::Button)
            .tab_index(0)
            .aria_label(label)
            .aria_expanded(!collapsed)
            .flex()
            .flex_1()
            .min_w_0()
            .h(grid::header_height())
            .items_center()
            .gap(theme().size(6.))
            .cursor_pointer()
            .rounded(theme().space.xs)
            .text_size(theme().type_scale.body_small)
            .text_color(theme().colors.muted)
            .hover(|row| row.text_color(theme().colors.text))
            .focus_visible(|row| row.bg(theme().colors.highlight))
            .on_mouse_down(gpui::MouseButton::Left, preserve_pointer_focus)
            .child(app_icon(caret, AppIconSize::Inline))
            .child(
                div()
                    .min_w_0()
                    .text_ellipsis()
                    .when(self == Self::Agents, |title| title.flex_none())
                    .text_color(theme().colors.text)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.to_owned()),
            )
            .when_some(detail, |row, detail| {
                row.child(
                    div()
                        .min_w_0()
                        .text_ellipsis()
                        .text_size(theme().type_scale.caption)
                        .text_color(if attention {
                            theme().colors.warning
                        } else {
                            theme().colors.subtle
                        })
                        .child(detail),
                )
            });
        let toggle = on_button_press(heading, move |_, cx| {
            let _ = panel.update(cx, |view, cx| {
                if !view.collapsed.remove(&self) {
                    view.collapsed.insert(self);
                }
                cx.notify();
            });
        });
        grid::row().flex_none().child(toggle)
    }
}
