use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

use farcaster_conversation::{TranscriptItem, TranscriptKind};
use farcaster_pairing::sessions::{self, Delivery, Request, Response};
use gpui::{Context, Pixels, ScrollEvent, Task, Window, px};
use serde::{Deserialize, Serialize};

#[cfg(target_os = "android")]
use super::DictationStatus;
use super::{SessionScreen, remote, row_swipe::RowSwipe};

pub(crate) type VoiceId = [u8; 16];

#[derive(Clone, Copy, Default, Deserialize, Eq, PartialEq, Serialize)]
enum DeliveryState {
    #[default]
    Unsent,
    Sending,
    Sent,
    Unknown,
    Failed,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct VoiceMessage {
    id: VoiceId,
    peer: String,
    session: i64,
    mode: Delivery,
    duration_ms: usize,
    text: Option<Arc<str>>,
    delivery: DeliveryState,
    linked_row: Option<usize>,
}

#[derive(Default)]
pub(super) struct VoiceMessages {
    messages: Vec<VoiceMessage>,
    tasks: HashMap<VoiceId, Task<()>>,
    queued: VecDeque<VoiceId>,
    pub(super) tail: Vec<VoiceId>,
    pub(super) linked: HashMap<VoiceId, usize>,
    playing: Option<(VoiceId, i64)>,
    playback_error: Option<VoiceId>,
    swipe: RowSwipe,
    #[cfg(target_os = "android")]
    playback_token: i64,
}

#[derive(Clone)]
pub(crate) struct VoiceRow {
    pub(crate) id: VoiceId,
    pub(crate) duration_ms: usize,
    pub(crate) text: Option<Arc<str>>,
    pub(crate) playing: bool,
    pub(crate) busy: bool,
    pub(crate) action: Option<VoiceAction>,
    pub(crate) delivery_note: Option<&'static str>,
    pub(crate) playback_error: bool,
    pub(crate) dismissible: bool,
    pub(crate) swipe_offset: Pixels,
}

#[derive(Clone, Copy)]
pub(crate) enum VoiceAction {
    Transcribe,
    Send,
}

impl VoiceMessages {
    pub(super) fn load(checkpoint: Option<&Path>) -> Self {
        let messages = checkpoint
            .and_then(|path| std::fs::read(path.with_file_name("voice-messages.json")).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        Self::restore(messages)
    }

    fn save(&self, checkpoint: Option<&Path>) -> std::io::Result<()> {
        let checkpoint =
            checkpoint.ok_or_else(|| std::io::Error::other("No private app storage"))?;
        let path = checkpoint.with_file_name("voice-messages.json");
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, serde_json::to_vec(&self.messages)?)?;
        std::fs::rename(temporary, path)
    }

    fn restore(mut messages: Vec<VoiceMessage>) -> Self {
        for message in &mut messages {
            if message.delivery == DeliveryState::Sending {
                message.delivery = DeliveryState::Unknown;
            }
        }
        Self {
            messages,
            ..Self::default()
        }
    }

    fn row(&self, message: &VoiceMessage) -> VoiceRow {
        let busy = self.busy(message.id);
        let action = if message.delivery != DeliveryState::Unsent || busy {
            None
        } else if message.text.is_some() {
            Some(VoiceAction::Send)
        } else {
            Some(VoiceAction::Transcribe)
        };
        VoiceRow {
            id: message.id,
            duration_ms: message.duration_ms,
            text: message.text.clone(),
            playing: self.playing.is_some_and(|(id, _)| id == message.id),
            busy,
            action,
            delivery_note: match message.delivery {
                DeliveryState::Unknown => Some("Check the chat to see if this was sent."),
                DeliveryState::Failed => Some("Could not send this message."),
                _ => None,
            },
            playback_error: self.playback_error == Some(message.id),
            dismissible: self.can_dismiss(message),
            swipe_offset: self.swipe.offset(message.id),
        }
    }

    fn busy(&self, id: VoiceId) -> bool {
        self.tasks.contains_key(&id) || self.queued.contains(&id)
    }

