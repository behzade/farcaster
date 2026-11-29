use gpui::{Pixels, ScrollEvent, ScrollSource, TouchPhase, px};

type RowId = [u8; 16];

#[derive(Clone, Copy, Default)]
pub(super) struct RowSwipe(Option<(RowId, Pixels)>);

impl RowSwipe {
    pub(super) fn offset(self, id: RowId) -> Pixels {
        self.0
            .filter(|(active, _)| *active == id)
            .map_or(px(0.), |(_, offset)| offset)
    }

    /// Returns whether a handled swipe has reached the dismiss threshold.
    pub(super) fn update(&mut self, id: RowId, event: &ScrollEvent) -> Option<bool> {
        if event.source != ScrollSource::Touch {
            return None;
        }
        let delta = event.delta.pixel_delta(px(1.));
        match event.touch_phase {
            TouchPhase::Started if delta.x.abs() > delta.y.abs() => {
                self.0 = Some((id, delta.x));
            }
            TouchPhase::Moved
                if let Some((active, offset)) = &mut self.0
                    && *active == id =>
            {
                *offset += delta.x;
            }
            TouchPhase::Ended | TouchPhase::Cancelled
                if self.0.is_some_and(|(active, _)| active == id) =>
            {
                let (_, offset) = self.0.take()?;
                return Some(
                    event.touch_phase == TouchPhase::Ended && (offset + delta.x).abs() >= px(96.),
                );
            }
            _ => return None,
        }
        Some(false)
    }
}

#[cfg(test)]
#[path = "row_swipe_tests.rs"]
mod tests;
