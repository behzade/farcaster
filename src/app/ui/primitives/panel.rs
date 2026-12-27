use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FontWeight, InteractiveElement as _, IntoElement, MouseDownEvent,
    ParentElement as _, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _,
};

use gpui_component::scroll::ScrollableElement as _;

use crate::app::ui::{assets::AppIcon, theme::theme};

use super::{
    AppIconSize, app_icon, on_button_press,
    resize::{ResizeBounds, ResizeState, resize_handle},
    surface_radius,
    tooltip::AppTooltip as _,
};

type PanelToggle = Rc<dyn Fn(&mut Window, &mut App)>;
type PanelResize = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(crate) struct Panel {
    id: SharedString,
    state: ResizeState,
    bounds: ResizeBounds,
    title: SharedString,
    icon: Option<AppIcon>,
    count: usize,
    body_inset: bool,
    on_toggle: Option<PanelToggle>,
    on_resize: Option<PanelResize>,
    children: Vec<AnyElement>,
}

impl Panel {
    pub(crate) fn new(
        id: impl Into<SharedString>,
        state: &ResizeState,
        bounds: ResizeBounds,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            state: *state,
            bounds,
            title: title.into(),
            icon: None,
            count: 0,
            body_inset: true,
            on_toggle: None,
            on_resize: None,
            children: Vec::new(),
        }
    }

    pub(crate) fn header_height() -> gpui::Pixels {
        theme().controls.icon_button + theme().size(14.0)
    }

    pub(crate) fn height(&self) -> gpui::Pixels {
        if self.state.is_collapsed() {
            Self::header_height()
        } else {
            self.state.height(self.bounds)
        }
    }

    pub(crate) fn icon(mut self, icon: AppIcon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub(crate) fn flush_body(mut self) -> Self {
        self.body_inset = false;
        self
    }

    pub(crate) fn count(mut self, total: usize) -> Self {
        self.count = total;
        self
    }

    pub(crate) fn on_toggle(self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            on_toggle: Some(Rc::new(handler)),
            ..self
        }
    }

    pub(crate) fn on_resize(
        self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            on_resize: Some(Rc::new(handler)),
            ..self
        }
    }

    pub(crate) fn children(mut self, elements: impl IntoIterator<Item = AnyElement>) -> Self {
        self.children.extend(elements);
        self
    }

    pub(crate) fn header(
        id: impl Into<SharedString>,
        title: impl Into<SharedString>,
        icon: Option<AppIcon>,
        count: usize,
    ) -> gpui::Stateful<gpui::Div> {
        let id = id.into();
        div()
            .debug_selector(|| id.to_string())
            .h(Self::header_height())
            .rounded(surface_radius())
            .flex_none()
            .flex()
            .items_center()
            .gap(theme().space.sm)
            .px(crate::app::ui::grid::sidebar_inset())
            .text_size(theme().type_scale.body)
            .font_weight(FontWeight::NORMAL)
            .text_color(theme().colors.muted)
            .when_some(icon, |header, icon| {
                header.child(app_icon(icon, AppIconSize::Control).text_color(theme().colors.muted))
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(title.into()),
            )
            .child(
                div()
                    .debug_selector(|| format!("{id}-count"))
                    .flex_none()
                    .text_size(theme().type_scale.caption)
                    .when(count > 0, |label| label.child(count.to_string())),
            )
            .id(id)
    }
}

impl RenderOnce for Panel {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let height = self.height();
        let Self {
            id,
            state,
            bounds: _,
            title,
            icon,
            count,
            body_inset,
            on_toggle,
            on_resize,
            children,
        } = self;
        let collapsed = state.is_collapsed();
        let toggle = if collapsed {
            format!("Show {title}")
        } else {
            format!("Hide {title}")
        };
        let header = Self::header(id.clone(), title, icon, count)
            .role(gpui::Role::Button)
            .tab_index(0)
            .aria_expanded(!collapsed)
            .cursor_pointer()
            .aria_label(toggle.clone())
            .app_tooltip(toggle)
            .hover(|header| header.bg(theme().colors.highlight))
            .focus_visible(|header| header.bg(theme().colors.highlight))
            .child(
                app_icon(
                    if collapsed {
                        AppIcon::CaretRight
                    } else {
                        AppIcon::CaretDown
                    },
                    AppIconSize::Inline,
                )
                .text_color(theme().colors.muted),
            );
        let header = header.when_some(on_toggle, |header, toggle| {
            on_button_press(header, move |window, cx| {
                cx.stop_propagation();
                toggle(window, cx);
            })
        });
        div()
            .id(ElementId::Name(format!("{id}-panel").into()))
            .relative()
            .flex_none()
            .flex()
            .flex_col()
            .when(!collapsed, |panel| panel.h(height))
            .child(header)
            .when(!collapsed, |panel| {
                panel.child(
                    div()
                        .id(ElementId::Name(format!("{id}-body").into()))
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .gap(theme().space.xs)
                        .when(body_inset, |body| {
                            body.px(theme().size(10.0)).pb(theme().space.sm)
                        })
                        .children(children)
                        .overflow_y_scrollbar(),
                )
            })
            .when(!collapsed && on_resize.is_some(), |panel| {
                panel.child(resize_handle(
                    ElementId::Name(format!("{id}-resize").into()),
                    move |event, window, cx| {
                        if let Some(on_resize) = on_resize.as_ref() {
                            on_resize(event, window, cx);
                        }
                    },
                ))
            })
    }
}
#[cfg(test)]
#[path = "panel_tests.rs"]
mod tests;