    fn can_dismiss(&self, message: &VoiceMessage) -> bool {
        !self.busy(message.id)
            && match message.delivery {
                DeliveryState::Unsent | DeliveryState::Failed => true,
                DeliveryState::Sent => self.tail.contains(&message.id),
                DeliveryState::Sending | DeliveryState::Unknown => false,
            }
    }
}

fn linked_index(
    message: &VoiceMessage,
    first: usize,
    items: &[Arc<TranscriptItem>],
    submissions: &HashMap<&str, usize>,
) -> Option<(usize, bool)> {
    let key = sessions::submission_key(message.id);
    if let Some(index) = submissions.get(key.as_str()) {
        return Some((*index, true));
    }
    let index = message.linked_row?;
    let item = items.get(index.checked_sub(first)?)?;
    let text = message.text.as_deref()?;
    (item.kind == TranscriptKind::User
        && !item
            .submission_id
            .as_deref()
            .is_some_and(|id| id.starts_with("mobile-"))
        && item.complete_text() == text)
        .then_some((index, false))
}

impl SessionScreen {
    pub(crate) fn swipe_voice(
        &mut self,
        id: VoiceId,
        event: &ScrollEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(dismiss) = self.voice.swipe.update(id, event) else {
            return false;
        };
        if dismiss {
            self.dismiss_voice(id, cx);
        }
        cx.notify();
        true
    }

    fn dismiss_voice(&mut self, id: VoiceId, cx: &mut Context<Self>) {
        let Some(index) = self
            .voice
            .messages
            .iter()
            .position(|message| message.id == id && self.voice.can_dismiss(message))
        else {
            return;
        };
        let removed = self.voice.messages.remove(index);
        if self.voice.save(self.checkpoint_path.as_deref()).is_err() {
            self.voice.messages.insert(index, removed);
            return;
        }
        if self.voice.playing.is_some_and(|(active, _)| active == id) {
            #[cfg(target_os = "android")]
            crate::platform::android::stop_voice_message();
            self.voice.playing = None;
        }
        if let Some(path) = self.voice_path(id) {
            let _ = std::fs::remove_file(path);
        }
        self.sync_voice_rows();
        cx.notify();
    }

    pub(super) fn voice_rows(&self) -> (HashMap<usize, VoiceRow>, Vec<VoiceRow>) {
        let Some((peer, session)) = self.voice_scope() else {
            return Default::default();
        };
        let mut linked = HashMap::new();
        let mut tail = Vec::new();
        for message in &self.voice.messages {
            if message.peer != peer || message.session != session {
                continue;
            }
            if let Some(&index) = self.voice.linked.get(&message.id) {
                linked.insert(index, self.voice.row(message));
            } else if self.voice.tail.contains(&message.id) {
                tail.push(self.voice.row(message));
            }
        }
        (linked, tail)
    }

    fn voice_scope(&self) -> Option<(&str, i64)> {
        Some((
            self.pairing.confirmed_peer()?.peer_id.as_str(),
            self.remote.selected.as_ref()?.id,
        ))
    }

    pub(super) fn sync_voice_rows(&mut self) -> bool {
        let scope = self
            .voice_scope()
            .map(|(peer, session)| (peer.to_owned(), session));
        let first = self.remote.first;
        let items = &self.remote.rows;
        let mut submissions = None;
        let mut changed = false;
        let mut claimed = HashSet::new();
        let mut tail = Vec::new();
        self.voice.linked.clear();
        for message in &mut self.voice.messages {
            if scope
                .as_ref()
                .is_none_or(|(peer, session)| message.peer != *peer || message.session != *session)
            {
                continue;
            }
            let submissions = submissions.get_or_insert_with(|| {
                items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.kind == TranscriptKind::User)
                    .filter_map(|(index, item)| {
                        Some((item.submission_id.as_deref()?, first + index))
                    })
                    .collect()
            });
            if let Some((index, confirmed)) = linked_index(message, first, items, submissions)
                && claimed.insert(index)
            {
                self.voice.linked.insert(message.id, index);
                if confirmed && message.delivery != DeliveryState::Sent {
                    changed = true;
                    message.delivery = DeliveryState::Sent;
                }
                if message.linked_row != Some(index) {
                    changed = true;
                    message.linked_row = Some(index);
                    if let Some(row) = self.transcript_rows.row_for(index) {
                        self.rows.remeasure_items(row..row + 1);
                    }
                }
            } else if message.linked_row.is_none_or(|index| index >= first) {
                tail.push(message.id);
            }
        }
        if tail != self.voice.tail {
            let base = self.transcript_rows.0.len();
            let shared = self
                .voice
                .tail
                .iter()
                .zip(&tail)
                .take_while(|(old, new)| old == new)
                .count();
            self.rows.splice_with_size_hints(
                base + shared..base + self.voice.tail.len(),
                tail[shared..].iter().map(|_| px(64.)),
            );
            self.voice.tail = tail;
        }
        changed
    }

