use super::*;
use gpui::component as gpui_component;
use gpui::{
    AppContext as _, Context, ParentElement as _, Render, ScrollDelta, TestAppContext,
    VisualTestContext, canvas, div, size,
};

struct FixedHeightView {
    state: TranscriptListState,
    row_height: Pixels,
    rendered: Rc<RefCell<Vec<usize>>>,
}

impl Render for FixedHeightView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rendered = self.rendered.clone();
        let row_height = self.row_height;
        transcript_list_grouped(
            self.state.clone(),
            |index| index,
            |_| String::new(),
            move |index, _, _| {
                rendered.borrow_mut().push(index);
                div().h(row_height).w_full().into_any_element()
            },
        )
        .with_layout(px(1.), px(400.), |height| {
            earlier_history_gap(height).into_any_element()
        })
    }
}

fn state_with_rows(count: usize) -> TranscriptListState {
    let state = TranscriptListState::new();
    state.splice_with_size_hints(0..0, std::iter::repeat_n(px(24.0), count));
    state
}

fn draw_transcript(
    cx: &mut VisualTestContext,
    state: &TranscriptListState,
    row_height: Pixels,
    viewport_height: Pixels,
) -> Vec<usize> {
    let rendered = Rc::new(RefCell::new(Vec::new()));
    cx.draw(
        point(px(0.0), px(0.0)),
        size(px(100.0), viewport_height),
        |_, cx| {
            cx.new(|_| FixedHeightView {
                state: state.clone(),
                row_height,
                rendered: rendered.clone(),
            })
            .into_any_element()
        },
    );
    rendered.borrow().clone()
}

fn wheel(cx: &mut VisualTestContext, delta: Pixels) {
    cx.simulate_event(ScrollEvent {
        source: gpui::ScrollSource::Pointer,
        position: point(px(1.0), px(1.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), delta)),
        ..Default::default()
    });
}

#[test]
fn height_hints_locate_rows_across_append() {
    let state = TranscriptListState::new();
    state.splice_with_size_hints(0..0, [px(10.0), px(20.0)]);
    state.splice_with_size_hints(2..2, [px(30.0), px(40.0)]);

    let heights = &state.0.borrow().heights;
    assert_eq!(heights.row_at(px(15.0)), 1);
    assert_eq!(heights.row_at(px(65.0)), 3);
    assert_eq!(heights.total(), px(100.0));
}

#[test]
fn jump_to_end_supersedes_queued_wheel_input() {
    let state = state_with_rows(100);
    state.0.borrow_mut().viewport_height = px(100.0);
    state.scroll_to_end();

    assert!(state.queue_scroll(px(12.0)).is_some());
    state.scroll_to_end();

    let inner = state.0.borrow();
    assert_eq!(inner.pending_scroll, px(0.0));
    assert!(inner.following_tail);
    assert_eq!(inner.scroll_y, inner.maximum_scroll());
}

#[gpui::test]
fn wheel_events_coalesce_until_the_next_layout(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    state.scroll_to(ListOffset {
        item_ix: 10,
        offset_in_item: px(0.0),
    });
    draw_transcript(cx, &state, px(24.0), px(100.0));

    wheel(cx, px(12.0));
    wheel(cx, px(8.0));
    assert_eq!(state.0.borrow().pending_scroll, px(20.0));
    assert_eq!(state.logical_scroll_top().item_ix, 10);
    assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 1);

    draw_transcript(cx, &state, px(24.0), px(100.0));
    let offset = state.logical_scroll_top();
    assert_eq!(offset.item_ix, 9);
    assert_eq!(offset.offset_in_item, px(4.0));
    assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
}

#[gpui::test]
fn touch_momentum_does_not_schedule_a_second_frame(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    state.scroll_to(ListOffset {
        item_ix: 10,
        offset_in_item: px(0.0),
    });
    draw_transcript(cx, &state, px(24.0), px(100.0));

    cx.update(|window, cx| {
        window.on_next_frame(|window, cx| {
            for delta in [12.0, 8.0] {
                window.dispatch_event(
                    gpui::PlatformInput::Scroll(ScrollEvent {
                        source: gpui::ScrollSource::Touch,
                        position: point(px(1.0), px(1.0)),
                        delta: ScrollDelta::Pixels(point(px(0.0), px(delta))),
                        ..Default::default()
                    }),
                    cx,
                );
            }
        });
        assert_eq!(window.simulate_next_frame(cx), 1);
        assert_eq!(window.simulate_next_frame(cx), 0);
    });

    assert_eq!(state.0.borrow().pending_scroll, px(20.0));
    draw_transcript(cx, &state, px(24.0), px(100.0));
    let offset = state.logical_scroll_top();
    assert_eq!(offset.item_ix, 9);
    assert_eq!(offset.offset_in_item, px(4.0));
}

