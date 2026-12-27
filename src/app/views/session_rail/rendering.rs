use gpui::{
    Bounds, Div, DragMoveEvent, FontWeight, InteractiveElement as _, ListState, Pixels, Point,
    Stateful, Styled as _, WeakEntity, div,
};

use super::{FarcasterApp, drag::DraggedSession, groups::SessionRailKind};
use crate::app::ui::{
    primitives::{Panel, PanelSlot, ReorderPosition},
    theme::theme,
};

pub(super) const ARCHIVED_OPEN_ROWS: usize = 5;

pub(super) fn session_scrollbar(
    handle: &(impl gpui_base::ScrollbarHandle + Clone),
) -> gpui_base::Scrollbar {
    gpui_base::Scrollbar::vertical(handle)
        .mode(gpui_base::ScrollbarMode::Always)
        .styles(|styles| {
            styles.thumb(|thumb| {
                thumb
                    .width(theme().size(3.0))
                    .inset(theme().size(1.0))
                    .bg(theme().colors.subtle.opacity(0.13))
            })
        })
}

pub(super) fn section_header_height() -> Pixels {
    crate::app::ui::grid::header_height()
}

pub(super) fn session_section_header() -> Div {
    div()
        .w_full()
        .h(section_header_height())
        .pt(theme().space.sm)
        .flex_none()
        .flex()
        .items_center()
        .gap(theme().space.xs)
        .pr(theme().space.xs)
        .text_size(theme().type_scale.body_small)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme().colors.muted)
}

fn session_list_end_target(
    viewport: Bounds<Pixels>,
    last_row: Option<(i64, Bounds<Pixels>)>,
    pointer: Point<Pixels>,
) -> Option<i64> {
    let (id, bounds) = last_row?;
    (viewport.contains(&pointer) && pointer.y >= bounds.bottom()).then_some(id)
}

pub(super) fn active_session_drop_target(
    section: Stateful<Div>,
    list: ListState,
    last_row: Option<(usize, i64)>,
    entity: WeakEntity<FarcasterApp>,
) -> Stateful<Div> {
    let end_target = move |drag: &DraggedSession, pointer| {
        session_list_end_target(
            list.viewport_bounds(),
            last_row.and_then(|(index, id)| list.bounds_for_item(index).map(|bounds| (id, bounds))),
            pointer,
        )
        .filter(|id| drag.can_drop_on(SessionRailKind::Project, *id))
    };
    let can_drop_target = end_target.clone();
    let move_target = end_target.clone();
    let move_entity = entity.clone();
    section
        .can_drop(move |value, window, _| {
            value.downcast_ref::<DraggedSession>().is_some_and(|drag| {
                drag.can_move_to(SessionRailKind::Project)
                    || can_drop_target(drag, window.mouse_position()).is_some()
            })
        })
        .on_drag_move(move |event: &DragMoveEvent<DraggedSession>, _, cx| {
            if let Some(target) = move_target(event.drag(cx), event.event.position) {
                let _ = move_entity.update(cx, |this, cx| {
                    this.update_session_drop_target(target, ReorderPosition::After, cx);
                });
            }
        })
        .on_drop(move |drag: &DraggedSession, window, cx| {
            cx.stop_propagation();
            let target = end_target(drag, window.mouse_position());
            let _ = entity.update(cx, |this, cx| {
                this.sessions.drop_target = target.map(|id| (id, ReorderPosition::After));
                this.complete_session_row_drop(drag, SessionRailKind::Project, window, cx);
            });
        })
}

pub(super) fn session_section_drop_target(
    section: Stateful<Div>,
    kind: SessionRailKind,
    entity: WeakEntity<FarcasterApp>,
) -> Stateful<Div> {
    section
        .can_drop(move |value, _, _| {
            value
                .downcast_ref::<DraggedSession>()
                .is_some_and(|drag| drag.can_move_to(kind))
        })
        .on_drop(move |drag: &DraggedSession, window, cx| {
            cx.stop_propagation();
            let _ = entity.update(cx, |this, cx| {
                this.complete_session_category_drop(drag, kind, window, cx);
            });
        })
}

pub(super) fn session_panel_height(rows: usize) -> Pixels {
    Panel::header_height() + super::session_row_height() * rows as f32
}

pub(super) fn archived_panel_slot(archived: usize, collapsed: bool) -> PanelSlot {
    session_panel_slot(archived.min(ARCHIVED_OPEN_ROWS), collapsed)
}

pub(super) fn session_panel_slot(rows: usize, collapsed: bool) -> PanelSlot {
    if collapsed {
        return PanelSlot::new(Panel::header_height(), Panel::header_height());
    }
    PanelSlot::new(session_panel_height(1), session_panel_height(rows.max(1)))
}

pub(super) fn archived_panel_rows(height: Pixels) -> usize {
    ((height - Panel::header_height()) / super::session_row_height()).max(0.0) as usize
}

#[cfg(test)]
#[path = "rendering_tests.rs"]
mod tests;