    pub(super) fn voice_starting_chat(&self, session: i64) -> bool {
        session < 0
            && self.pairing.confirmed_peer().is_some_and(|peer| {
                self.voice.messages.iter().any(|message| {
                    message.session == session
                        && message.peer == peer.peer_id
                        && self.voice.busy(message.id)
                })
            })
    }

    pub(super) fn move_voice_messages(&mut self, peer: &str, from: i64, to: i64) {
        let mut changed = false;
        for message in &mut self.voice.messages {
            if message.session == from && message.peer == peer {
                message.session = to;
                changed = true;
            }
        }
        if changed {
            self.save_voice_messages();
        }
    }

    pub(super) fn save_voice_messages(&self) {
        if let Err(error) = self.voice.save(self.checkpoint_path.as_deref()) {
            log::warn!("Could not save voice messages: {error}");
        }
    }

    pub(super) fn detach_voice_tail(&mut self) {
        self.voice.swipe = RowSwipe::default();
        let base = self.transcript_rows.0.len();
        if !self.voice.tail.is_empty() {
            self.rows
                .splice_with_size_hints(base..base + self.voice.tail.len(), std::iter::empty());
            self.voice.tail.clear();
        }
    }

    fn voice_path(&self, id: VoiceId) -> Option<PathBuf> {
        Some(
            self.checkpoint_path
                .as_ref()?
                .parent()?
                .join("voice-messages")
                .join(format!("{:032x}.wav", u128::from_be_bytes(id),)),
        )
    }

    #[cfg(target_os = "android")]
    pub(crate) fn toggle_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::platform::android::{DictationCapture, finish_dictation};