#[gpui::test]
fn web_link_opens_despite_pointer_jitter(cx: &mut TestAppContext) {
    check_transcript_link_gesture(cx, 1.0, true);
}

#[gpui::test]
fn dragging_link_selects_text_without_opening_browser(cx: &mut TestAppContext) {
    check_transcript_link_gesture(cx, 35.0, false);
}

fn check_transcript_link_gesture(cx: &mut TestAppContext, movement: f32, opens: bool) {
    struct LinkRow(
        TranscriptListState,
        gpui::Entity<gpui_component::text::TextViewState>,
    );

    impl Render for LinkRow {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let text = self.1.clone();
            div()
                .w(px(240.))
                .h(px(100.))
                .child(gpui_base::TextSelectionLayer)
                .child(transcript_list_grouped(
                    self.0.clone(),
                    |index| index,
                    |_| String::new(),
                    move |_, _, _| {
                        gpui_component::text::TextView::new(&text)
                            .selectable(true)
                            .into_any_element()
                    },
                ))
        }
    }

    cx.update(gpui_component::init);
    let (_, cx) = cx.add_window_view(|_, cx| {
        LinkRow(
            state_with_rows(1),
            cx.new(|cx| {
                gpui_component::text::TextViewState::markdown("[example](https://example.com)", cx)
            }),
        )
    });
    let start = point(px(10.), px(10.));
    let end = point(px(10. + movement), px(10.));
    cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
    cx.simulate_mouse_move(end, Some(MouseButton::Left), Default::default());
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
    assert_eq!(
        cx.opened_url(),
        opens.then(|| "https://example.com".to_owned())
    );
    cx.update(|window, cx| {
        assert_eq!(
            gpui_base::TextSelection::selected_text(window, cx).is_empty(),
            opens
        );
    });
}

#[gpui::test]
fn copy_resolves_highlight_within_a_message(cx: &mut TestAppContext) {
    struct TextRows(
        TranscriptListState,
        gpui::Entity<gpui_component::text::TextViewState>,
        gpui::FocusHandle,
    );

    impl Render for TextRows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let text = self.1.clone();
            div()
                .track_focus(&self.2)
                .w(px(240.))
                .h(px(100.))
                .child(gpui_base::TextSelectionLayer)
                .child(transcript_list_grouped(
                    self.0.clone(),
                    |index| index,
                    |_| "whole message".to_owned(),
                    move |_, _, _| {
                        gpui_component::text::TextView::new(&text)
                            .selectable(true)
                            .into_any_element()
                    },
                ))
        }
    }

    cx.update(gpui_component::init);
    let state = state_with_rows(1);
    let (_, cx) = cx.add_window_view(|window, cx| {
        let text =
            cx.new(|cx| gpui_component::text::TextViewState::markdown("select this text", cx));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        TextRows(state.clone(), text, focus)
    });
    let focus = cx.update(|window, cx| window.focused(cx).expect("transcript view has focus"));
    let start = point(px(10.), px(10.));
    let end = point(px(90.), px(10.));
    cx.simulate_mouse_down(start, MouseButton::Left, gpui::Modifiers::default());
    cx.update(|window, _| assert!(focus.is_focused(window)));
    cx.simulate_mouse_move(end, Some(MouseButton::Left), gpui::Modifiers::default());
    cx.update(|window, _| assert!(focus.is_focused(window)));
    cx.simulate_mouse_up(end, MouseButton::Left, gpui::Modifiers::default());
    let selected = cx.update(|window, cx| {
        assert!(focus.is_focused(window));
        assert_eq!(state.selected_text(), None, "not a whole-row selection");
        let selected = gpui_base::TextSelection::selected_text(window, cx);
        assert!(!selected.is_empty());
        assert_ne!(selected, "select this text");
        assert_eq!(
            state.copy_selection_text(window, cx),
            Some(selected.clone())
        );
        selected
    });

    cx.simulate_mouse_down(end, MouseButton::Right, gpui::Modifiers::default());
    cx.simulate_mouse_up(end, MouseButton::Right, gpui::Modifiers::default());
    cx.update(|window, cx| {
        assert!(focus.is_focused(window));
        assert_eq!(state.copy_selection_text(window, cx), Some(selected));
        gpui_base::TextSelection::clear(window, cx);
        assert_eq!(state.copy_selection_text(window, cx), None);
    });
    for click_count in [2, 3] {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: start,
            click_count,
            ..Default::default()
        });
        cx.simulate_mouse_up(start, MouseButton::Left, Default::default());
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(focus.is_focused(window));
            assert!(!gpui_base::TextSelection::selected_text(window, cx).is_empty());
        });
    }
}

