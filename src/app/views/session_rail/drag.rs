use gpui::{
    AppContext as _, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Stateful, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    Window, div,
};

use super::{FarcasterApp, groups::SessionRailKind};
use crate::app::ui::primitives::{ReorderPosition, ReorderTargetExt as _};
use crate::app::ui::theme::theme;

#[derive(Clone)]
pub(super) struct DraggedSession {
    pub(super) app_session_id: i64,
    pub(super) kind: SessionRailKind,
    pub(super) title: String,
    pub(super) project: String,
}

impl DraggedSession {
    pub(super) fn bind(
        self,
        row: Stateful<Div>,
        working: bool,
        position: Option<ReorderPosition>,
        entity: &WeakEntity<FarcasterApp>,
    ) -> Stateful<Div> {
        let target = self.app_session_id;
        let kind = self.kind;
        let start = entity.clone();
        let row = row.on_drag(self, move |drag, _, _, cx| {
            let _ = start.update(cx, |app, cx| app.begin_session_drag(cx));
            cx.new(|_| drag.clone())
        });
        // Working follows run starts. Its rows can be dragged to a pin, folder
        // or archive, but cannot accept a manual reorder.
        if working {
            return row;
        }
        let hover = entity.clone();
        let drop = entity.clone();
        row.can_drop(move |value, _, _| {
            value
                .downcast_ref::<DraggedSession>()
                .is_some_and(|drag| drag.can_drop_on(kind, target))
        })
        .reorder_target::<DraggedSession>(
            position,
            theme().colors.indicator,
            theme().colors.highlight,
            move |position, _, cx| {
                let _ = hover.update(cx, |app, cx| {
                    app.update_session_drop_target(target, position, cx)
                });
            },
            move |drag, window, cx| {
                cx.stop_propagation();
                let _ = drop.update(cx, |app, cx| {
                    app.complete_session_row_drop(drag, kind, window, cx)
                });
            },
        )
    }

    pub(super) fn can_move_to(&self, kind: SessionRailKind) -> bool {
        self.app_session_id > 0 && self.kind != kind
    }

    pub(super) fn can_drop_on(&self, kind: SessionRailKind, target: i64) -> bool {
        self.can_move_to(kind)
            || (kind == SessionRailKind::Project
                && self.kind == kind
                && self.app_session_id > 0
                && target > 0
                && self.app_session_id != target)
    }
}

impl Render for DraggedSession {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(theme().size(260.0))
            .px(theme().space.md)
            .py(theme().space.sm)
            .rounded(theme().radius)
            .bg(theme().colors.surface)
            .border(theme().border)
            .border_color(theme().colors.indicator)
            .shadow_md()
            .child(
                div()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme().colors.text)
                    .child(self.title.clone()),
            )
            .child(
                div()
                    .mt(theme().size(2.0))
                    .text_size(theme().type_scale.caption)
                    .text_color(theme().colors.subtle)
                    .child(self.project.clone()),
            )
    }
}