        if self.dictation.is_some() {
            if self.dictation_status == Some(DictationStatus::Recording) {
                finish_dictation();
                self.dictation_status = Some(DictationStatus::Saving);
                cx.notify();
            }
            return;
        }
        let Some((peer, session)) = self.voice_scope() else {
            return;
        };
        if self.remote.starting_chat(session) || self.voice_starting_chat(session) {
            return;
        }
        let peer = peer.to_owned();
        let mode = if self.remote.running {
            Delivery::Steer
        } else {
            Delivery::Queue
        };
        self.dictation_error = None;
        let Ok(capture) = DictationCapture::start() else {
            self.dictation_error = Some("Could not open the microphone.".into());
            cx.notify();
            return;
        };
        self.dictation_status = Some(DictationStatus::Recording);
        self.dictation = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = capture.result().await;
            let _ = weak.update_in(cx, |screen, _, cx| {
                let stopped = screen.dictation_status == Some(DictationStatus::Saving);
                screen.dictation = None;
                screen.dictation_status = None;
                if screen
                    .pairing
                    .confirmed_peer()
                    .is_some_and(|current| current.peer_id == peer)
                {
                    match result {
                        Ok(Some(audio)) => match screen.store_voice(peer, session, mode, audio) {
                            Ok(id) => screen.retry_voice(id, cx),
                            Err(error) => screen.dictation_error = Some(error),
                        },
                        Ok(None) if stopped && screen.foreground => {
                            screen.dictation_error = Some("Try recording again.".into());
                        }
                        Err(error) => screen.dictation_error = Some(error),
                        Ok(None) => {}
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    #[cfg(not(target_os = "android"))]
    pub(crate) fn toggle_dictation(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    #[cfg(target_os = "android")]
    fn store_voice(
        &mut self,
        peer: String,
        session: i64,
        mode: Delivery,
        audio: Vec<u8>,
    ) -> Result<VoiceId, String> {
        let save_error = "Could not save the recording on this phone.";
        if audio.is_empty()
            || audio.len() > sessions::MAX_AUDIO_BYTES
            || !audio.len().is_multiple_of(2)
        {
            return Err(save_error.into());
        }
        let id = sessions::submission_id().map_err(|_| save_error)?;
        let path = self.voice_path(id).ok_or(save_error)?;
        std::fs::create_dir_all(path.parent().ok_or(save_error)?).map_err(|_| save_error)?;
        std::fs::write(&path, sessions::pcm_wav(&audio)).map_err(|_| save_error)?;
        self.voice.messages.push(VoiceMessage {
            id,
            peer,
            session,
            mode,
            duration_ms: audio.len() / sessions::PCM_BYTES_PER_MILLISECOND,
            text: None,
            delivery: DeliveryState::Unsent,
            linked_row: None,
        });
        if self.voice.save(self.checkpoint_path.as_deref()).is_err() {
            self.voice.messages.pop();
            let _ = std::fs::remove_file(path);
            return Err(save_error.into());
        }
        self.sync_voice_rows();
        if self
            .remote
            .selected
            .as_ref()
            .is_some_and(|current| current.id == session)
        {
            self.rows.scroll_to_end();
        }
        Ok(id)
    }

    pub(crate) fn retry_voice(&mut self, id: VoiceId, cx: &mut Context<Self>) {
        let Some(peer) = self.pairing.confirmed_peer() else {
            return;
        };
        let Some(message) = self
            .voice
            .messages
            .iter()
            .find(|message| message.id == id && message.peer == peer.peer_id)
            .cloned()
        else {
            return;
        };
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        if self.voice.busy(id)
            || message.delivery != DeliveryState::Unsent
            || self.voice_starting_chat(message.session)
        {
            return;
        }
        if !self.voice.tasks.is_empty() {
            self.voice.queued.push_back(id);
            self.notify_voice(id, cx);
            return;
        }
        let Some(path) = self.voice_path(id) else {
            return;
        };
        let reading = message.text.is_none().then(|| {
            cx.background_executor().spawn(async move {
                let wav = std::fs::read(path).ok()?;
                Request::dictation(wav.get(sessions::PCM_WAV_HEADER_BYTES..)?).ok()
            })
        });
        self.voice.tasks.insert(
            id,
            cx.spawn(async move |weak, cx| {
                let text = if let Some(reading) = reading {
                    match reading.await {
                        Some(request) if !client_is_replaced(&weak, cx, &message.peer) => {
                            match remote::request(client.clone(), request).await {
                                Ok(Response::Dictated { text }) if !text.trim().is_empty() => {
                                    Some(Arc::<str>::from(text))
                                }
                                _ => None,
                            }
                        }
                        _ => None,
                    }
                } else {
                    message.text.clone()
                };
                let Some(text) = text else {
                    let _ = weak.update(cx, |screen, cx| screen.finish_voice_task(id, cx));
                    return;
                };
                let begin = weak.update(cx, |screen, cx| {
                    let same_peer = screen
                        .pairing
                        .confirmed_peer()
                        .is_some_and(|peer| peer.peer_id == message.peer);
                    let Some(entry) = screen
                        .voice
                        .messages
                        .iter_mut()
                        .find(|entry| entry.id == id)
                    else {
                        return None;
                    };
                    entry.text = Some(text.clone());
                    let Some(client) = screen.remote.client.clone().filter(|_| same_peer) else {
                        screen.finish_voice_task(id, cx);
                        return None;
                    };
                    entry.delivery = DeliveryState::Sending;
                    if screen
                        .voice
                        .save(screen.checkpoint_path.as_deref())
                        .is_err()
                    {
                        if let Some(entry) = screen
                            .voice
                            .messages
                            .iter_mut()
                            .find(|entry| entry.id == id)
                        {
                            entry.delivery = DeliveryState::Unsent;
                        }
                        screen.finish_voice_task(id, cx);
                        return None;
                    }
                    screen.notify_voice(id, cx);
                    Some(client)
                });
                let Ok(Some(client)) = begin else {
                    return;
                };
                let request = if message.session < 0 {
                    Request::StartChat {
                        from: -message.session,
                        id,
                        text: text.to_string(),
                    }
                } else {
                    Request::Prompt {
                        session: message.session,
                        id,
                        mode: message.mode,
                        text: text.to_string(),
                    }
                };
                let result = remote::request(client, request).await;
                let _ = weak.update(cx, |screen, cx| {
                    let same_peer = screen
                        .pairing
                        .confirmed_peer()
                        .is_some_and(|peer| peer.peer_id == message.peer);
                    let (delivery, started) = match result {
                        Ok(Response::ChatStarted { session }) => {
                            (DeliveryState::Sent, Some(session))
                        }
                        Ok(Response::Submitted) => (DeliveryState::Sent, None),
                        Ok(Response::Rejected(error))
                            if !error.starts_with("Delivery is unknown")
                                && error != "This message has already been submitted." =>
                        {
                            (DeliveryState::Failed, None)
                        }
                        _ => (DeliveryState::Unknown, None),
                    };
                    if let Some(entry) = screen
                        .voice
                        .messages
                        .iter_mut()
                        .find(|entry| entry.id == id)
                    {
                        if entry.delivery != DeliveryState::Sent {
                            entry.delivery = delivery;
                        }
                    }
                    if let Some(started) = started {
                        screen.move_voice_messages(&message.peer, message.session, started.id);
                        if same_peer {
                            if screen.remote.selected.as_ref().map(|session| session.id)
                                == Some(message.session)
                            {
                                screen.follow_started_chat(started, cx);
                            } else {
                                screen.refresh_catalog(false, cx);
                            }
                        }
                    }
                    screen.finish_voice_task(id, cx);
                });
            }),
        );
        self.notify_voice(id, cx);
    }

    fn finish_voice_task(&mut self, id: VoiceId, cx: &mut Context<Self>) {
        self.voice.tasks.remove(&id);
        self.save_voice_messages();
        self.notify_voice(id, cx);
        while self.voice.tasks.is_empty() {
            let Some(next) = self.voice.queued.pop_front() else {
                break;
            };
            self.retry_voice(next, cx);
        }
    }

    fn notify_voice(&mut self, id: VoiceId, cx: &mut Context<Self>) {
        if self.sync_voice_rows() {
            self.save_voice_messages();
        }
        let row = if let Some(&index) = self.voice.linked.get(&id) {
            self.transcript_rows.row_for(index)
        } else {
            self.voice
                .tail
                .iter()
                .position(|entry| *entry == id)
                .map(|index| self.transcript_rows.0.len() + index)
        };
        if let Some(row) = row {
            self.rows.remeasure_items(row..row + 1);
        }
        cx.notify();
    }

    #[cfg(target_os = "android")]
    pub(crate) fn toggle_voice_playback(&mut self, id: VoiceId, cx: &mut Context<Self>) {
        use crate::platform::android::{play_voice_message, stop_voice_message};

        if self.dictation_status.is_some() {
            return;
        }
        if self.voice.playing.is_some_and(|(active, _)| active == id) {
            stop_voice_message();
            self.voice.playing = None;
        } else if let Some(path) = self.voice_path(id) {
            self.voice.playback_token = self.voice.playback_token.wrapping_add(1);
            self.voice.playback_error = None;
            match play_voice_message(&path, self.voice.playback_token) {
                Ok(()) => self.voice.playing = Some((id, self.voice.playback_token)),
                Err(_) => self.voice.playback_error = Some(id),
            }
        }
        self.notify_voice(id, cx);
    }

    #[cfg(not(target_os = "android"))]
    pub(crate) fn toggle_voice_playback(&mut self, _id: VoiceId, _cx: &mut Context<Self>) {}

    #[cfg(target_os = "android")]
    pub(crate) fn voice_playback_finished(
        &mut self,
        token: i64,
        failed: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some((id, active)) = self.voice.playing
            && active == token
        {
            self.voice.playing = None;
            self.voice.playback_error = failed.then_some(id);
            self.notify_voice(id, cx);
        }
    }
}

fn client_is_replaced(
    weak: &gpui::WeakEntity<SessionScreen>,
    cx: &mut gpui::AsyncApp,
    peer: &str,
) -> bool {
    !matches!(
        weak.update(cx, |screen, _| {
            screen
                .pairing
                .confirmed_peer()
                .is_some_and(|current| current.peer_id == peer)
        }),
        Ok(true)
    )
}

#[cfg(test)]
#[path = "voice_tests.rs"]
mod tests;