#[gpui::test]
fn an_overlay_press_keeps_focus_on_the_overlay(cx: &mut TestAppContext) {
    struct Overlay {
        transcript: TranscriptListState,
        focus: gpui::FocusHandle,
    }

    impl Render for Overlay {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .relative()
                .w(px(240.))
                .h(px(100.))
                .child(transcript_list_grouped(
                    self.transcript.clone(),
                    |index| index,
                    |_| String::new(),
                    |_, _, _| div().h(px(24.)).into_any_element(),
                ))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .track_focus(&self.focus),
                )
        }
    }

    let (view, cx) = cx.add_window_view(|_, cx| Overlay {
        transcript: state_with_rows(1),
        focus: cx.focus_handle(),
    });
    cx.simulate_click(point(px(10.), px(10.)), Default::default());
    cx.update(|window, cx| assert!(view.read(cx).focus.is_focused(window)));
}

#[test]
fn confirmed_selection_drag_survives_a_virtualization_gap() {
    let state = TranscriptListState::new();
    let mut inner = state.0.borrow_mut();
    inner.selection_drag_active = true;
    inner.selection_anchor_candidate = Some(2);

    assert!(inner.confirm_selection_drag(true, Some(4)));
    assert!(inner.confirm_selection_drag(false, Some(8)));
    assert_eq!(inner.selection_anchor, Some(2));
    assert_eq!(inner.selection_cursor, Some(8));
    assert!(inner.selection_contains(6));
}

#[test]
fn cross_element_selection_marks_the_inclusive_logical_range() {
    let state = TranscriptListState::new();
    let mut inner = state.0.borrow_mut();
    inner.selection_anchor = Some(7);
    inner.selection_cursor = Some(3);

    assert!(!inner.selection_contains(2));
    assert!(inner.selection_contains(3));
    assert!(inner.selection_contains(5));
    assert!(inner.selection_contains(7));
    assert!(!inner.selection_contains(8));

    inner.selection_cursor = Some(7);
    assert!(!inner.selection_contains(7));
}

#[test]
fn reordered_rows_clear_affected_selection_but_appends_preserve_it() {
    let state = TranscriptListState::new();
    state.splice_with_size_hints(0..0, [px(20.0); 4]);
    {
        let mut inner = state.0.borrow_mut();
        inner.selection_anchor = Some(1);
        inner.selection_cursor = Some(2);
    }
    state.splice_with_size_hints(4..4, [px(20.0)]);
    assert!(state.selection_contains(1));
    state.splice_with_size_hints(1..4, [px(20.0); 3]);
    assert!(state.0.borrow().selection_range().is_none());
}

#[test]
fn selection_edge_scroll_repeats_until_stopped() {
    let state = state_with_rows(100);
    let mut inner = state.0.borrow_mut();
    inner.viewport_height = px(100.0);
    inner.scroll_y = px(240.0);

    let first = inner
        .set_selection_scroll(Some(px(12.0)))
        .expect("first edge drag schedules a frame");
    assert!(inner.should_notify(first));
    assert!(inner.begin_frame(size(px(100.), px(100.))).1);
    assert_eq!(inner.scroll_y, px(252.0));

    let second = inner
        .continue_selection_scroll()
        .expect("active edge drag schedules another frame");
    assert!(inner.should_notify(second));
    assert!(inner.begin_frame(size(px(100.), px(100.))).1);
    assert_eq!(inner.scroll_y, px(264.0));

    inner.set_selection_scroll(None);
    assert!(inner.continue_selection_scroll().is_none());
}

