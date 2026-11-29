use gpui::{ScrollDelta, point};

use super::*;

fn pan(phase: TouchPhase, x: f32, y: f32) -> ScrollEvent {
    ScrollEvent {
        delta: ScrollDelta::Pixels(point(px(x), px(y))),
        touch_phase: phase,
        source: ScrollSource::Touch,
        ..Default::default()
    }
}

#[test]
fn horizontal_swipe_dismisses_only_its_own_row() {
    let mut swipe = RowSwipe::default();
    let id = [1; 16];
    let other = [2; 16];
    assert_eq!(
        swipe.update(id, &pan(TouchPhase::Started, -20., 0.)),
        Some(false)
    );
    assert_eq!(
        swipe.update(other, &pan(TouchPhase::Moved, -100., 0.)),
        None
    );
    assert_eq!(swipe.offset(id), px(-20.));
    assert_eq!(
        swipe.update(id, &pan(TouchPhase::Moved, -80., 0.)),
        Some(false)
    );
    assert_eq!(
        swipe.update(id, &pan(TouchPhase::Ended, 0., 0.)),
        Some(true)
    );
    assert_eq!(swipe.offset(id), px(0.));
}

#[test]
fn vertical_scroll_and_cancel_do_not_dismiss_a_row() {
    let mut swipe = RowSwipe::default();
    let id = [3; 16];
    assert_eq!(swipe.update(id, &pan(TouchPhase::Started, 5., 20.)), None);
    assert_eq!(swipe.update(id, &pan(TouchPhase::Moved, 0., 150.)), None);
    assert_eq!(
        swipe.update(id, &pan(TouchPhase::Started, 110., 0.)),
        Some(false)
    );
    assert_eq!(
        swipe.update(id, &pan(TouchPhase::Cancelled, 0., 0.)),
        Some(false)
    );
    assert_eq!(swipe.offset(id), px(0.));
}
