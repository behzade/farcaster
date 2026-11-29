use std::{
    cell::Cell,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use farcaster_chat_ui::list::{ListObserver, ListOperation};
use gpui::{Pixels, TouchPhase};

pub(crate) static ENABLED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Default)]
pub(super) struct ScrollTrace(Rc<TraceState>);

#[derive(Default)]
struct TraceState {
    last_scroll: Cell<Option<Instant>>,
    work: Cell<FrameWork>,
}

#[derive(Clone, Copy, Default)]
struct FrameWork {
    layout: Duration,
    rows_laid_out: usize,
    prepaint: Duration,
    paint: Duration,
}

impl ScrollTrace {
    fn active(&self) -> bool {
        ENABLED.load(Ordering::Relaxed)
            && self
                .0
                .last_scroll
                .get()
                .is_some_and(|last| last.elapsed() < Duration::from_millis(250))
    }
}

impl ListObserver for ScrollTrace {
    type Timer = Option<ScrollTimer>;

    fn measure(&self, operation: ListOperation, rows: usize) -> Self::Timer {
        self.active().then(|| ScrollTimer {
            trace: self.clone(),
            started: Instant::now(),
            operation,
            rows,
        })
    }

    fn track_first_paint(&self) -> bool {
        self.active()
    }

    fn did_paint(&self, visible_rows: usize, _: Option<Vec<(Pixels, Pixels)>>) {
        let work = self.0.work.take();
        log::info!(
            target: "farcaster_scroll",
            "transcript visible_rows={visible_rows} layout_rows={} layout_ms={:.2} prepaint_ms={:.2} paint_ms={:.2}",
            work.rows_laid_out,
            work.layout.as_secs_f64() * 1000.0,
            work.prepaint.as_secs_f64() * 1000.0,
            work.paint.as_secs_f64() * 1000.0,
        );
    }

    fn did_scroll(&self, _: TouchPhase) {
        if ENABLED.load(Ordering::Relaxed) {
            self.0.last_scroll.set(Some(Instant::now()));
        }
    }
}

pub(super) struct ScrollTimer {
    trace: ScrollTrace,
    started: Instant,
    operation: ListOperation,
    rows: usize,
}

impl Drop for ScrollTimer {
    fn drop(&mut self) {
        let elapsed = self.started.elapsed();
        let mut work = self.trace.0.work.get();
        match self.operation {
            ListOperation::Layout => {
                work.layout += elapsed;
                work.rows_laid_out += self.rows;
            }
            ListOperation::Prepaint => work.prepaint += elapsed,
            ListOperation::Paint => work.paint += elapsed,
        }
        self.trace.0.work.set(work);
    }
}