#[test]
fn selection_edge_scroll_stops_at_the_document_boundary() {
    let state = state_with_rows(10);
    let mut inner = state.0.borrow_mut();
    inner.viewport_height = px(100.0);
    inner.scroll_y = inner.maximum_scroll();

    let final_frame = inner
        .set_selection_scroll(Some(px(12.0)))
        .expect("the final downward frame resumes tail following");
    assert!(inner.should_notify(final_frame));
    inner.begin_frame(size(px(100.), px(100.)));
    inner.resume_tail_at_end();
    assert!(inner.continue_selection_scroll().is_none());
    assert_eq!(inner.pending_scroll, px(0.0));
}

#[gpui::test]
fn measurement_shrink_fills_the_viewport_in_one_layout(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = TranscriptListState::new();
    state.splice_with_size_hints(0..0, std::iter::repeat_n(px(100.0), 100));

    let rendered = draw_transcript(cx, &state, px(10.0), px(100.0));

    assert!(rendered.into_iter().max().unwrap_or_default() >= 9);
}

#[gpui::test]
fn history_tail_rechecks_measured_room_after_resize(cx: &mut TestAppContext) {
    type RowBounds = Rc<RefCell<BTreeMap<usize, Bounds<Pixels>>>>;
    struct HistoryView {
        state: TranscriptListState,
        rows: RowBounds,
        gap: Rc<RefCell<Option<Pixels>>>,
    }
    impl Render for HistoryView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.rows.borrow_mut().clear();
            self.gap.replace(None);
            let rows = self.rows.clone();
            let gap = self.gap.clone();
            transcript_list_grouped(
                self.state.clone(),
                |index| index,
                |_| String::new(),
                move |index, _, _| {
                    let rows = rows.clone();
                    canvas(
                        move |bounds, _, _| {
                            rows.borrow_mut().insert(index, bounds);
                        },
                        |_, _, _, _| {},
                    )
                    .h(px(40.))
                    .w_full()
                    .into_any_element()
                },
            )
            .with_layout(px(1.), px(400.), move |height| {
                gap.replace(Some(height));
                earlier_history_gap(height).into_any_element()
            })
        }
    }
    let state = TranscriptListState::new_history_tail(Some(2));
    state.splice_with_size_hints(0..0, std::iter::repeat_n(px(200.), 5));
    let rows = RowBounds::default();
    let gap = Rc::new(RefCell::new(None));
    let (_, cx) = cx.add_window_view(|_, _| HistoryView {
        state: state.clone(),
        rows: rows.clone(),
        gap: gap.clone(),
    });
    for height in [150., 120., 121.] {
        cx.simulate_resize(size(px(400.), px(height)));
        cx.update(|window, cx| window.draw(cx).clear(cx));
        assert_eq!(rows.borrow()[&4].bottom(), px(height));
        assert!(!rows.borrow().contains_key(&1));
        assert_eq!(*gap.borrow(), (height > 120.).then(|| px(height - 120.)));
    }
    wheel(cx, px(50.));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    assert!(!state.is_following_tail());
    assert!(gap.borrow().is_some_and(|gap| gap > px(1.)));
}

#[gpui::test]
fn scrolling_a_short_suffix_preserves_its_gap_at_handoff(cx: &mut TestAppContext) {
    for (delta, draw_before_handoff, expected_gap) in
        [(50., true, 170.), (50., false, 170.), (180., true, 240.)]
    {
        let cx = cx.add_empty_window();
        let page = TranscriptListState::new_history_tail(Some(2));
        page.splice_with_size_hints(0..0, [px(40.); 5]);
        draw_transcript(cx, &page, px(40.), px(240.));
        assert_eq!(
            page.painted_history_top()
                .expect("painted history position")
                .offset_in_item,
            px(-120.)
        );
        wheel(cx, px(delta));
        assert!(page.has_pending_scroll());
        if draw_before_handoff {
            draw_transcript(cx, &page, px(40.), px(240.));
        }

        let (top, following) = page
            .take_history_handoff_position()
            .expect("history handoff position");
        assert!(!following);
        assert!(!page.has_pending_scroll());
        assert_eq!(top.item_ix, 2);
        assert_eq!(top.offset_in_item, -px(expected_gap));

        let full = TranscriptListState::new();
        full.splice_with_size_hints(0..0, [px(65.); 30]);
        full.inherit_alignment(&page);
        let first_safe_row = 25 + top.item_ix;
        full.restore_scroll(ListOffset {
            item_ix: first_safe_row,
            ..top
        });
        for _ in 0..2 {
            draw_transcript(cx, &full, px(40.), px(240.));
            let painted = full
                .painted_history_top()
                .expect("painted full-history position");
            let safe_row_y =
                px((first_safe_row - painted.item_ix) as f32 * 40.) - painted.offset_in_item;
            assert_eq!(safe_row_y, px(expected_gap));
        }
    }
}

