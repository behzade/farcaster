use std::{ops::RangeInclusive, sync::Arc, time::Instant};

use farcaster_chat_ui::list::{self, ListObserver, ListOperation};
use gpui::{AnyElement, App, Pixels, TouchPhase, Window};

use crate::app::infrastructure::performance::{
    self, OperationKind, OperationTiming, SwitchPaintStage, SwitchPaintTrace,
};
use crate::app::ui::theme::theme;

pub(crate) use list::{TRANSCRIPT_SELECTION_KEY_CONTEXT, TranscriptListState};
pub(super) type TranscriptList = list::TranscriptList<DesktopObserver>;

#[derive(Clone)]
pub(super) struct DesktopObserver(Option<(Arc<SwitchPaintTrace>, bool)>);

impl ListObserver for DesktopObserver {
    type Timer = OperationTiming;

    fn measure(&self, operation: ListOperation, rows: usize) -> OperationTiming {
        let kind = match operation {
            ListOperation::Layout => OperationKind::TranscriptLayout,
            ListOperation::Prepaint => OperationKind::TranscriptPrepaint,
            ListOperation::Paint => OperationKind::TranscriptPaint,
        };
        OperationTiming::new(kind, rows)
    }

    fn track_first_paint(&self) -> bool {
        self.0.is_some()
    }

    #[cfg(test)]
    fn track_geometry(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(trace, _)| trace.recording_geometry())
    }

    fn will_paint(&self, layout: Instant, prepaint: Instant) {
        if let Some((trace, _)) = &self.0 {
            trace.mark_at(SwitchPaintStage::ListLayout, layout);
            trace.mark_at(SwitchPaintStage::Prepaint, prepaint);
            trace.mark(SwitchPaintStage::Paint);
        }
    }

    fn did_paint(&self, rows: usize, _geometry: Option<Vec<(Pixels, Pixels)>>) {
        if let Some((trace, before_ack)) = &self.0 {
            trace.painted(*before_ack, rows);
            #[cfg(test)]
            if let Some(bounds) = _geometry {
                trace.record_frame(bounds);
            }
        }
    }

    fn did_scroll(&self, phase: TouchPhase) {
        performance::record_scroll_event(phase);
    }
}

pub(super) fn transcript_list_grouped(
    state: TranscriptListState,
    selection_key: impl Fn(usize) -> usize + 'static,
    selection_text: impl Fn(RangeInclusive<usize>) -> String + 'static,
    render_row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
    viewport: super::TranscriptViewport,
) -> TranscriptList {
    list::transcript_list_grouped(state, selection_key, selection_text, render_row)
        .with_layout(
            theme().size(1.0),
            theme().layout.transcript_overdraw,
            move |height| super::loading_earlier(viewport.column, height),
        )
        .observe(DesktopObserver(viewport.switch_trace))
}
