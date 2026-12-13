use std::{cell::RefCell, collections::BTreeMap, ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, DispatchPhase, Div, Element, ElementId,
    EntityId, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, InteractiveElement as _,
    IntoElement, LayoutId, ListOffset, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, ScrollEvent, ScrollSource, Size, Style, Styled as _, Window, div, point, px, relative,
};

#[path = "list/height_index.rs"]
mod height_index;
use self::height_index::HeightIndex;
use std::time::Instant;

type RenderRow = dyn FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static;
type ScrollHandler = dyn FnMut(bool, &mut Window, &mut App) + 'static;
type HistoryHandler = dyn FnMut(&mut Window, &mut App) + 'static;
type SelectionText = dyn Fn(std::ops::RangeInclusive<usize>) -> String + 'static;

pub const TRANSCRIPT_SELECTION_KEY_CONTEXT: &str = "PiTranscriptSelection";

#[derive(Default)]
struct StateInner {
    preview: bool,
    unit: Option<Pixels>,
    preview_scrolled: bool,
    loading_boundary: Option<usize>,
    painted_history_top: Option<ListOffset>,
    bottom_align: bool,
    heights: HeightIndex,
    scroll_y: Pixels,
    viewport_height: Pixels,
    width: Option<Pixels>,
    following_tail: bool,
    pending_restore: Option<ListOffset>,
    pending_scroll: Pixels,
    next_frame_token: u64,
    scheduled_frame: Option<u64>,
    selection_drag_active: bool,
    selection_press: Option<gpui::Point<Pixels>>,
    selection_moved: bool,
    selection_anchor_candidate: Option<usize>,
    selection_anchor: Option<usize>,
    selection_cursor: Option<usize>,
    selection_drag_position: Option<gpui::Point<Pixels>>,
    selection_scroll_delta: Option<Pixels>,
    selection_text: Option<String>,
    scroll_handler: Option<Rc<RefCell<Box<ScrollHandler>>>>,
    history_handler: Option<Rc<RefCell<Box<HistoryHandler>>>>,
}

impl StateInner {
    fn unit(&self) -> Pixels {
        self.unit.unwrap_or(px(1.0))
    }

    fn maximum_scroll(&self) -> Pixels {
        let end = self.heights.total() - self.viewport_height;
        if self.bottom_align {
            end
        } else {
            end.max(px(0.0))
        }
    }

    fn constrained_scroll(&self, y: Pixels) -> Pixels {
        let end = self.maximum_scroll();
        let start = if let Some(first_safe) = self.loading_boundary {
            self.heights.prefix(first_safe) - self.viewport_height
        } else {
            px(0.0)
        };
        y.max(start).min(end)
    }

    fn clamp_scroll(&mut self) {
        self.scroll_y = self.constrained_scroll(self.scroll_y);
    }

    fn logical_scroll_top(&self) -> ListOffset {
        let item_ix = self
            .heights
            .row_at(self.scroll_y)
            .max(self.loading_boundary.unwrap_or(0))
            .min(self.heights.len());
        ListOffset {
            item_ix,
            offset_in_item: self.scroll_y - self.heights.prefix(item_ix),
        }
    }

    fn restore_anchor(&mut self, anchor: ListOffset) {
        let item_ix = anchor.item_ix.min(self.heights.len());
        let offset = self.heights.height(item_ix).map_or(px(0.0), |height| {
            // A negative offset places a known row below the viewport top.
            anchor.offset_in_item.min(height)
        });
        self.scroll_y = self.heights.prefix(item_ix) + offset;
        self.clamp_scroll();
    }

    fn layout_range(&self, overdraw: Pixels) -> Range<usize> {
        if self.following_tail {
            // Use only distances from the bottom. Subtracting the height of a
            // long prefix can round a subpixel offset differently at handoff.
            let mut remaining = self.viewport_height + overdraw;
            let end = self.heights.len();
            let mut start = end;
            while start > self.loading_boundary.unwrap_or(0) && remaining > px(0.0) {
                start -= 1;
                remaining -= self.heights.height(start).expect("row exists");
            }
            return start..end;
        }
        let start_y = (self.scroll_y - overdraw).max(px(0.0));
        let end_y = self.scroll_y + self.viewport_height + overdraw;
        let start = self
            .heights
            .row_at(start_y)
            .max(self.loading_boundary.unwrap_or(0));
        let end = if end_y >= self.heights.total() {
            self.heights.len()
        } else {
            self.heights.row_at(end_y).saturating_add(1)
        };
        start.min(end)..end.min(self.heights.len())
    }