#[gpui::test]
fn tail_paints_only_the_last_row_when_it_fills_the_window(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    state.scroll_to_end();
    let rows = draw_transcript(cx, &state, px(480.), px(100.));
    assert_eq!(rows, vec![99]);
}

#[gpui::test]
fn measured_overdraw_is_cached_until_invalidated(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);

    let cold_rows = draw_transcript(cx, &state, px(24.0), px(100.0));
    let cached_rows = draw_transcript(cx, &state, px(24.0), px(100.0));
    assert!(cached_rows.len() < cold_rows.len());
    assert!(!cached_rows.contains(&8));

    state.remeasure_items(8..9);
    let invalidated_rows = draw_transcript(cx, &state, px(24.0), px(100.0));
    assert!(invalidated_rows.contains(&8));
}

#[gpui::test]
fn growing_viewport_clamps_before_selecting_rows(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    state.scroll_to(ListOffset {
        item_ix: 95,
        offset_in_item: px(0.0),
    });

    draw_transcript(cx, &state, px(24.0), px(100.0));
    let rendered = draw_transcript(cx, &state, px(24.0), px(1_000.0));

    let top = state.logical_scroll_top().item_ix;
    let first_rendered = rendered
        .into_iter()
        .min()
        .expect("the viewport should contain transcript rows");
    assert!(first_rendered <= top);
}

#[gpui::test]
fn remeasurement_clamps_an_anchor_to_the_new_row_height(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = TranscriptListState::new();
    state.splice_with_size_hints(
        0..0,
        std::iter::once(px(1_000.0)).chain(std::iter::repeat_n(px(20.0), 99)),
    );
    state.scroll_to(ListOffset {
        item_ix: 0,
        offset_in_item: px(500.0),
    });

    draw_transcript(cx, &state, px(20.0), px(100.0));

    let offset = state.logical_scroll_top();
    assert_eq!(offset.item_ix, 1);
    assert_eq!(offset.offset_in_item, px(0.0));
}

#[gpui::test]
fn reading_restore_measures_expanded_row_before_applying_offset(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    state.restore_scroll(ListOffset {
        item_ix: 12,
        offset_in_item: px(500.0),
    });
    state.scroll_to(state.logical_scroll_top());
    draw_transcript(cx, &state, px(1_000.0), px(100.0));
    let offset = state.logical_scroll_top();
    assert_eq!(offset.item_ix, 12);
    assert_eq!(offset.offset_in_item, px(500.0));
    assert!(!state.is_following_tail());
}

#[gpui::test]
fn expanded_rows_preserve_a_restored_reading_position(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    state.scroll_to(ListOffset {
        item_ix: 40,
        offset_in_item: px(9.0),
    });
    draw_transcript(cx, &state, px(24.0), px(100.0));

    let parked = TranscriptListState::new();
    state.move_layout_to(&parked);
    state.reset();
    parked.move_layout_to(&state);
    state.remeasure_items(32..65);
    draw_transcript(cx, &state, px(120.0), px(100.0));

    let top = state.logical_scroll_top();
    assert_eq!(top.item_ix, 40);
    assert_eq!(top.offset_in_item, px(9.0));
}

