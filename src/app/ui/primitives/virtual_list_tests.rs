use std::cell::Cell;

use super::*;
use gpui::{Context, Render, Window, point};

#[derive(Default)]
struct ListView {
    list: VirtualList<(), usize>,
    built: Rc<Cell<usize>>,
    prepared: usize,
}

impl Render for ListView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rows = self.list.prepare((), |_| {
            self.prepared += 1;
            ((0..1000).collect(), ())
        });
        let built = self.built.clone();
        div().w_full().h(px(320.)).child(rows.render(move |&i| {
            built.set(built.get() + 1);
            div()
                .h(if i % 2 == 0 { px(40.) } else { px(70.) })
                .debug_selector(move || format!("row-{i}"))
        }))
    }
}

#[gpui::test]
fn scrolling_builds_only_nearby_rows_and_reuses_preparation(cx: &mut gpui::TestAppContext) {
    cx.update(gpui_component::init);
    let (view, cx) = cx.add_window_view(|_, _| ListView::default());
    let draw = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            let built = view.read(cx).built.replace(0);
            assert!((1..80).contains(&built), "built {built} rows");
        });
    };
    let scroll = |cx: &mut gpui::VisualTestContext, dy| {
        cx.simulate_event(gpui::ScrollEvent {
            source: gpui::ScrollSource::Pointer,
            position: point(px(30.), px(40.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(dy))),
            ..Default::default()
        });
        draw(cx);
    };
    draw(cx);
    scroll(cx, -25_000.);
    let top = cx.update(|_, cx| {
        let list = &view.read(cx).list;
        list.prepare((), |_| unreachable!())
            .scroll
            .logical_scroll_top()
    });
    assert!((250..700).contains(&top.item_ix), "{top:?}");
    cx.simulate_resize(gpui::size(px(660.), px(440.)));
    draw(cx);
    scroll(cx, -100_000.);
    assert!(cx.debug_bounds("row-999").is_some());
    cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.prepared, 1);
            view.list.invalidate();
            cx.notify();
        })
    });
    draw(cx);
    assert!(cx.debug_bounds("row-999").is_some());
    assert_eq!(cx.update(|_, cx| view.read(cx).prepared), 2);
}