    fn begin_frame(&mut self, size: Size<Pixels>) -> (Pixels, bool) {
        self.viewport_height = size.height;
        self.clamp_scroll();
        if self
            .width
            .is_none_or(|width| f32::from(width - size.width).abs() >= 0.5)
        {
            self.width = Some(size.width);
            self.heights.invalidate_all();
        }

        // Newly visible rows may grow when measured at the current chat width.
        // Keep the part of a downward scroll beyond the estimated end for this frame.
        let remaining = (self.scroll_y - self.pending_scroll - self.maximum_scroll()).max(px(0.));
        let scrolled = self.apply_pending_scroll();
        if self.following_tail {
            self.scroll_y = self.maximum_scroll();
        }
        (remaining, scrolled)
    }

    fn apply_pending_scroll(&mut self) -> bool {
        let pending = std::mem::replace(&mut self.pending_scroll, px(0.0));
        self.scheduled_frame = None;
        if pending == px(0.0) {
            return false;
        }
        self.preview_scrolled |= self.preview;
        self.scroll_y = self.constrained_scroll(self.scroll_y - pending);
        if pending > px(0.0) {
            self.following_tail = false;
        }
        true
    }

    fn resume_tail_at_end(&mut self) {
        if !self.following_tail && self.scroll_y >= self.maximum_scroll() - self.unit() {
            self.following_tail = true;
            self.scroll_y = self.maximum_scroll();
        }
    }

    fn accumulate_scroll(&mut self, delta: Pixels) -> bool {
        if delta == px(0.0) {
            return false;
        }
        self.pending_restore = None;
        self.pending_scroll += delta;
        let maximum = self.maximum_scroll();
        let projected = self.constrained_scroll(self.scroll_y - self.pending_scroll);
        let resumes_tail = !self.following_tail
            && self.pending_scroll < px(0.0)
            && self.scroll_y >= maximum - self.unit();
        if projected == self.scroll_y && !resumes_tail {
            self.pending_scroll = px(0.0);
            return false;
        }
        true
    }

    fn queue_scroll(&mut self, delta: Pixels) -> Option<u64> {
        if !self.accumulate_scroll(delta) || self.scheduled_frame.is_some() {
            return None;
        }
        self.next_frame_token = self.next_frame_token.wrapping_add(1);
        self.scheduled_frame = Some(self.next_frame_token);
        self.scheduled_frame
    }

    fn should_notify(&mut self, token: u64) -> bool {
        if self.scheduled_frame != Some(token) {
            return false;
        }
        if self.pending_scroll == px(0.0) {
            self.scheduled_frame = None;
            return false;
        }
        true
    }

    fn row_at_viewport_y(&self, y: Pixels) -> Option<usize> {
        (!self.heights.is_empty()).then(|| {
            self.heights
                .row_at((self.scroll_y + y).max(px(0.0)))
                .min(self.heights.len() - 1)
        })
    }

    fn confirm_selection_drag(&mut self, has_selection: bool, cursor: Option<usize>) -> bool {
        if self.selection_anchor.is_none() && self.selection_drag_active && has_selection {
            self.selection_anchor = self.selection_anchor_candidate;
        }
        if self.selection_anchor.is_some() {
            self.selection_cursor = cursor;
        }
        self.selection_anchor.is_some()
    }

    fn selection_range(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let (Some(anchor), Some(cursor)) = (self.selection_anchor, self.selection_cursor) else {
            return None;
        };
        (anchor != cursor).then_some(anchor.min(cursor)..=anchor.max(cursor))
    }

    fn selection_contains(&self, key: usize) -> bool {
        self.selection_range()
            .is_some_and(|range| range.contains(&key))
    }

