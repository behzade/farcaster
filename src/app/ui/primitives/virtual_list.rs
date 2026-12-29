use std::{cell::RefCell, rc::Rc};

use gpui::{
    Div, InteractiveElement as _, IntoElement, ListAlignment, ListOffset, ListState,
    ParentElement as _, Styled as _, div, list, px,
};

use crate::app::ui::theme::theme;

type CachedRows<K, T, S> = (K, Rc<ListRows<T, S>>);

/// A variable-height list for data that can grow without bound. Keep this on
/// the view. Key it by the search/filter settings and invalidate on data changes.
/// Prepare data once, then build elements only for rows near the viewport.
pub(crate) struct VirtualList<K, T, S = ()> {
    cached: RefCell<Option<CachedRows<K, T, S>>>,
    restore: Option<(K, ListOffset)>,
}

pub(crate) struct ListRows<T, S = ()> {
    pub items: Vec<T>,
    pub summary: S,
    scroll: ListState,
}

impl<K, T, S> Default for VirtualList<K, T, S> {
    fn default() -> Self {
        Self {
            cached: RefCell::default(),
            restore: None,
        }
    }
}

impl<K: PartialEq, T, S> VirtualList<K, T, S> {
    pub fn invalidate(&mut self) {
        if let Some((key, rows)) = self.cached.get_mut().take() {
            self.restore = Some((key, rows.scroll.logical_scroll_top()));
        }
    }

    pub fn prepare(&self, key: K, prepare: impl FnOnce(&K) -> (Vec<T>, S)) -> Rc<ListRows<T, S>> {
        let mut cache = self.cached.borrow_mut();
        if let Some((current, rows)) = cache.as_ref()
            && *current == key
        {
            return rows.clone();
        }
        let (items, summary) = prepare(&key);
        let scroll = ListState::new(items.len(), ListAlignment::Top, theme().size(100.));
        if cache.is_none()
            && let Some((previous, top)) = &self.restore
            && *previous == key
            && top.item_ix < items.len()
        {
            scroll.scroll_to(*top);
        }
        let rows = Rc::new(ListRows {
            items,
            summary,
            scroll,
        });
        *cache = Some((key, rows.clone()));
        rows
    }
}

impl<T: 'static, S: 'static> ListRows<T, S> {
    pub fn adjacent(&self, selected: impl Fn(&T) -> bool, delta: isize) -> Option<&T> {
        let count = self.items.len();
        if count == 0 {
            return None;
        }
        let current = self
            .items
            .iter()
            .position(selected)
            .unwrap_or(if delta < 0 { 0 } else { count - 1 });
        let index = (current as isize + delta).rem_euclid(count as isize) as usize;
        reveal_item(&self.scroll, index);
        self.items.get(index)
    }

    pub fn render<E: IntoElement>(self: &Rc<Self>, mut row: impl FnMut(&T) -> E + 'static) -> Div {
        let measured = self.scroll.clone();
        let previous_width = measured.viewport_bounds().size.width;
        let rows = self.clone();
        let scroll = self.scroll.clone();
        let previous_top = scroll.logical_scroll_top();
        div()
            .size_full()
            .min_h_0()
            .on_scroll(move |_, _, cx| {
                // In a nested list, let the enclosing pane scroll only at the edges.
                if scroll.logical_scroll_top() != previous_top {
                    cx.stop_propagation();
                }
            })
            .on_children_prepainted(move |_, _, _| {
                if measured.viewport_bounds().size.width != previous_width {
                    estimate_unseen_rows(measured.clone());
                }
            })
            .child(
                list(self.scroll.clone(), move |index, _, _| {
                    div()
                        .w_full()
                        .pb(theme().space.xs)
                        .child(row(&rows.items[index]))
                        .into_any_element()
                })
                .size_full(),
            )
    }
}

// GPUI clears height hints on first layout and width changes. Use the measured
// rows to estimate how many unseen rows a large wheel delta should cross.
fn estimate_unseen_rows(list: ListState) {
    let top = list.logical_scroll_top().item_ix;
    let mut height = px(0.);
    let mut count = 0;
    while let Some(bounds) = list.bounds_for_item(top + count) {
        height += bounds.size.height;
        count += 1;
    }
    if count > 0 && count < list.item_count() {
        list.with_uniform_item_height(height / count as f32);
    }
}

pub(crate) fn reveal_item(list: &ListState, index: usize) {
    // Nearest-edge scrolling needs a measured target. Jump to unseen rows by index.
    if list.bounds_for_item(index).is_none() {
        list.scroll_to(ListOffset {
            item_ix: index,
            offset_in_item: px(0.),
        });
    } else {
        list.scroll_to_reveal_item(index);
    }
}

#[cfg(test)]
#[path = "virtual_list_tests.rs"]
mod tests;
