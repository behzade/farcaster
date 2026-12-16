use std::rc::Rc;

use gpui::{
    App, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, Modifiers, MouseButton,
    ParentElement as _, Pixels, Rgba, Role, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div,
};
use gpui_base::GlobalState;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActivityStyle {
    pub inset: Pixels,
    pub group_padding: Pixels,
    pub gap: Pixels,
    pub icon_width: Pixels,
    pub body_small: Pixels,
    pub line_body: Pixels,
    pub radius: Pixels,
    pub border: Pixels,
    pub text: Rgba,
    pub highlight: Rgba,
    pub indicator: Rgba,
}

impl ActivityStyle {
    pub fn group(self) -> Div {
        div()
            .w_full()
            .px(self.inset)
            .py(self.group_padding)
            .flex()
            .flex_col()
    }

    pub fn group_heading(
        self,
        row: Stateful<Div>,
        summary: String,
        expanded: bool,
        font_family: impl Into<gpui::SharedString>,
    ) -> Stateful<Div> {
        row.aria_expanded(expanded)
            .font_family(font_family)
            .text_size(self.body_small)
            .line_height(self.line_body)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(self.text)
            .child(div().min_w_0().flex_1().truncate().child(summary))
    }

    pub fn group_detail(self) -> Div {
        div()
            .ml(self.indent() - self.inset)
            .mr(-self.inset)
            .mt(self.gap)
            .flex()
            .flex_col()
            .gap(self.gap)
    }

    pub fn command(self) -> Div {
        self.group().py(self.gap).gap(self.gap)
    }

    pub fn command_heading(
        self,
        row: Stateful<Div>,
        status: impl IntoElement,
        label: &str,
        expanded: bool,
        mono_family: impl Into<gpui::SharedString>,
    ) -> Stateful<Div> {
        row.aria_expanded(expanded)
            .py(self.gap)
            .child(status)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(mono_family)
                    .text_size(self.body_small)
                    .line_height(self.line_body)
                    .truncate()
                    .child(label.lines().next().unwrap_or_default().to_owned()),
            )
    }

    pub fn indent(self) -> Pixels {
        self.icon_width + self.gap
    }

    pub fn icon_slot(self) -> Div {
        div()
            .w(self.icon_width)
            .h(self.line_body)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
    }

    pub fn row(self, id: impl Into<ElementId>) -> Stateful<Div> {
        div()
            .id(id)
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(self.gap)
    }

    pub fn activation_row(
        self,
        id: impl Into<ElementId>,
        label: String,
        on_press: impl Fn(bool, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let press = Rc::new(on_press);
        let click = press.clone();
        self.row(id)
            .rounded(self.radius)
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .cursor_pointer()
            .hover(move |row| row.bg(self.highlight))
            .focus_visible(move |row| {
                row.shadow(vec![gpui::BoxShadow {
                    color: self.indicator.into(),
                    offset: Default::default(),
                    blur_radius: Default::default(),
                    spread_radius: self.border,
                    inset: true,
                }])
            })
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                GlobalState::suppress_text_selection(cx);
            })
            .on_click(move |event, window, cx| click(event.modifiers().alt, window, cx))
            .on_key_down(move |event, window, cx| {
                if !event.is_held
                    && event.keystroke.modifiers == Modifiers::default()
                    && matches!(event.keystroke.key.as_str(), "enter" | "space")
                {
                    cx.stop_propagation();
                    press(false, window, cx);
                }
            })
    }
}

pub fn command_label(command: &str) -> String {
    let mut chars = command.trim().chars();
    let mut preview: String = chars.by_ref().take(512).collect();
    if chars.next().is_some() {
        preview.push('…');
    }
    preview
}
