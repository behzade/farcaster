use std::{collections::HashSet, path::PathBuf};

use gpui::component::input::{InputEvent, TextareaState};
use gpui::{
    App, AppContext, Context, Entity, FollowMode, ListAlignment, ListState, Subscription, Window,
    px,
};

use crate::demo::{SessionKind, SessionStore};
use crate::views::theme::{MobileTheme, find_theme};

mod checkpoint;
mod shell;
mod stream;

use checkpoint::Checkpoint;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Overlay {
    None,
    Drawer,
    ThemeSheet,
}

pub(crate) struct SessionScreen {
    store: SessionStore,
    theme: &'static MobileTheme,
    rows: ListState,
    composer: Entity<TextareaState>,
    composer_focused: bool,
    expanded: HashSet<usize>,
    overlay: Overlay,
    checkpoint_path: Option<PathBuf>,
    playing: bool,
    stream_generation: u64,
    #[cfg(target_os = "android")]
    android_insets: Option<gpui::Edges<i32>>,
    _draft_subscription: Subscription,
}

impl SessionScreen {
    pub(crate) fn new(
        checkpoint_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let checkpoint = Checkpoint::load(checkpoint_path.as_deref());

        let theme = find_theme(&checkpoint.theme);
        theme.install(cx);

        let initial_session =
            (!checkpoint.session_id.is_empty()).then_some(checkpoint.session_id.as_str());
        let store = SessionStore::new(checkpoint.cursor, initial_session);
        let initial_len = store.active_session().conversation.items.len();

        let rows = ListState::new(initial_len, ListAlignment::Bottom, px(400.));
        rows.set_follow_mode(FollowMode::Tail);

        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 5)
                .placeholder("Message Farcaster…")
                .default_value(checkpoint.draft)
        });
        let _draft_subscription = cx.subscribe(&composer, |this, _, event, cx| match event {
            InputEvent::Change => {
                this.save(cx);
                cx.notify();
            }
            InputEvent::Focus => {
                this.composer_focused = true;
                cx.notify();
            }
            InputEvent::Blur => {
                this.composer_focused = false;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {}
        });

        let mut screen = Self {
            store,
            theme,
            rows,
            composer,
            composer_focused: false,
            expanded: HashSet::new(),
            overlay: Overlay::None,
            checkpoint_path,
            playing: false,
            stream_generation: 0,
            #[cfg(target_os = "android")]
            android_insets: None,
            _draft_subscription,
        };

        if screen.store.active_session().kind == SessionKind::Replay
            && screen.store.replay_cursor() > 0
            && !screen.store.active_session().replay_finished()
        {
            screen.start_streaming(cx);
        }
        screen
    }

    #[cfg(target_os = "android")]
    pub(crate) fn set_android_insets(&mut self, insets: gpui::Edges<i32>, cx: &mut Context<Self>) {
        if self.android_insets != Some(insets) {
            self.android_insets = Some(insets);
            cx.notify();
        }
    }

    pub(crate) fn dismiss_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.blur(cx);
        self.composer_focused = false;
        #[cfg(target_os = "android")]
        crate::platform::android::hide_keyboard();
    }

    pub(crate) fn close_overlays(&mut self, cx: &mut Context<Self>) {
        if self.overlay != Overlay::None {
            self.overlay = Overlay::None;
            cx.notify();
        }
    }

    pub(crate) fn open_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_keyboard(window, cx);
        self.overlay = Overlay::Drawer;
        cx.notify();
    }

    pub(crate) fn open_theme_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_keyboard(window, cx);
        self.overlay = Overlay::ThemeSheet;
        cx.notify();
    }

    pub(crate) fn select_theme(&mut self, theme: &'static MobileTheme, cx: &mut Context<Self>) {
        self.theme = theme;
        theme.install(cx);
        self.rows.remeasure();
        self.save(cx);
        cx.notify();
    }

    pub(crate) fn select_session(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_keyboard(window, cx);
        self.overlay = Overlay::None;
        if self.store.select(index) {
            self.stop_loop();
            self.expanded.clear();
            let count = self.store.active_session().conversation.items.len();
            self.rows.reset(count);
            self.rows.set_follow_mode(FollowMode::Tail);
            if self.store.active_session().is_streaming() {
                self.start_streaming(cx);
            }
            self.save(cx);
        }
        cx.notify();
    }

    pub(crate) fn new_local_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_keyboard(window, cx);
        self.overlay = Overlay::None;
        self.stop_loop();
        self.expanded.clear();
        self.store.create_local_session();
        self.rows.reset(0);
        self.rows.set_follow_mode(FollowMode::Tail);
        self.save(cx);
        cx.notify();
    }

    pub(crate) fn toggle_disclosure(&mut self, index: usize, cx: &mut Context<Self>) {
        self.rows.pause_following_tail();
        if !self.expanded.remove(&index) {
            self.expanded.insert(index);
        }
        if index < self.rows.item_count() {
            self.rows.remeasure_items(index..index + 1);
        }
        cx.notify();
    }

    pub(crate) fn send_prompt(
        &mut self,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let trimmed = prompt.trim();
        if trimmed.is_empty() {
            return;
        }
        let old_count = self.rows.item_count();
        let changed = self.store.active_session_mut().submit_user_message(trimmed);
        self.sync_rows(old_count, changed);
        self.composer.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.rows.set_follow_mode(FollowMode::Tail);
        self.rows.scroll_to_end();
        self.start_streaming(cx);
        self.save(cx);
        cx.notify();
    }

    pub(crate) fn send_from_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }
        self.send_prompt(text, window, cx);
    }

    pub(crate) fn clear_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.save(cx);
        cx.notify();
    }

    fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.rows.set_follow_mode(FollowMode::Tail);
        self.rows.scroll_to_end();
        cx.notify();
    }

    fn save(&self, cx: &App) {
        let Some(path) = &self.checkpoint_path else {
            return;
        };
        let checkpoint = Checkpoint {
            cursor: self.store.replay_cursor(),
            draft: self.composer.read(cx).value().to_string(),
            theme: self.theme.name.clone(),
            session_id: self.store.active_session().id.clone(),
        };
        checkpoint.save(path);
    }
}
