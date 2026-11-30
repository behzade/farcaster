use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use farcaster_conversation::{TranscriptItem, TranscriptKind};
use farcaster_pairing::sessions::{
    self, Delivery, MachineSessionId, RemoteRequest as Request, RemoteResponse as Response,
};
use gpui::{Context, Pixels, ScrollEvent, Task, Window, px};
use serde::{Deserialize, Serialize};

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
    #[serde(default)]
    desktop_draft: bool,
    #[serde(default)]
    capturing: bool,
    #[serde(default)]
    parted: bool,
    #[serde(default)]
    audio_bytes: u64,
    #[serde(default)]
    uploaded_parts: u64,
    id: VoiceId,
    #[serde(flatten)]
    session: MachineSessionId,
    mode: Delivery,
    duration_ms: usize,
    text: Option<Arc<str>>,
    delivery: DeliveryState,
    linked_row: Option<usize>,
}

impl VoiceMessage {
    fn set_length(&mut self, bytes: u64) {
        self.audio_bytes = bytes;
        self.duration_ms = usize::try_from(bytes / sessions::PCM_BYTES_PER_MILLISECOND as u64)
            .unwrap_or(usize::MAX);
    }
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
        let mut voice = Self::restore(messages);
        if let Some(checkpoint) = checkpoint
            && voice.messages.iter().any(|m| m.capturing)
        {
            voice.messages.retain_mut(|m| {
                if !m.capturing {
                    return true;
                }
                let directory = recording_path(checkpoint, m.id, true);
                match finish_parts(&directory) {
                    Ok(bytes) => {
                        m.capturing = false;
                        m.set_length(bytes);
                        bytes > 0
                    }
                    Err(e) => {
                        log::warn!("Could not recover recording: {e}");
                        true
                    }
                }
            });
            let _ = voice.save(Some(checkpoint));
        }
        voice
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

    pub(super) fn delivering(&self) -> bool {
        !self.tasks.is_empty() || !self.queued.is_empty()
    }

    fn busy(&self, id: VoiceId) -> bool {
        self.tasks.contains_key(&id) || self.queued.contains(&id)
    }

