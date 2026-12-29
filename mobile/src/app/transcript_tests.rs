use super::*;

use farcaster_conversation::{ConversationState, TranscriptKind};

fn item(kind: TranscriptKind, failed: bool) -> Arc<TranscriptItem> {
    let mut state = ConversationState::default();
    state.push_extension_notice("fixture".to_owned());
    let mut item = state.items[0].clone();
    let body = Arc::make_mut(&mut item);
    body.kind = kind;
    body.is_error = failed;
    item
}

#[test]
fn activity_group_extends_live_and_merges_across_history_pages() {
    let list = TranscriptListState::new();
    let mut rows = TranscriptRows::default();
    let tool = item(TranscriptKind::Tool, false);
    let failed_tool = item(TranscriptKind::Tool, true);
    let thinking = item(TranscriptKind::Thinking, false);
    let message = item(TranscriptKind::Assistant, false);
    let mut items = vec![failed_tool, thinking.clone()];
    rows.reset(&items, 82, &list);
    assert_eq!(rows.0.len(), 1);
    assert_eq!(rows.0[0], 82..84);
    items.extend([tool.clone(), message]);
    rows.update_tail(&items, 82, 84, &list);
    assert_eq!(rows.0.as_slice(), &[82..85, 85..86]);
    assert_eq!(list.item_count(), 2);

    items.splice(0..0, [item(TranscriptKind::User, false), tool, thinking]);
    assert_eq!(rows.prepend(&items, 79, 82, &list), Some(80));
    assert_eq!(rows.0.as_slice(), &[79..80, 80..85, 85..86]);
    assert_eq!(rows.row_for(82), Some(1));
    assert_eq!(list.item_count(), 3);

    items.truncate(3);
    rows.update_tail(&items, 79, 82, &list);
    assert_eq!(rows.0.as_slice(), &[79..80, 80..82]);
    assert_eq!(list.item_count(), 2);
}
