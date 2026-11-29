use super::*;

#[test]
fn replays_recorded_chunks_and_reconstructs_an_interrupted_turn() {
    let mut replay = Replay::new(0).unwrap();
    let history_len = replay.conversation.items.len();
    assert_eq!(history_len, 48);
    for _ in 0..4 {
        replay.advance();
    }
    assert_eq!(
        replay.conversation.items[history_len].complete_text(),
        "LIVE"
    );

    let mut resumed = Replay::new(replay.cursor).unwrap();
    resumed.advance();
    assert_eq!(
        resumed.conversation.items[history_len].complete_text(),
        "LIVE_OK"
    );

    while !resumed.finished() {
        resumed.advance();
    }
    assert_eq!(resumed.conversation.items.len(), history_len + 3);
    assert!(
        resumed.conversation.items[history_len + 2]
            .text
            .contains("```rust")
    );
    assert!(resumed.conversation.settled);
    let restored = Replay::new(usize::MAX).unwrap();
    assert_eq!(restored.cursor, resumed.cursor);
    assert!(
        restored
            .conversation
            .items
            .iter()
            .eq(resumed.conversation.items.iter())
    );
}