    fn clear_selection(&mut self) {
        self.selection_drag_active = false;
        self.selection_press = None;
        self.selection_anchor_candidate = None;
        self.selection_anchor = None;
        self.selection_cursor = None;
        self.selection_drag_position = None;
        self.selection_scroll_delta = None;
        self.selection_text = None;
    }

    fn set_selection_scroll(&mut self, delta: Option<Pixels>) -> Option<u64> {
        self.selection_scroll_delta = delta;
        delta.and_then(|delta| self.queue_scroll(-delta))
    }

    fn continue_selection_scroll(&mut self) -> Option<u64> {
        self.selection_scroll_delta
            .and_then(|delta| self.queue_scroll(-delta))
    }
}

#[derive(Clone, Default)]
pub struct TranscriptListState(Rc<RefCell<StateInner>>);

impl TranscriptListState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn new_history_tail(loading_boundary: Option<usize>) -> Self {
        Self(Rc::new(RefCell::new(StateInner {
            preview: true,
            loading_boundary,
            bottom_align: loading_boundary.is_some(),
            following_tail: true,
            ..Default::default()
        })))
    }

    pub fn set_layout_unit(&self, unit: Pixels) {
        self.0.borrow_mut().unit = Some(unit);
    }

    pub fn set_bottom_alignment(&self) {
        self.0.borrow_mut().bottom_align = true;
    }

    pub fn item_count(&self) -> usize {
        self.0.borrow().heights.len()
    }

    pub fn is_history_tail(&self) -> bool {
        self.0.borrow().preview
    }

    pub fn preview_scrolled(&self) -> bool {
        self.0.borrow().preview_scrolled
    }

    pub fn set_loading_boundary(&self, boundary: Option<usize>) {
        let mut state = self.0.borrow_mut();
        state.loading_boundary = boundary;
        state.bottom_align |= boundary.is_some();
    }

    pub fn inherit_alignment(&self, source: &Self) {
        self.0.borrow_mut().bottom_align = source.0.borrow().bottom_align
    }

    pub fn painted_history_top(&self) -> Option<ListOffset> {
        self.0.borrow().painted_history_top
    }

    pub fn take_history_handoff_position(&self) -> Option<(ListOffset, bool)> {
        let mut state = self.0.borrow_mut();
        let mut top = state.painted_history_top?;
        if state.apply_pending_scroll() {
            state.resume_tail_at_end();
            top = state.logical_scroll_top();
            state.painted_history_top = Some(top);
        }
        Some((top, state.following_tail))
    }

    pub fn inherit_painted_top(&self, offset: ListOffset) {
        self.0.borrow_mut().painted_history_top = Some(offset);
    }

    pub fn move_layout_to(&self, other: &Self) {
        let mut source = self.0.borrow_mut();
        let mut dest = other.0.borrow_mut();
        dest.heights = std::mem::take(&mut source.heights);
        dest.scroll_y = source.scroll_y;
        dest.viewport_height = source.viewport_height;
        dest.width = source.width;
        dest.bottom_align = source.bottom_align;
        dest.loading_boundary = source.loading_boundary;
        dest.following_tail = source.following_tail;
        dest.pending_restore = source.pending_restore.take();
        dest.pending_scroll = px(0.0);
        dest.scheduled_frame = None;
        dest.painted_history_top = None;
        dest.clear_selection();
        source.pending_scroll = px(0.0);
        source.scheduled_frame = None;
    }

    pub fn reset(&self) {
        let mut state = self.0.borrow_mut();
        state.heights = HeightIndex::default();
        state.bottom_align = false;
        state.loading_boundary = None;
        state.painted_history_top = None;
        state.scroll_y = px(0.0);
        state.pending_scroll = px(0.0);
        state.following_tail = false;
        state.pending_restore = None;
        state.clear_selection();
    }

    pub fn splice_with_size_hints(
        &self,
        old_range: Range<usize>,
        size_hints: impl IntoIterator<Item = Pixels>,
    ) {
        let mut state = self.0.borrow_mut();
        state.painted_history_top = None;
        let was_empty = state.heights.is_empty();
        let anchor = state.logical_scroll_top();
        let old_len = old_range.len();
        let unit = state.unit();
        let replacement_len = state.heights.splice(old_range.clone(), size_hints, unit);
        if state
            .selection_range()
            .is_some_and(|range| *range.end() >= old_range.start)
        {
            state.clear_selection();
        }

        let (anchor_index, anchor_offset) = if was_empty {
            (0, px(0.0))
        } else if old_range.contains(&anchor.item_ix) {
            (old_range.start.min(state.heights.len()), px(0.0))
        } else if old_range.end <= anchor.item_ix {
            (
                anchor
                    .item_ix
                    .saturating_sub(old_len)
                    .saturating_add(replacement_len)
                    .min(state.heights.len()),
                anchor.offset_in_item,
            )
        } else {
            (anchor.item_ix, anchor.offset_in_item)
        };
        state.scroll_y = state.heights.prefix(anchor_index) + anchor_offset;
        state.clamp_scroll();
    }

    pub fn remeasure_items(&self, range: Range<usize>) {
        let mut state = self.0.borrow_mut();
        state.heights.invalidate(range);
    }

    pub fn viewport_height(&self) -> Pixels {
        self.0.borrow().viewport_height
    }

    pub fn scroll_by(&self, distance: Pixels, window: &Window, view: EntityId) {
        if let Some(token) = self.queue_scroll(-distance) {
            request_scroll_frame(window, view, self.clone(), token);
        }
    }

    pub fn logical_scroll_top(&self) -> ListOffset {
        let state = self.0.borrow();
        state
            .pending_restore
            .unwrap_or_else(|| state.logical_scroll_top())
    }

    pub fn has_pending_restore(&self) -> bool {
        self.0.borrow().pending_restore.is_some()
    }

    pub fn has_pending_scroll(&self) -> bool {
        self.0.borrow().pending_scroll != px(0.0)
    }

    pub fn restore_scroll(&self, offset: ListOffset) {
        self.scroll_to(ListOffset {
            item_ix: offset.item_ix,
            offset_in_item: px(0.0),
        });
        self.0.borrow_mut().pending_restore = Some(offset);
    }

    pub fn scroll_to(&self, offset: ListOffset) {
        let mut state = self.0.borrow_mut();
        let index = offset.item_ix.min(state.heights.len());
        if state.pending_restore.is_some() {
            state.pending_restore = Some(offset);
            state.scroll_y = state.heights.prefix(index);
        } else {
            state.scroll_y = state.heights.prefix(index) + offset.offset_in_item;
        }
        if index < state.heights.len() {
            state.following_tail = false;
        }
        state.clamp_scroll();
    }

    pub fn scroll_to_start(&self) {
        let mut state = self.0.borrow_mut();
        state.pending_restore = None;
        state.pending_scroll = px(0.0);
        state.following_tail = false;
        state.scroll_y = px(0.0);
    }

    pub fn scroll_to_end(&self) {
        let mut state = self.0.borrow_mut();
        state.pending_restore = None;
        state.pending_scroll = px(0.0);
        state.following_tail = true;
        state.scroll_y = state.maximum_scroll();
    }

    pub fn pause_following_tail(&self) {
        self.0.borrow_mut().following_tail = false;
    }

    pub fn is_following_tail(&self) -> bool {
        self.0.borrow().following_tail
    }

    pub fn set_scroll_handler(&self, handler: impl FnMut(bool, &mut Window, &mut App) + 'static) {
        self.0.borrow_mut().scroll_handler = Some(Rc::new(RefCell::new(Box::new(handler))));
    }

    pub fn set_history_handler(&self, handler: impl FnMut(&mut Window, &mut App) + 'static) {
        self.0.borrow_mut().history_handler = Some(Rc::new(RefCell::new(Box::new(handler))));
    }

    pub fn selection_contains(&self, key: usize) -> bool {
        self.0.borrow().selection_contains(key)
    }

    pub fn selected_text(&self) -> Option<String> {
        self.0.borrow().selection_text.clone()
    }

    pub fn copy_selection_text(&self, window: &mut Window, cx: &mut App) -> Option<String> {
        self.selected_text().or_else(|| {
            let text = gpui_base::TextSelection::selected_text(window, cx);
            (!text.is_empty()).then_some(text)
        })
    }

    fn queue_scroll(&self, delta: Pixels) -> Option<u64> {
        self.0.borrow_mut().queue_scroll(delta)
    }
}

