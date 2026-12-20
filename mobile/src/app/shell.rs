use farcaster_chat_ui::list::{LOADING_EARLIER, earlier_history_gap, transcript_list_grouped};
use farcaster_pairing::sessions::RemoteRequest as Request;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Context, Focusable, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Window, div, hsla, linear_color_stop,
    linear_gradient, px,
};

use crate::views::assets::{MobileIcon, icon, ui_font};
use crate::views::composer::render_composer;
use crate::views::header::render_header;
use crate::views::overlays::{render_new_chat, render_session_drawer, render_settings_sheet};
use crate::views::transcript::{
    render_empty_chat, render_pending_prompt, render_transcript_row, render_voice_row,
};

use super::{Overlay, SessionScreen, VoiceRow, remote::PendingPrompt};

#[derive(Clone)]
enum LocalRow {
    Voice(VoiceRow),
    Prompt(PendingPrompt),
}

#[derive(Debug, PartialEq, Eq)]
enum TranscriptBody {
    BlankDraft,
    Status { ready: bool },
    Rows,
}

impl TranscriptBody {
    fn for_session(draft: bool, revision: Option<u64>, row_count: usize) -> Self {
        let ready = draft || revision.is_some();
        if ready && row_count > 0 {
            Self::Rows
        } else if draft {
            Self::BlankDraft
        } else {
            Self::Status { ready }
        }
    }
}