#[gpui::test]
fn earlier_history_is_requested_only_near_the_loaded_boundary(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    let requests = Rc::new(std::cell::Cell::new(0));
    let count = requests.clone();
    state.set_loading_boundary(Some(0));
    state.set_history_handler(move |_, _| count.set(count.get() + 1));
    state.scroll_to_end();
    draw_transcript(cx, &state, px(24.0), px(100.0));
    assert_eq!(requests.get(), 0);

    state.scroll_to_start();
    draw_transcript(cx, &state, px(24.0), px(100.0));
    assert_eq!(requests.get(), 1);

    state.set_loading_boundary(None);
    draw_transcript(cx, &state, px(24.0), px(100.0));
    assert_eq!(requests.get(), 1);
}

#[gpui::test]
fn downward_scroll_at_the_end_resumes_tail_following(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    state.scroll_to_end();
    draw_transcript(cx, &state, px(24.0), px(100.0));
    state.pause_following_tail();

    wheel(cx, px(-10.0));
    assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 1);
    draw_transcript(cx, &state, px(24.0), px(100.0));

    assert!(state.is_following_tail());
}

#[gpui::test]
fn keyboard_scroll_batches_repeats_and_preserves_tail_behavior(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    state.scroll_to_end();
    draw_transcript(cx, &state, px(24.0), px(100.0));
    let view = cx.update(|_, cx| cx.new(|_| ()));
    let end = state.0.borrow().scroll_y;
    assert_eq!(state.viewport_height(), px(100.0));

    cx.update(|window, _| {
        state.scroll_by(px(-24.0), window, view.entity_id());
        state.scroll_by(px(-24.0), window, view.entity_id());
    });
    assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 1);
    draw_transcript(cx, &state, px(24.0), px(100.0));
    assert_eq!(state.0.borrow().scroll_y, end - px(48.0));
    assert!(!state.is_following_tail());

    cx.update(|window, _| state.scroll_by(state.viewport_height(), window, view.entity_id()));
    cx.update(|window, cx| window.simulate_next_frame(cx));
    draw_transcript(cx, &state, px(24.0), px(100.0));
    assert_eq!(state.0.borrow().scroll_y, end);
    assert!(state.is_following_tail());
}

#[gpui::test]
fn tail_resume_uses_final_measured_heights(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = TranscriptListState::new();
    state.splice_with_size_hints(0..0, std::iter::repeat_n(px(20.0), 10));
    state.scroll_to_end();
    draw_transcript(cx, &state, px(20.0), px(100.0));
    state.pause_following_tail();

    assert!(state.queue_scroll(px(-10.0)).is_some());
    draw_transcript(cx, &state, px(100.0), px(100.0));

    assert!(!state.is_following_tail());
    let inner = state.0.borrow();
    assert!(inner.scroll_y < inner.maximum_scroll());
}

#[test]
fn splice_preserves_anchor_after_rows_before_it_change() {
    let state = TranscriptListState::new();
    state.splice_with_size_hints(0..0, [px(20.0), px(20.0), px(20.0)]);
    state.scroll_to(ListOffset {
        item_ix: 2,
        offset_in_item: px(5.0),
    });
    state.splice_with_size_hints(0..1, [px(10.0), px(10.0)]);

    let offset = state.logical_scroll_top();
    assert_eq!(offset.item_ix, 3);
    assert_eq!(offset.offset_in_item, px(5.0));
}

#[gpui::test]
fn boundary_jumps_discard_queued_scroll_and_control_tail_following(cx: &mut TestAppContext) {
    let cx = cx.add_empty_window();
    let state = state_with_rows(100);
    state.scroll_to_end();
    draw_transcript(cx, &state, px(24.0), px(100.0));
    assert!(state.queue_scroll(px(24.0)).is_some());
    state.scroll_to_start();
    draw_transcript(cx, &state, px(24.0), px(100.0));
    assert_eq!(state.logical_scroll_top().item_ix, 0);
    assert_eq!(state.logical_scroll_top().offset_in_item, px(0.0));
    assert!(!state.is_following_tail());
    assert!(state.queue_scroll(px(-24.0)).is_some());
    state.scroll_to_end();
    draw_transcript(cx, &state, px(24.0), px(100.0));
    assert!(state.is_following_tail());
    assert_eq!(state.0.borrow().scroll_y, state.0.borrow().maximum_scroll());

    let empty = TranscriptListState::new();
    empty.scroll_to_start();
    empty.scroll_to_end();
    assert_eq!(empty.0.borrow().scroll_y, px(0.0));
}