pub fn transcript_list_grouped(
    state: TranscriptListState,
    selection_key: impl Fn(usize) -> usize + 'static,
    selection_text: impl Fn(std::ops::RangeInclusive<usize>) -> String + 'static,
    render_row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> TranscriptList {
    TranscriptList {
        state,
        selection_key: Rc::new(selection_key),
        selection_text: Rc::new(selection_text),
        render_row: Box::new(render_row),
        observer: (),
        layout_started: None,
        loading_earlier: None,
        overdraw: px(400.0),
    }
}

#[derive(Clone, Copy)]
pub enum ListOperation {
    Layout,
    Prepaint,
    Paint,
}

pub trait ListObserver: 'static {
    type Timer;

    fn measure(&self, operation: ListOperation, rows: usize) -> Self::Timer;
    fn track_first_paint(&self) -> bool {
        false
    }
    fn track_geometry(&self) -> bool {
        false
    }
    fn will_paint(&self, _layout: Instant, _prepaint: Instant) {}
    fn did_paint(&self, _rows: usize, _geometry: Option<Vec<(Pixels, Pixels)>>) {}
    fn did_scroll(&self, _phase: gpui::TouchPhase) {}
}

impl ListObserver for () {
    type Timer = ();
    fn measure(&self, _: ListOperation, _: usize) {}
}

