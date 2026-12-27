use std::sync::Arc;

use gpui::Context;

use super::{TranscriptRowUpdate, refresh_presentation_rows, update_presentation_rows};
use crate::app::FarcasterApp;
use crate::conversation::TranscriptItem;
use crate::utility::persistent_vec::PersistentVec;

impl FarcasterApp {
    pub(in crate::app) fn awaiting_history_rows(&self, cx: &gpui::App) -> bool {
        self.views
            .transcript
            .read(cx)
            .awaiting_history_rows(&self.snapshot)
    }

    pub(in crate::app) fn adjust_transcript_font_size(
        &mut self,
        delta: f32,
        cx: &mut Context<Self>,
    ) {
        let size = f32::from(self.views.transcript.read(cx).font_size) + delta;
        self.set_transcript_font_size(size, cx);
    }

    pub(in crate::app) fn set_transcript_font_size(&mut self, size: f32, cx: &mut Context<Self>) {
        use crate::app::ui::theme::TRANSCRIPT_FONT_SIZE_RANGE;

        let size = size.clamp(
            *TRANSCRIPT_FONT_SIZE_RANGE.start(),
            *TRANSCRIPT_FONT_SIZE_RANGE.end(),
        );
        if gpui::px(size) == self.views.transcript.read(cx).font_size {
            return;
        }
        match crate::app::persistence::open().and_then(|store| {
            store.save_transcript_font_size_setting(size, &TRANSCRIPT_FONT_SIZE_RANGE)
        }) {
            Ok(()) => {
                self.views.transcript.update(cx, |transcript, cx| {
                    transcript.font_size = gpui::px(size);
                    transcript.list.remeasure_items(0..transcript.rows.len());
                    cx.notify();
                });
                self.settings.fonts.error = None;
            }
            Err(error) => {
                zlog::error!("{error}");
                self.settings.fonts.error = Some(error);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn toggle_transcript_folder(
        &mut self,
        key: usize,
        project: &std::path::Path,
        path: &std::path::Path,
        cx: &mut Context<Self>,
    ) {
        if self.awaiting_history_rows(cx) {
            return;
        }
        let expanded = self.settings.expand_transcript_folders;
        self.views.transcript.update(cx, |transcript, cx| {
            transcript.list.pause_following_tail();
            transcript
                .file_trees
                .entry(key)
                .or_insert_with(|| {
                    crate::app::ui::change_tree::ChangeTreeState::with_default(project, expanded)
                })
                .toggle(project, path);
            if let Some(index) = transcript
                .rows
                .iter()
                .position(|row| row.disclosure_key() == key)
            {
                transcript.list.remeasure_items(index..index + 1);
            }
            cx.notify();
        });
    }

    pub(in crate::app) fn transcript_selected_text(
        &self,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.views
            .transcript
            .read(cx)
            .list
            .clone()
            .copy_selection_text(window, cx)
    }

    pub(in crate::app) fn project_transcript_rows(
        &self,
        snapshot: &crate::runtime::RuntimeSnapshot,
        cx: &Context<Self>,
    ) -> TranscriptRowUpdate {
        let _timing =
            crate::app::infrastructure::performance::Timing::new("transcript.project_rows");
        let transcript = self.views.transcript.read(cx);
        update_presentation_rows(
            &transcript.rows,
            &self.snapshot.transcript_presentation(),
            &snapshot.transcript_presentation(),
        )
    }

    pub(in crate::app) fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.views.transcript.update(cx, |transcript, cx| {
            transcript.jump_to_latest();
            cx.notify();
        });
    }

    pub(in crate::app) fn set_transcript_item_expanded(
        &mut self,
        key: usize,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        if self.awaiting_history_rows(cx) {
            return;
        }
        self.views.transcript.update(cx, |transcript, cx| {
            if expanded {
                transcript.list.pause_following_tail();
            }
            transcript.disclosure_states.insert(key, expanded);
            if let Some(index) = transcript
                .rows
                .iter()
                .position(|row| row.contains_disclosure_key(key))
            {
                transcript
                    .list
                    .remeasure_items(index..index.saturating_add(1));
            }
            cx.notify();
        });
    }

    pub(in crate::app) fn apply_transcript_rows(
        &mut self,
        update: TranscriptRowUpdate,
        previous_items: &PersistentVec<Arc<TranscriptItem>>,
        cx: &mut Context<Self>,
    ) -> bool {
        let items = self.snapshot.transcript_presentation().items.clone();
        self.views.transcript.update(cx, |transcript, _| {
            transcript.apply_rows(
                update,
                previous_items,
                &items,
                self.snapshot.history_coverage(),
            )
        })
    }

    pub(in crate::app) fn mark_transcript_changed(
        &mut self,
        index: usize,
        _was_empty: bool,
        cx: &mut Context<Self>,
    ) {
        let snapshot = std::sync::Arc::make_mut(&mut self.snapshot);
        let index = if let Some(presentation) = &mut snapshot.transcript {
            std::sync::Arc::make_mut(presentation).update_source(&snapshot.conversation, index)
        } else {
            index
        };
        let conversation = self.snapshot.transcript_presentation();
        self.views.transcript.update(cx, |transcript, cx| {
            let rows = refresh_presentation_rows(&transcript.rows, &conversation, index);
            let _changed = transcript.apply_rows(
                rows,
                &conversation.items,
                &conversation.items,
                self.snapshot.history_coverage(),
            );
            cx.notify();
        });
    }
}
