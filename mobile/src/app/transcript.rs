use std::{ops::Range, sync::Arc};

use farcaster_chat_ui::list::TranscriptListState;
use farcaster_conversation::TranscriptItem;
use farcaster_reviews::artifact::is_groupable_activity;
use gpui::{Pixels, px};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(crate) enum Disclosure {
    Item(usize),
    Activity(usize),
}

impl Disclosure {
    pub(super) fn index(self) -> usize {
        match self {
            Self::Item(index) | Self::Activity(index) => index,
        }
    }
}

#[derive(Default)]
pub(super) struct TranscriptRows(pub(super) Arc<Vec<Range<usize>>>);

impl TranscriptRows {
    pub(super) fn reset(
        &mut self,
        items: &[Arc<TranscriptItem>],
        first: usize,
        list: &TranscriptListState,
    ) {
        let rows = Arc::make_mut(&mut self.0);
        rows.clear();
        rows.extend(activity_rows(first, items));
        list.reset();
        list.set_bottom_alignment();
        list.set_loading_boundary((first > 0).then_some(0));
        list.splice_with_size_hints(0..0, rows.iter().map(|range| estimate(items, first, range)));
        list.scroll_to_end();
    }

    pub(super) fn update_tail(
        &mut self,
        items: &[Arc<TranscriptItem>],
        first: usize,
        changed: usize,
        list: &TranscriptListState,
    ) {
        let rows = Arc::make_mut(&mut self.0);
        let old_len = rows.len();
        let mut keep = rows.partition_point(|range| range.end <= changed);
        let mut start = rows.get(keep).map_or(changed, |range| range.start);
        if keep > 0
            && start > first
            && items
                .get(start - first)
                .is_some_and(|item| is_groupable_activity(item))
            && is_groupable_activity(&items[start - first - 1])
        {
            keep -= 1;
            start = rows[keep].start;
        }
        rows.truncate(keep);
        rows.extend(activity_rows(start, &items[start - first..]));
        let common = old_len.min(rows.len());
        if keep < common {
            list.remeasure_items(keep..common);
        }
        if old_len != rows.len() {
            list.splice_with_size_hints(
                common..old_len,
                rows[common..]
                    .iter()
                    .map(|range| estimate(items, first, range)),
            );
        }
    }

    /// Return the new start of a group that spans the page boundary.
    pub(super) fn prepend(
        &mut self,
        items: &[Arc<TranscriptItem>],
        first: usize,
        previous_first: usize,
        list: &TranscriptListState,
    ) -> Option<usize> {
        let rows = Arc::make_mut(&mut self.0);
        let boundary = previous_first - first;
        let joins = rows.first().is_some()
            && is_groupable_activity(&items[boundary - 1])
            && is_groupable_activity(&items[boundary]);
        let replaced = usize::from(joins);
        let prefix_end = if joins { rows[0].end - first } else { boundary };
        let prefix: Vec<_> = activity_rows(first, &items[..prefix_end]).collect();
        let joined_start = joins.then(|| prefix.last().expect("joined group").start);
        let anchor = list.logical_scroll_top();
        list.set_loading_boundary((first > 0).then_some(0));
        list.splice_with_size_hints(
            0..replaced,
            prefix.iter().map(|range| estimate(items, first, range)),
        );
        if joins && anchor.item_ix == 0 && !list.is_following_tail() {
            list.restore_scroll(gpui::ListOffset {
                item_ix: prefix.len() - 1,
                ..anchor
            });
        }
        rows.splice(0..replaced, prefix);
        joined_start
    }

    pub(super) fn row_for(&self, index: usize) -> Option<usize> {
        let row = self.0.partition_point(|range| range.end <= index);
        self.0
            .get(row)
            .filter(|range| range.contains(&index))
            .map(|_| row)
    }
}

fn estimate(items: &[Arc<TranscriptItem>], first: usize, range: &Range<usize>) -> Pixels {
    use farcaster_conversation::TranscriptKind;
    let item = &items[range.start - first];
    if range.len() > 1 || matches!(item.kind, TranscriptKind::Tool | TranscriptKind::Thinking) {
        px(46.0)
    } else {
        let lines = item
            .text
            .lines()
            .map(|line| line.len().max(1).div_ceil(50))
            .sum::<usize>();
        px(24.0 + 24.0 * lines.max(1) as f32)
    }
}

fn activity_rows(
    first: usize,
    items: &[Arc<TranscriptItem>],
) -> impl Iterator<Item = Range<usize>> {
    let mut items = items.iter().enumerate().peekable();
    std::iter::from_fn(move || {
        let (index, item) = items.next()?;
        let mut end = index + 1;
        if is_groupable_activity(item) {
            while items
                .next_if(|(_, item)| is_groupable_activity(item))
                .is_some()
            {
                end += 1;
            }
        }
        Some(first + index..first + end)
    })
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;