impl Render for SessionScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let colors = theme.colors;
        let screen = cx.entity().downgrade();

        let visible = window.fully_visible_bounds();
        let viewport = window.viewport_size();
        let insets = gpui::Edges {
            top: visible.origin.y,
            left: visible.origin.x,
            right: (viewport.width - visible.right()).max(px(0.)),
            bottom: (viewport.height - visible.bottom()).max(px(0.)),
        };
        #[cfg(target_os = "android")]
        let insets = match self.android_insets {
            Some(insets) => insets.map(|&value| px(value as f32 / window.scale_factor())),
            None => crate::platform::android::with_content_insets(insets),
        };

        let question = self.question_panel(window, cx);
        let session = self.remote.selected.as_ref();
        let machine = self
            .pairing
            .confirmed_peer()
            .map(super::ConfirmedPeer::label);
        let items = self.remote.rows.clone();
        let transcript_rows = self.transcript_rows.0.clone();
        let first = self.remote.first;
        let base_count = transcript_rows.len();
        let (linked_voice, voice_tail) = self.voice_rows();
        let prompt_swipe = self.remote.prompt_swipe;
        let tail = voice_tail
            .into_iter()
            .map(LocalRow::Voice)
            .chain(self.remote.pending_rows().map(LocalRow::Prompt))
            .collect::<Vec<_>>();
        let row_count = base_count + tail.len();
        let new_chat = session.is_some_and(|session| session.id.local < 0);
        let body = TranscriptBody::for_session(new_chat, self.remote.revision, row_count);

        let composer_focused =
            self.composer_focused || self.composer.read(cx).focus_handle(cx).is_focused(window);
        self.rendered_following_tail = self.rows.is_following_tail();
        let scrolled_away = body == TranscriptBody::Rows && !self.rendered_following_tail;

        let viewport_width = f32::from(viewport.width - insets.left - insets.right);
        let expanded = self.expanded.clone();
        let running = self.remote.running;
        let run_status = self.remote.transcript_status();
        let connected = self.remote.connected();
        let list_screen = session.map(|s| crate::views::transcript::TranscriptTarget {
            screen: screen.clone(),
            session: s.id,
        });
        let empty_screen = screen.clone();
        let edge_opacity = if theme.is_dark() { 0.22 } else { 0.08 };

        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font(ui_font())
            .bg(colors.canvas)
            .text_color(colors.text)
            .child(render_header(
                session,
                machine,
                self.checkout_label(),
                self.checkout_file_count(),
                theme,
                insets,
                cx,
            ))
            // Transcript region + desktop-style raised top-edge shadow + Jump-to-latest pill
            .child(
                div()
                    .id("transcript-region")
                    .when(self.overlay == Overlay::None, |region| {
                        region.on_scroll(cx.listener(Self::swipe_drawer))
                    })
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .pl(insets.left)
                    .pr(insets.right)
                    .when(composer_focused, |region| {
                        region.on_click(cx.listener(|this, _, window, cx| {
                            this.dismiss_keyboard(window, cx);
                            cx.notify();
                        }))
                    })
                    .child(if body == TranscriptBody::BlankDraft {
                        div().into_any_element()
                    } else if let TranscriptBody::Status { ready } = body {
                        render_empty_chat(
                            theme,
                            empty_screen,
                            self.pairing.is_paired(),
                            self.remote.connected(),
                            self.remote.connecting,
                            session.is_some(),
                            ready,
                            self.remote.error.as_deref(),
                        )
                    } else {
                        let keys = transcript_rows.clone();
                        let tail_keys = tail.clone();
                        let text_rows = transcript_rows.clone();
                        let text_items = items.clone();
                        let text_tail = tail.clone();
                        let tail_start = first + items.len();
                        let transcript = transcript_list_grouped(
                            self.rows.clone(),
                            move |index| {
                                if index < base_count {
                                    keys[index].start
                                } else {
                                    tail_start + index - base_count
                                }
                            },
                            move |range| {
                                let start =
                                    text_rows.partition_point(|row| row.start < *range.start());
                                let end =
                                    text_rows.partition_point(|row| row.start <= *range.end());
                                let text = text_rows
                                    .get(start..end)
                                    .and_then(|rows| rows.first().zip(rows.last()))
                                    .into_iter()
                                    .flat_map(|(first_row, last_row)| {
                                        &text_items[first_row.start - first..last_row.end - first]
                                    })
                                    .map(|item| item.complete_text());
                                let local_text = text_tail
                                    .iter()
                                    .enumerate()
                                    .filter(|(index, _)| range.contains(&(tail_start + index)))
                                    .filter_map(|(_, row)| match row {
                                        LocalRow::Voice(voice) => {
                                            voice.text.as_deref().map(str::to_owned)
                                        }
                                        LocalRow::Prompt(prompt) => {
                                            Some(prompt.item.complete_text())
                                        }
                                    });
                                text.chain(local_text).collect::<Vec<_>>().join("\n\n")
                            },
                            move |index, _, _| {
                                let Some(list_screen) = &list_screen else {
                                    return div().into_any_element();
                                };
                                let tail_status = run_status.filter(|_| index + 1 == row_count);
                                if index >= base_count {
                                    return match &tail_keys[index - base_count] {
                                        LocalRow::Voice(voice) => render_voice_row(
                                            voice,
                                            viewport_width,
                                            theme,
                                            list_screen.clone(),
                                            connected,
                                            tail_status,
                                        ),
                                        LocalRow::Prompt(prompt) => render_pending_prompt(
                                            tail_start + index - base_count,
                                            prompt,
                                            prompt_swipe.offset(prompt.id),
                                            viewport_width,
                                            theme,
                                            list_screen.clone(),
                                        ),
                                    };
                                }
                                let range = &transcript_rows[index];
                                if let Some(voice) = linked_voice.get(&range.start) {
                                    return render_voice_row(
                                        voice,
                                        viewport_width,
                                        theme,
                                        list_screen.clone(),
                                        connected,
                                        tail_status,
                                    );
                                }
                                render_transcript_row(
                                    range.start,
                                    &items[range.start - first..range.end - first],
                                    index + 1 == row_count,
                                    tail_status,
                                    &expanded,
                                    viewport_width,
                                    theme,
                                    list_screen.clone(),
                                )
                            },
                        )
                        .with_layout(px(1.0), px(400.0), move |height| {
                            earlier_history_gap(height)
                                .child(
                                    div()
                                        .px(px(16.))
                                        .py(px(6.))
                                        .text_size(px(12.))
                                        .text_color(colors.muted)
                                        .child(LOADING_EARLIER),
                                )
                                .into_any_element()
                        });
                        #[cfg(target_os = "android")]
                        let transcript = transcript.observe(self.scroll_trace.clone());
                        transcript.into_any_element()
                    })
                    // Desktop RaisedEdge::Top subtle shadow below workspace bar
                    .child(div().absolute().top_0().left_0().right_0().h(px(8.)).bg(
                        linear_gradient(
                            180.0,
                            linear_color_stop(hsla(0.0, 0.0, 0.0, edge_opacity), 0.0),
                            linear_color_stop(hsla(0.0, 0.0, 0.0, 0.0), 1.0),
                        ),
                    ))
                    .when(scrolled_away, |container| {
                        container.child(
                            div()
                                .absolute()
                                .bottom(px(12.))
                                .left_0()
                                .right_0()
                                .flex()
                                .justify_center()
                                .child(
                                    div()
                                        .id("jump-to-latest-pill")
                                        .h(px(36.))
                                        .px(px(14.))
                                        .rounded(px(8.))
                                        .bg(colors.accent)
                                        .shadow(theme.subtle_shadow())
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(13.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(colors.canvas)
                                        .active(|pill| pill.bg(colors.accent_active))
                                        .child(icon(MobileIcon::ArrowDown, px(15.)))
                                        .child(if running {
                                            "Follow live"
                                        } else {
                                            "Jump to latest"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.jump_to_latest(cx);
                                        })),
                                ),
                        )
                    }),
            )
            .when_some(
                question.filter(|_| session.is_none_or(|session| session.can_edit())),
                |root, panel| root.child(div().pl(insets.left).pr(insets.right).child(panel)),
            )
            .when_some(session, |root, session| {
                if session.archived() {
                    let id = session.id;
                    let error = self.drawer_error.as_ref().filter(|(key, _)| *key == id);
                    return root
                        .when_some(error, |root, (_, message)| {
                            root.child(
                                div()
                                    .px(px(18.))
                                    .text_color(colors.error)
                                    .child(message.clone()),
                            )
                        })
                        .child(
                            div()
                                .id("restore-archived")
                                .role(gpui::Role::Button)
                                .aria_label("Restore session")
                                .px(px(18.))
                                .py(px(14.))
                                .mb(insets.bottom)
                                .text_color(colors.accent)
                                .child("Restore session")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.change_drawer_session(
                                        id,
                                        Request::Restore { session: id },
                                        cx,
                                    );
                                })),
                        );
                }
                if session.awaiting_session() {
                    return root.child(
                        div()
                            .px(px(18.))
                            .py(px(14.))
                            .mb(insets.bottom)
                            .text_color(colors.muted)
                            .child("Waiting for the desktop to save the conversation…"),
                    );
                }
                root.child(render_composer(
                    &self.composer,
                    self.draft_attachment.as_ref(),
                    session.id,
                    composer_focused,
                    self.remote.connected(),
                    self.remote.connecting,
                    running,
                    self.remote.saving_controls == Some(session.id)
                        || self.remote.starting_chat(session.id)
                        || self.voice_starting_chat(session.id),
                    self.remote.stop.is_some(),
                    &self.remote.controls,
                    self.remote.context_percent,
                    self.dictation_status,
                    self.remote.queued,
                    self.remote.steering,
                    self.remote
                        .submission_error
                        .as_ref()
                        .and_then(|(id, error)| (*id == session.id).then_some(error.as_str()))
                        .or(self.remote.error.as_deref()),
                    theme,
                    insets,
                    cx,
                ))
            })
            // Modal overlays
            .when(
                matches!(self.overlay, Overlay::Drawer | Overlay::DrawerClosing(_)),
                |root| {
                    root.child(render_session_drawer(
                        self.drawer_error
                            .as_ref()
                            .map(|(_, message)| message.clone()),
                        self.machine_groups(),
                        self.group_sessions_by_project,
                        session.map(|session| session.id),
                        self.pairing.is_paired(),
                        matches!(self.overlay, Overlay::DrawerClosing(_)),
                        (viewport.width * 0.86).min(px(304.)),
                        &self.sidebar_search,
                        &self.pairing,
                        theme,
                        insets,
                        screen.clone(),
                        cx,
                    ))
                },
            )
            .when_some(
                self.new_chat
                    .as_ref()
                    .filter(|_| self.overlay == Overlay::NewChat),
                |root, picker| {
                    root.child(render_new_chat(
                        picker,
                        self.machine_groups(),
                        theme,
                        insets,
                        viewport.height,
                        cx,
                    ))
                },
            )
            .when(
                matches!(self.overlay, Overlay::Checkout | Overlay::CheckoutDiff),
                |root| root.child(self.render_checkout(insets, cx)),
            )
            .when_some(
                match self.overlay {
                    Overlay::Settings(tab) => Some(tab),
                    _ => None,
                },
                |root, tab| {
                    root.child(render_settings_sheet(
                        tab,
                        theme,
                        self.group_sessions_by_project,
                        &self.pairing,
                        &self.pairing_input,
                        (!self.remote.connected() && self.pairing.is_paired()).then_some((
                            &self.machine_address,
                            self.remote.connecting,
                            self.remote.error.as_deref(),
                        )),
                        &self.machine_name,
                        &self.device_name_input,
                        self.pairing_error.as_deref(),
                        insets,
                        viewport.height,
                        screen.clone(),
                    ))
                },
            )
    }
}

#[cfg(test)]
#[path = "shell_tests.rs"]
mod tests;
