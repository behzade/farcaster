use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, FocusHandle, IntoElement as _, ParentElement as _, Pixels, Point,
    Styled as _, UniformListDecoration, UniformListScrollHandle, Window, div, point, px,
};

#[derive(Clone)]
pub(super) struct WorkerRow {
    pub activity: crate::agent_activity::AgentActivity,
    pub depth: usize,
    pub session: crate::sessions::SessionSummary,
    pub session_key: crate::sessions::SessionKey,
    pub focus: Option<FocusHandle>,
}

pub(in crate::app::views) type WorkerCache = RefCell<Option<Rc<PreparedWorkers>>>;

pub(in crate::app::views) struct PreparedWorkers {
    pub(in crate::app::views) root: Option<crate::sessions::SessionKey>,
    pub(super) needs_input: bool,
    pub(super) shared_model: Option<String>,
    pub(super) details: WorkerDetails,
    pub(super) rows: Vec<Rc<WorkerRow>>,
    pub(super) older_by_key: std::collections::HashMap<crate::sessions::SessionKey, usize>,
    pub(super) visible: Rc<Vec<Rc<WorkerRow>>>,
    pub(super) keys: WorkerKeys,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkerDetails {
    ModelAndEffort,
    Effort,
    None,
}

impl WorkerDetails {
    pub(super) fn for_rows(rows: &[Rc<WorkerRow>]) -> (Option<String>, Self) {
        let Some(first) = rows.first().map(|row| &row.session) else {
            return (None, Self::ModelAndEffort);
        };
        let Some((provider, model)) = first.model.as_ref().filter(|(_, model)| !model.is_empty())
        else {
            return (None, Self::ModelAndEffort);
        };
        if rows.iter().any(|row| row.session.model != first.model) {
            return (None, Self::ModelAndEffort);
        }
        if rows
            .iter()
            .any(|row| row.session.thinking_level != first.thinking_level)
        {
            return (Some(format!("{provider} · {model}")), Self::Effort);
        }
        let label = super::agents::execution_label(
            None,
            first.model.as_ref(),
            first.thinking_level.as_deref(),
        );
        (Some(label), Self::None)
    }

    pub(super) fn row_height(self) -> Pixels {
        let t = crate::app::ui::theme::theme();
        let lines = if self == Self::ModelAndEffort {
            2.0
        } else {
            1.0
        };
        t.type_scale.line_body * lines + t.space.xs * 2. + t.size(1.)
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static PREPARATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

type WorkerKeys = Rc<Vec<(String, FocusHandle)>>;

#[derive(Default)]
pub(in crate::app::views) struct WorkerLayout {
    keys: WorkerKeys,
    height: Pixels,
}

pub(super) type RenderRow = Rc<dyn Fn(usize, &mut App) -> AnyElement>;

pub(super) struct FocusedRow {
    pub handles: WorkerKeys,
    pub render: RenderRow,
}

impl UniformListDecoration for FocusedRow {
    fn compute(
        &self,
        visible: Range<usize>,
        _: Bounds<Pixels>,
        _: Point<Pixels>,
        height: Pixels,
        _: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let focused = window.focused(cx).and_then(|focused| {
            self.handles
                .iter()
                .position(|(_, handle)| handle == &focused)
        });
        let Some(index) = focused.filter(|index| !visible.contains(index)) else {
            return div().into_any_element();
        };
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .absolute()
                    .top(height * index)
                    .w_full()
                    .h(height)
                    .child((self.render)(index, cx)),
            )
            .into_any_element()
    }
}

pub(super) fn reconcile(
    scroll: &UniformListScrollHandle,
    current: &RefCell<WorkerLayout>,
    next: &WorkerKeys,
    height: Pixels,
) {
    let mut current = current.borrow_mut();
    if current.height == height && Rc::ptr_eq(&current.keys, next) {
        return;
    }
    if current.height == height && current.keys == *next {
        current.keys = next.clone();
        return;
    }
    let mut state = scroll.0.borrow_mut();
    let offset = state.base_handle.offset();
    // Sharing a model label in the header turns two-line rows into one-line rows.
    let old_height = if current.keys.is_empty() {
        height
    } else {
        current.height
    };
    let top = (-offset.y / old_height).floor().max(0.0) as usize;
    let next_top = current
        .keys
        .get(top)
        .and_then(|(key, _)| next.iter().position(|(next, _)| next == key))
        .unwrap_or_else(|| top.min(next.len().saturating_sub(1)));
    let within_row = (-offset.y - old_height * top) * (height / old_height);
    let y = if next.is_empty() {
        px(0.0)
    } else {
        -(height * next_top + within_row)
    };
    state.base_handle.set_offset(point(offset.x, y));
    state.deferred_scroll_to_item = state.deferred_scroll_to_item.and_then(|mut pending| {
        if current.keys.is_empty() {
            return Some(pending);
        }
        let (key, _) = current.keys.get(pending.item_index)?;
        pending.item_index = next.iter().position(|(next, _)| next == key)?;
        Some(pending)
    });
    *current = WorkerLayout {
        keys: next.clone(),
        height,
    };
}
