use std::time::Duration;

use gpui::{Context, FollowMode};

use super::SessionScreen;
use crate::demo::SessionKind;

const STEP: Duration = Duration::from_millis(90);

impl SessionScreen {
    pub(crate) fn toggle_replay(&mut self, cx: &mut Context<Self>) {
        if self.playing {
            self.stop_streaming(cx);
            return;
        }
        let session = self.store.active_session_mut();
        if session.kind == SessionKind::Replay && session.replay_finished() {
            session.restart_replay();
            let count = session.conversation.items.len();
            self.rows.reset(count);
        }
        self.rows.set_follow_mode(FollowMode::Tail);
        self.rows.scroll_to_end();
        self.start_streaming(cx);
    }

    pub(crate) fn stop_streaming(&mut self, cx: &mut Context<Self>) {
        self.stop_loop();
        let old_count = self.rows.item_count();
        let changed = self.store.active_session_mut().stop_stream();
        self.sync_rows(old_count, changed);
        self.save(cx);
        cx.notify();
    }

    pub(super) fn stop_loop(&mut self) {
        self.playing = false;
        self.stream_generation = self.stream_generation.wrapping_add(1);
    }

    pub(super) fn start_streaming(&mut self, cx: &mut Context<Self>) {
        if !self.store.active_session().has_pending_stream() {
            return;
        }
        self.stream_generation = self.stream_generation.wrapping_add(1);
        let generation = self.stream_generation;
        self.playing = true;
        self.save(cx);
        cx.notify();
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(STEP).await;
                let Ok(keep_going) = weak.update(cx, |screen, cx| {
                    if !screen.playing || screen.stream_generation != generation {
                        return false;
                    }
                    screen.advance(cx)
                }) else {
                    break;
                };
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn advance(&mut self, cx: &mut Context<Self>) -> bool {
        let old_count = self.rows.item_count();
        let (changed, more) = self.store.active_session_mut().advance_stream();
        self.sync_rows(old_count, changed);
        self.playing = more;
        if !self.playing || self.store.replay_cursor().is_multiple_of(6) {
            self.save(cx);
        }
        cx.notify();
        self.playing
    }

    pub(super) fn sync_rows(&mut self, old_count: usize, changed: Option<usize>) {
        let new_count = self.store.active_session().conversation.items.len();
        if old_count != new_count {
            let shared_count = old_count.min(new_count);
            let start = changed.unwrap_or(shared_count).min(shared_count);
            self.rows.splice(start..old_count, new_count - start);
        } else if let Some(start) = changed.filter(|&start| start < new_count) {
            self.rows.remeasure_items(start..new_count);
        }
    }
}