type LoadingEarlier = dyn Fn(Pixels) -> AnyElement;

pub const LOADING_EARLIER: &str = "Loading earlier messages…";

pub fn earlier_history_gap(height: Pixels) -> Div {
    div()
        .w_full()
        .h(height)
        .overflow_hidden()
        .flex()
        .flex_col()
        .justify_end()
        .debug_selector(|| "transcript-older-loading".into())
}

pub struct TranscriptList<Observer = ()> {
    observer: Observer,
    layout_started: Option<Instant>,
    loading_earlier: Option<Box<LoadingEarlier>>,
    overdraw: Pixels,
    state: TranscriptListState,
    selection_key: Rc<dyn Fn(usize) -> usize>,
    selection_text: Rc<SelectionText>,
    render_row: Box<RenderRow>,
}

impl<Observer: ListObserver> TranscriptList<Observer> {
    pub fn observe<Next: ListObserver>(self, observer: Next) -> TranscriptList<Next> {
        TranscriptList {
            observer,
            layout_started: self.layout_started,
            loading_earlier: self.loading_earlier,
            overdraw: self.overdraw,
            state: self.state,
            selection_key: self.selection_key,
            selection_text: self.selection_text,
            render_row: self.render_row,
        }
    }

    pub fn with_layout(
        mut self,
        unit: Pixels,
        overdraw: Pixels,
        loading_earlier: impl Fn(Pixels) -> AnyElement + 'static,
    ) -> Self {
        self.state.set_layout_unit(unit);
        self.overdraw = overdraw;
        self.loading_earlier = Some(Box::new(loading_earlier));
        self
    }

    fn layout_row(
        &mut self,
        index: usize,
        available: Size<AvailableSpace>,
        window: &mut Window,
        cx: &mut App,
    ) -> FrameRow {
        let _timing = self.observer.measure(ListOperation::Layout, 1);
        let mut element = (self.render_row)(index, window, cx);
        let height = element
            .layout_as_root(available, window, cx)
            .height
            .max(self.state.0.borrow().unit());
        FrameRow {
            index,
            element,
            height,
        }
    }
}