    fn can_dismiss(&self, message: &VoiceMessage) -> bool {
        !message.capturing
            && !self.busy(message.id)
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
        if let Some(path) = self.voice_path(&removed) {
            if removed.parted {
                let _ = std::fs::remove_dir_all(path);
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
        self.sync_voice_rows();
        cx.notify();
    }

    pub(super) fn voice_rows(&self) -> (HashMap<usize, VoiceRow>, Vec<VoiceRow>) {
        let Some(session) = self.remote_selected_key() else {
            return Default::default();
        };
        let mut linked = HashMap::new();
        let mut tail = Vec::new();
        for message in &self.voice.messages {
            if message.session != session {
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

    pub(super) fn sync_voice_rows(&mut self) -> bool {
        let scope = self.remote_selected_key();
        let first = self.remote.first;
        let items = &self.remote.rows;
        let mut submissions = None;
        let mut changed = false;
        let mut claimed = HashSet::new();
        let mut tail = Vec::new();
        self.voice.linked.clear();
        for message in &mut self.voice.messages {
            if message.capturing || scope != Some(message.session) {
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

    pub(super) fn voice_starting_chat(&self, session: MachineSessionId) -> bool {
        session.local < 0
            && self
                .voice
                .messages
                .iter()
                .any(|m| m.session == session && self.voice.busy(m.id))
    }

    pub(super) fn move_voice_messages(&mut self, from: MachineSessionId, to: MachineSessionId) {
        if from.machine != to.machine {
            return;
        }
        let mut changed = false;
        for message in &mut self.voice.messages {
            if message.session == from {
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

    fn voice_path(&self, message: &VoiceMessage) -> Option<PathBuf> {
        Some(recording_path(
            self.checkpoint_path.as_deref()?,
            message.id,
            message.parted,
        ))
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
        self.record_voice(window, cx, |dir| {
            DictationCapture::start(dir).map(|capture| async move { capture.result().await })
        });
    }

    fn record_voice<F: Future<Output = Result<(), String>> + 'static>(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        start_capture: impl FnOnce(&Path) -> Result<F, String>,
    ) {
        let Some(session) = self.remote_selected_key() else {
            return;
        };
        if self.remote.starting_chat(session) || self.voice_starting_chat(session) {
            return;
        }
        let desktop_draft = self.remote.selected.as_ref().is_some_and(|s| s.draft);
        let mode = if self.remote.running {
            Delivery::Steer
        } else {
            Delivery::Queue
        };
        let start = (|| -> Result<_, String> {
            let id = sessions::submission_id().map_err(|e| e.to_string())?;
            let message = VoiceMessage {
                id,
                session,
                desktop_draft,
                mode,
                capturing: true,
                parted: true,
                audio_bytes: 0,
                uploaded_parts: 0,
                duration_ms: 0,
                text: None,
                delivery: DeliveryState::Unsent,
                linked_row: None,
            };
            let dir = self.voice_path(&message).ok_or("No private app storage.")?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            self.voice.messages.push(message);
            if let Err(e) = self.voice.save(self.checkpoint_path.as_deref()) {
                self.voice.messages.pop();
                return Err(e.to_string());
            }
            Ok((id, dir))
        })();
        let (id, dir) = match start {
            Ok(recording) => recording,
            Err(e) => {
                log::warn!("Could not start recording: {e}");
                return;
            }
        };
        let capture = match start_capture(&dir) {
            Ok(capture) => capture,
            Err(e) => {
                self.voice.messages.retain(|m| m.id != id);
                self.save_voice_messages();
                log::warn!("Could not open microphone: {e}");
                cx.notify();
                return;
            }
        };
        self.upload_voice_parts(cx);
        self.dictation_status = Some(DictationStatus::Recording);
        self.dictation = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = capture.await;
            let saved = cx
                .background_executor()
                .spawn(async move { finish_parts(&dir) })
                .await;
            let _ = weak.update_in(cx, |screen, _, cx| {
                let send =
                    result.is_ok() && screen.dictation_status == Some(DictationStatus::Saving);
                screen.dictation = None;
                screen.dictation_status = None;
                if let Err(e) = result {
                    log::warn!("Capture interrupted: {e}");
                }
                match saved {
                    Ok(0) => {
                        screen.voice.messages.retain(|m| m.id != id);
                    }
                    Ok(bytes) => {
                        if let Some(m) = screen.voice.messages.iter_mut().find(|m| m.id == id) {
                            m.capturing = false;
                            m.set_length(bytes);
                        }
                    }
                    Err(e) => log::warn!("Could not finish recording: {e}"),
                }
                screen.save_voice_messages();
                screen.upload_voice_parts(cx);
                screen.sync_voice_rows();
                if send {
                    screen.retry_voice(id, cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    #[cfg(not(target_os = "android"))]
    pub(crate) fn toggle_dictation(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    pub(super) fn upload_voice_parts(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        let peer = client.machine();
        if self.remote.voice_upload.is_some() {
            return;
        }
        // One in-flight part per connection. The files are also the offline queue.
        self.remote.voice_upload = Some(cx.spawn(async move |weak, cx| {
            let mut skipped = HashSet::new();
            loop {
                let Ok(Some((id, index, capturing, path))) = weak.update(cx, |screen, _| {
                    screen.voice.messages.iter().find_map(|m| {
                        if m.session.machine != peer
                            || !m.parted
                            || skipped.contains(&m.id)
                            || (!m.capturing
                                && m.uploaded_parts
                                    >= m.audio_bytes.div_ceil(sessions::VOICE_PART_BYTES as u64))
                        {
                            return None;
                        }
                        Some((m.id, m.uploaded_parts, m.capturing, screen.voice_path(m)?))
                    })
                }) else {
                    break;
                };
                let client = client.clone();
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        if capturing
                            && !std::fs::metadata(path.join(format!("{index}.wav"))).is_ok_and(
                                |m| {
                                    m.len()
                                        == (sessions::VOICE_PART_BYTES
                                            + sessions::PCM_WAV_HEADER_BYTES)
                                            as u64
                                },
                            )
                        {
                            return Ok(None);
                        }
                        let bytes = read_part(&path, index).map_err(|e| e.to_string())?;
                        let part =
                            Request::voice_part(id, index, &bytes).map_err(|e| e.to_string())?;
                        remote::request(client, part)
                            .await
                            .map(Some)
                            .map_err(|e| e.to_string())
                    })
                    .await;
                match result {
                    Ok(None) => {
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(1))
                            .await
                    }
                    Ok(Some(Response::VoicePartSaved)) => {
                        let _ = weak.update(cx, |screen, _| {
                            if let Some(m) = screen.voice.messages.iter_mut().find(|m| m.id == id) {
                                m.uploaded_parts = index + 1;
                                screen.save_voice_messages();
                            }
                        });
                    }
                    Ok(Some(Response::Rejected(reason))) if reason == "Invalid request." => break,
                    Ok(Some(_)) => {
                        skipped.insert(id);
                    }
                    Err(e) => {
                        log::debug!("Voice upload paused: {e}");
                        cx.background_executor()
                            .timer(std::time::Duration::from_secs(5))
                            .await;
                    }
                }
            }
            let _ = weak.update(cx, |screen, _| screen.remote.voice_upload = None);
        }));
    }

    pub(crate) fn retry_voice(&mut self, id: VoiceId, cx: &mut Context<Self>) {
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        let Some(message) = self
            .voice
            .messages
            .iter()
            .find(|message| {
                message.id == id
                    && message.session.machine == client.machine()
                    && self.machine_id() == Some(client.machine())
            })
            .cloned()
        else {
            return;
        };
        if message.capturing
            || self.voice.busy(id)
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
        let Some(path) = self.voice_path(&message) else {
            return;
        };
        self.voice.tasks.insert(
            id,
            cx.spawn(async move |weak, cx| {
                let text = if let Some(text) = &message.text {
                    text.clone()
                } else {
                    let client = client.clone();
                    let transcription = cx
                        .background_executor()
                        .spawn(async move {
                            transcribe_recording(id, &path, message.audio_bytes, |request| {
                                let client = client.clone();
                                async move {
                                    remote::request(client, request)
                                        .await
                                        .map_err(|e| e.to_string())
                                }
                            })
                            .await
                        })
                        .await;
                    match transcription {
                        Ok(text) => Arc::<str>::from(text),
                        Err(e) => {
                            let _ = weak.update(cx, |screen, cx| {
                                log::warn!("Voice transcription failed: {e}");
                                screen.finish_voice_task(id, cx);
                            });
                            return;
                        }
                    }
                };
                let begin = weak.update(cx, |screen, cx| {
                    let same_peer = screen.machine_id() == Some(message.session.machine);
                    let Some(entry) = screen
                        .voice
                        .messages
                        .iter_mut()
                        .find(|entry| entry.id == id)
                    else {
                        return None;
                    };
                    entry.text = Some(text.clone());
                    if text.len() > sessions::MAX_FILE_BYTES {
                        log::warn!("Voice transcript exceeds the attachment limit.");
                        screen.finish_voice_task(id, cx);
                        return None;
                    }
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
                let target = if message.session.local < 0 && !message.desktop_draft {
                    message
                        .session
                        .with_local(message.session.local.saturating_abs())
                } else {
                    message.session
                };
                let request = if text.len() > sessions::MAX_PROMPT_BYTES {
                    Request::FilePrompt {
                        session: target,
                        id,
                        mode: message.mode,
                        text: String::new(),
                        new_chat: message.session.local < 0,
                        file: sessions::FileUpload::new("Voice transcript.txt", text.as_bytes())
                            .expect("checked attachment size"),
                    }
                } else if message.session.local < 0 {
                    Request::StartChat {
                        from: target,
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
                    let same_peer = screen.machine_id() == Some(message.session.machine);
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
                        if same_peer {
                            screen.accept_started_chat(message.session, started, cx);
                        } else {
                            screen.move_voice_messages(message.session, started.id);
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
        } else if let Some(path) = self
            .voice
            .messages
            .iter()
            .find(|m| m.id == id)
            .and_then(|m| self.voice_path(m))
        {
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

fn recording_path(checkpoint: &Path, id: VoiceId, parted: bool) -> PathBuf {
    let name = format!("{:032x}", u128::from_be_bytes(id));
    checkpoint.with_file_name("voice-messages").join(if parted {
        name
    } else {
        format!("{name}.wav")
    })
}

// Only the last file can have an unfinished header if Android killed the process.
fn finish_parts(directory: &Path) -> io::Result<u64> {
    let mut bytes = 0u64;
    for index in 0u64.. {
        let path = directory.join(format!("{index}.wav"));
        let size = match std::fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        };
        let payload = size.saturating_sub(sessions::PCM_WAV_HEADER_BYTES as u64) & !1;
        if payload == 0 {
            std::fs::remove_file(path)?;
            break;
        }
        if payload > sessions::VOICE_PART_BYTES as u64 {
            return Err(io::Error::other("Invalid voice part length."));
        }
        bytes = bytes
            .checked_add(payload)
            .ok_or_else(|| io::Error::other("Recording size overflow"))?;
        if payload < sessions::VOICE_PART_BYTES as u64 {
            let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
            f.set_len(payload + sessions::PCM_WAV_HEADER_BYTES as u64)?;
            f.seek(SeekFrom::Start(4))?;
            f.write_all(&(36 + payload as u32).to_le_bytes())?;
            f.seek(SeekFrom::Start(40))?;
            f.write_all(&(payload as u32).to_le_bytes())?;
            f.sync_data()?;
            break;
        }
    }
    Ok(bytes)
}

fn read_part(path: &Path, index: u64) -> io::Result<Vec<u8>> {
    let (file, offset) = if path.is_dir() {
        (std::fs::File::open(path.join(format!("{index}.wav")))?, 0)
    } else {
        (
            std::fs::File::open(path)?,
            index * sessions::VOICE_PART_BYTES as u64,
        )
    };
    let mut file = file;
    file.seek(SeekFrom::Start(
        sessions::PCM_WAV_HEADER_BYTES as u64 + offset,
    ))?;
    let mut audio = Vec::new();
    file.take(sessions::VOICE_PART_BYTES as u64)
        .read_to_end(&mut audio)?;
    if audio.is_empty() || !audio.len().is_multiple_of(2) {
        return Err(io::Error::other("Incomplete recording on this device."));
    }
    Ok(audio)
}

async fn transcribe_recording<F: Future<Output = Result<Response, String>>>(
    id: VoiceId,
    path: &Path,
    bytes: u64,
    mut request: impl FnMut(Request) -> F,
) -> Result<String, String> {
    let bytes = if bytes == 0 && path.is_file() {
        std::fs::metadata(path)
            .map_err(|e| e.to_string())?
            .len()
            .saturating_sub(sessions::PCM_WAV_HEADER_BYTES as u64)
    } else {
        bytes
    };
    let part_size = sessions::VOICE_PART_BYTES as u64;
    let mut transcript = String::new();
    let mut legacy = false;
    for index in 0..bytes.div_ceil(part_size) {
        let query = || Request::TranscribeVoicePart { id, index };
        let mut response = if legacy {
            Response::VoicePartMissing
        } else {
            request(query()).await?
        };
        if matches!(&response, Response::Rejected(reason) if reason == "Invalid request.") {
            legacy = true;
        }
        if legacy || matches!(response, Response::VoicePartMissing) {
            let audio = read_part(path, index).map_err(|e| e.to_string())?;
            if audio.len() as u64 != (bytes - index * part_size).min(part_size) {
                return Err("A saved voice part is incomplete.".into());
            }
            if legacy {
                response = request(Request::dictation(&audio).map_err(|e| e.to_string())?).await?;
            } else {
                match request(Request::voice_part(id, index, &audio).map_err(|e| e.to_string())?)
                    .await?
                {
                    Response::VoicePartSaved => response = request(query()).await?,
                    Response::Rejected(e) => return Err(e),
                    _ => return Err("The desktop could not save this voice part.".into()),
                }
            }
        }
        match response {
            Response::Dictated { text } => {
                let words = text.trim();
                if !words.is_empty() {
                    if !transcript.is_empty() {
                        transcript.push(' ');
                    }
                    transcript.push_str(words);
                }
            }
            Response::Rejected(reason) => return Err(reason),
            _ => return Err("The desktop could not transcribe this voice message.".into()),
        }
    }
    if transcript.is_empty() {
        Err("No speech detected in this recording.".into())
    } else {
        Ok(transcript)
    }
}

#[cfg(test)]
#[path = "voice_tests.rs"]
mod tests;