impl<Observer: ListObserver + Clone> IntoElement for TranscriptList<Observer> {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

struct FrameRow {
    index: usize,
    element: AnyElement,
    height: Pixels,
}

pub struct TranscriptPrepaintState {
    geometry: Option<Vec<(Pixels, Pixels)>>,
    hitbox: Hitbox,
    rows: Vec<AnyElement>,
    older_loading: Option<AnyElement>,
    prepaint_started: Option<Instant>,
    history_top: Option<ListOffset>,
}

impl TranscriptPrepaintState {
    fn paint_rows(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
        observer: &impl ListObserver,
        layout_started: Option<Instant>,
    ) {
        let traced = self
            .history_top
            .and(layout_started.zip(self.prepaint_started));
        if let Some((layout, prepaint)) = traced {
            observer.will_paint(layout, prepaint);
        }
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let _timing = observer.measure(ListOperation::Paint, self.rows.len());
            if let Some(loading) = &mut self.older_loading {
                loading.paint(window, cx);
            }
            for row in &mut self.rows {
                row.paint(window, cx);
            }
        });
        if traced.is_some() {
            observer.did_paint(self.rows.len(), self.geometry.take());
        }
    }
}

impl<Observer: ListObserver + Clone> Element for TranscriptList<Observer> {
    type RequestLayoutState = ();
    type PrepaintState = TranscriptPrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.layout_started = self.observer.track_first_paint().then(Instant::now);
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let prepaint_started = self.layout_started.map(|_| Instant::now());
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let (remaining_scroll, viewport_scrolled) =
            self.state.0.borrow_mut().begin_frame(bounds.size);
        let (anchor, handler, following_before_layout) = {
            let mut state = self.state.0.borrow_mut();
            let anchor = state
                .pending_restore
                .take()
                .unwrap_or_else(|| state.logical_scroll_top());
            if state.selection_drag_active
                && state.selection_anchor.is_some()
                && let Some(position) = state.selection_drag_position
                && let Some(row) = state.row_at_viewport_y(position.y - bounds.top())
            {
                state.selection_cursor = Some((self.selection_key)(row));
            }
            (anchor, state.scroll_handler.clone(), state.following_tail)
        };

        let available = gpui::size(bounds.size.width.into(), AvailableSpace::MinContent);
        let overdraw = self.overdraw;
        let mut frame_rows = BTreeMap::new();

        let loading_boundary = self.state.0.borrow().loading_boundary;
        let boundary = loading_boundary.unwrap_or(0);
        let (scroll_y, following_tail, visible_range) = loop {
            if self.state.is_following_tail() {
                let end = self.state.0.borrow().heights.len();
                let mut start = end;
                let mut remaining = bounds.size.height;
                while start > boundary && remaining > px(0.) {
                    start -= 1;
                    let row = frame_rows
                        .entry(start)
                        .or_insert_with(|| self.layout_row(start, available, window, cx));
                    let mut state = self.state.0.borrow_mut();
                    let unit = state.unit();
                    state.heights.set_height(start, row.height, unit);
                    remaining -= row.height;
                }
                let mut state = self.state.0.borrow_mut();
                state.scroll_y = state.maximum_scroll();
                break (state.scroll_y, true, start..end);
            }
            let needed = {
                let state = self.state.0.borrow();
                let visible = state.layout_range(px(0.0));
                state
                    .layout_range(overdraw)
                    .filter(|index| {
                        !frame_rows.contains_key(index)
                            && (visible.contains(index) || !state.heights.is_measured(*index))
                    })
                    .collect::<Vec<_>>()
            };

            if !needed.is_empty() {
                let rows = needed
                    .into_iter()
                    .map(|index| self.layout_row(index, available, window, cx))
                    .collect::<Vec<_>>();
                let mut state = self.state.0.borrow_mut();
                let unit = state.unit();
                for row in rows {
                    if row.index < state.heights.len() {
                        state.heights.set_height(row.index, row.height, unit);
                    }
                    frame_rows.insert(row.index, row);
                }
                state.restore_anchor(anchor);
                if remaining_scroll > px(0.) {
                    state.scroll_y = state.constrained_scroll(state.scroll_y + remaining_scroll);
                }
                if state.following_tail {
                    state.scroll_y = state.maximum_scroll();
                }
                continue;
            }

            let mut state = self.state.0.borrow_mut();
            state.resume_tail_at_end();
            let visible = state.layout_range(px(0.0));
            if visible.clone().all(|index| frame_rows.contains_key(&index)) {
                break (state.scroll_y, state.following_tail, visible);
            }
        };

        let mut geometry = self
            .observer
            .track_geometry()
            .then(|| Vec::with_capacity(visible_range.len()));
        let mut rows = Vec::with_capacity(visible_range.len());
        let mut row_y = if following_tail {
            let mut top = bounds.bottom();
            for index in visible_range.clone().rev() {
                top -= frame_rows[&index].height;
            }
            if self.state.0.borrow().bottom_align {
                top
            } else {
                top.min(bounds.top())
            }
        } else {
            bounds.top() + self.state.0.borrow().heights.prefix(visible_range.start) - scroll_y
        };
        let gap = if visible_range.is_empty() {
            bounds.size.height
        } else {
            (row_y - bounds.top()).min(bounds.size.height)
        };
        let older_loading = self
            .loading_earlier
            .as_ref()
            .filter(|_| loading_boundary.is_some() && gap > px(0.))
            .map(|loading| {
                let mut label = loading(gap);
                label.prepaint_as_root(
                    bounds.origin,
                    gpui::size(bounds.size.width.into(), gap.into()),
                    window,
                    cx,
                );
                label
            });
        let history_top = if visible_range.is_empty() {
            let state = self.state.0.borrow();
            (boundary < state.heights.len()).then(|| state.logical_scroll_top())
        } else {
            Some(ListOffset {
                item_ix: visible_range.start,
                offset_in_item: bounds.top() - row_y,
            })
        };
        let request_history = loading_boundary.is_some() && visible_range.start <= boundary + 2;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let _timing = self
                .observer
                .measure(ListOperation::Prepaint, visible_range.len());
            for index in visible_range {
                let mut row = frame_rows
                    .remove(&index)
                    .expect("visible transcript rows must be laid out");
                if let Some(geometry) = &mut geometry {
                    geometry.push((row_y, row.height));
                }
                let origin = point(bounds.left(), row_y);
                row.element.prepaint_at(origin, window, cx);
                row_y += row.height;
                rows.push(row.element);
            }
        });
        let hitbox = if self.state.is_history_tail() {
            window.insert_hitbox(bounds, HitboxBehavior::BlockMouse)
        } else {
            hitbox
        };

        if (viewport_scrolled || following_tail != following_before_layout)
            && let Some(handler) = handler
        {
            handler.borrow_mut()(following_tail, window, cx);
        }
        if request_history {
            let handler = self.state.0.borrow().history_handler.clone();
            if let Some(handler) = handler {
                handler.borrow_mut()(window, cx);
            }
        }

        TranscriptPrepaintState {
            geometry,
            prepaint_started,
            older_loading,
            hitbox,
            rows,
            history_top,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.state.0.borrow_mut().painted_history_top = prepaint.history_top;
        let current_view = window.current_view();
        let hitbox_id = prepaint.hitbox.id;
        let state = self.state.clone();
        let observer = self.observer.clone();
        let line_height = self.state.0.borrow().unit() * 20.0;
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox_id.should_handle_scroll(window) {
                return;
            }
            observer.did_scroll(event.touch_phase);
            let delta = event.delta.pixel_delta(line_height).y;
            if event.source == ScrollSource::Touch {
                // GPUI emits touch momentum from its frame callback. Invalidate
                // within that frame; layout still consumes the batched deltas.
                if state.0.borrow_mut().accumulate_scroll(delta) {
                    cx.notify(current_view);
                }
            } else {
                state.scroll_by(-delta, window, current_view);
            }
        });

        if self.state.is_history_tail() {
            let shield = prepaint.hitbox.id;
            window.on_mouse_event(move |_: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && shield.is_hovered(window) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            });
            prepaint.paint_rows(bounds, window, cx, &self.observer, self.layout_started);
            return;
        }
        let focus_state = self.state.clone();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || !hitbox_id.is_hovered(window) {
                return;
            }
            if event.button != MouseButton::Left {
                window.prevent_default();
                return;
            }
            let focus = window.focused(cx);
            let mut state = focus_state.0.borrow_mut();
            state.selection_press = Some(event.position);
            state.selection_moved = false;
            drop(state);
            restore_selection_focus(focus, window, cx);
        });
        let focus_state = self.state.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            let mut state = focus_state.0.borrow_mut();
            let Some(press) = state.selection_press else {
                return;
            };
            state.selection_moved |= (event.position.x - press.x).abs() > px(2.)
                || (event.position.y - press.y).abs() > px(2.);
            let jitter = !state.selection_moved;
            drop(state);
            if jitter {
                cx.stop_propagation();
            }
        });
        let focus_state = self.state.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, _| {
            if phase == DispatchPhase::Capture
                && event.button == MouseButton::Left
                && focus_state.0.borrow().selection_press.is_some()
            {
                focus_state.0.borrow_mut().selection_press = None;
            }
        });

        let selection_state = self.state.clone();
        let selection_key = self.selection_key.clone();
        let selection_hitbox_id = prepaint.hitbox.id;
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            let mut state = selection_state.0.borrow_mut();
            let had_selection = state.selection_anchor.is_some();
            let inside = selection_hitbox_id.is_hovered(window);
            let text_click = inside && !window.default_prevented();
            if window.default_prevented() {
                return;
            }
            state.selection_drag_active = text_click;
            state.selection_anchor_candidate = inside
                .then(|| state.row_at_viewport_y(event.position.y - bounds.top()))
                .flatten()
                .map(|row| selection_key(row));
            state.selection_anchor = None;
            state.selection_cursor = None;
            state.selection_text = None;
            state.selection_drag_position = inside.then_some(event.position);
            if had_selection || text_click {
                cx.notify(current_view);
            }
            if inside {
                window.prevent_default();
            }
        });

        let selection_state = self.state.clone();
        let selection_key = self.selection_key.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if !selection_state.0.borrow().selection_drag_active
                || event.pressed_button != Some(MouseButton::Left)
            {
                selection_state.0.borrow_mut().set_selection_scroll(None);
                return;
            }
            let (selection_drag_confirmed, selection_changed) = {
                let mut state = selection_state.0.borrow_mut();
                state.selection_drag_position = Some(event.position);
                let cursor = state
                    .row_at_viewport_y(event.position.y - bounds.top())
                    .map(|row| selection_key(row));
                let previous = state.selection_cursor;
                let confirmed = state.confirm_selection_drag(
                    gpui_base::TextSelection::has_selection(window, cx),
                    cursor,
                );
                (confirmed, previous != state.selection_cursor)
            };
            if selection_changed {
                cx.notify(current_view);
            }
            let delta = (selection_drag_confirmed
                && event.pressed_button == Some(MouseButton::Left))
            .then(|| gpui_base::AutoScroll::compute_delta(event.position.y, bounds))
            .flatten();
            if let Some(token) = selection_state.0.borrow_mut().set_selection_scroll(delta) {
                request_scroll_frame(window, current_view, selection_state.clone(), token);
            }
        });

        let selection_state = self.state.clone();
        let selection_text = self.selection_text.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let range = {
                let mut state = selection_state.0.borrow_mut();
                state.selection_drag_active = false;
                state.selection_anchor_candidate = None;
                state.selection_drag_position = None;
                state.set_selection_scroll(None);
                state.selection_range()
            };
            if let Some(range) = range {
                let text = selection_text(range);
                gpui_base::TextSelection::clear(window, cx);
                selection_state.0.borrow_mut().selection_text = Some(text);
                cx.notify(current_view);
            }
        });

        prepaint.paint_rows(bounds, window, cx, &self.observer, self.layout_started);

        if let Some(token) = self.state.0.borrow_mut().continue_selection_scroll() {
            request_scroll_frame(window, current_view, self.state.clone(), token);
        }
    }
}

fn restore_selection_focus(focus: Option<gpui::FocusHandle>, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        window.defer(cx, move |window, cx| {
            if let Some(focus) = focus {
                focus.focus(window, cx);
            } else {
                window.blur(cx);
            }
        });
    });
}

fn request_scroll_frame(window: &Window, view: EntityId, state: TranscriptListState, token: u64) {
    window.on_next_frame(move |_, cx| {
        if state.0.borrow_mut().should_notify(token) {
            cx.notify(view);
        }
    });
}

#[cfg(test)]
#[path = "list/tests.rs"]
mod tests;
