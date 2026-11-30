use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};

use farcaster_chat_ui::{list::TranscriptListState, resident::ResidentLayouts};
use farcaster_conversation::{
    ConversationState, EncodedImage, FileAttachment, TranscriptItem, TranscriptKind,
};
use farcaster_pairing::{
    Error, Peer,
    sessions::{self, Client, Delivery, Request, Response, Session, Transcript},
};
use gpui::{Context, ScrollEvent, Task, Window, px};
use serde::{Deserialize, Serialize};

use super::{Disclosure, DraftAttachment, PairingStatus, SessionScreen};
use super::{attachment::Upload, row_swipe::RowSwipe, transcript::TranscriptRows};

struct ResidentTranscript {
    id: i64,
    revision: u64,
    first: usize,
    items: Arc<Vec<Arc<TranscriptItem>>>,
    rows: TranscriptRows,
    list: TranscriptListState,
    expanded: HashSet<Disclosure>,
    running: bool,
    queued: usize,
    steering: usize,
}

struct PromptSubmission {
    client: Arc<Client>,
    id: [u8; 16],
    session: i64,
    text: String,
    mode: Delivery,
    attachment: Option<Upload>,
}

#[derive(Clone)]
pub(crate) struct PendingPrompt {
    pub(crate) id: [u8; 16],
    session: i64,
    submission: String,
    text: Arc<str>,
    attachment: Option<Upload>,
    first_new_row: Option<usize>,
    pub(crate) item: Arc<TranscriptItem>,
    pub(crate) error: Option<String>,
}

#[derive(Deserialize, Serialize)]
pub(super) struct SavedPrompt {
    id: [u8; 16],
    session: i64,
    text: String,
    #[serde(default, alias = "image", skip_serializing_if = "Option::is_none")]
    attachment: Option<Upload>,
    error: Option<String>,
    #[serde(default)]
    first_new_row: Option<usize>,
}

impl SavedPrompt {
    fn into_pending(self) -> PendingPrompt {
        let images = match &self.attachment {
            Some(Upload::Image(image)) => image
                .bytes()
                .and_then(|bytes| EncodedImage::new(bytes, "image/jpeg"))
                .map(|image| vec![Arc::new(image)])
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut item = ConversationState::default().push_local_user_with_images(
            self.text.clone(),
            Arc::new(images),
            None,
        );
        if let Some(Upload::File(file)) = &self.attachment {
            Arc::make_mut(&mut item).files = Arc::new(vec![FileAttachment {
                name: file.name().into(),
                path: Default::default(),
            }]);
        }
        PendingPrompt {
            id: self.id,
            session: self.session,
            submission: sessions::submission_key(self.id),
            item,
            text: self.text.into(),
            attachment: self.attachment,
            first_new_row: self.first_new_row,
            error: self.error,
        }
    }
}

impl PendingPrompt {
    fn shadowed_by_transcript(&self, first: usize, rows: &[Arc<TranscriptItem>]) -> bool {
        if self.attachment.is_some()
            || self
                .error
                .as_deref()
                .is_some_and(|error| error != "Could not confirm delivery.")
        {
            return false;
        }
        let start = self.first_new_row.unwrap_or(first).saturating_sub(first);
        // An older desktop can show the message using its backend's ID.
        // Hide the local presentation while that row is visible. This is not
        // a delivery receipt and does not remove the saved pending message.
        rows.get(start..).is_some_and(|new| {
            new.iter().any(|row| {
                row.kind == TranscriptKind::User && row.complete_text() == self.text.as_ref()
            })
        })
    }
}

#[derive(Default)]
pub(super) struct Remote {
    pub(super) voice_upload: Option<Task<()>>,
    pub(super) client: Option<Arc<Client>>,
    connect: Option<Task<()>>,
    retry: Option<Task<()>>,
    catalog: Option<Task<()>>,
    follow: Option<Task<()>>,
    history: Option<Task<()>>,
    history_failed_at: Option<usize>,
    send: Option<Task<()>>,
    outbox: VecDeque<PromptSubmission>,
    sending_session: Option<i64>,
    pending: Vec<PendingPrompt>,
    prompting_tail: Vec<[u8; 16]>,
    pub(super) prompt_swipe: RowSwipe,
    residents: ResidentLayouts<ResidentTranscript>,
    joining: Option<i64>,
    pub(super) revision: Option<u64>,
    pub(super) sessions: Arc<Vec<Session>>,
    pub(super) more: bool,
    pub(super) selected: Option<Session>,
    pub(super) restore_id: Option<i64>,
    pub(super) rows: Arc<Vec<Arc<TranscriptItem>>>,
    pub(super) first: usize,
    pub(super) running: bool,
    pub(super) queued: usize,
    pub(super) steering: usize,
    pub(super) connecting: bool,
    pub(super) submission_error: Option<(i64, String)>,
    pub(super) error: Option<String>,
}

impl Remote {
    pub(super) fn new(restore_id: Option<i64>, pending: Vec<SavedPrompt>) -> Self {
        Self {
            restore_id,
            pending: pending
                .into_iter()
                .map(|saved| {
                    let mut prompt = saved.into_pending();
                    if prompt.error.is_none() {
                        prompt.error = Some("Could not confirm delivery.".into());
                    }
                    prompt
                })
                .collect(),
            ..Default::default()
        }
    }

    pub(super) fn connected(&self) -> bool {
        self.client.is_some()
    }

    pub(super) fn starting_chat(&self, session: i64) -> bool {
        session < 0
            && (self.sending_session == Some(session)
                || self.outbox.iter().any(|entry| entry.session == session))
    }

    pub(super) fn pending_rows(&self) -> impl Iterator<Item = PendingPrompt> + '_ {
        self.pending
            .iter()
            .filter(|prompt| self.prompting_tail.contains(&prompt.id))
            .cloned()
    }

    pub(super) fn saved_prompts(&self) -> Vec<SavedPrompt> {
        self.pending
            .iter()
            .map(|prompt| SavedPrompt {
                id: prompt.id,
                session: prompt.session,
                text: prompt.text.to_string(),
                attachment: prompt.attachment.clone(),
                error: prompt.error.clone(),
                first_new_row: prompt.first_new_row,
            })
            .collect()
    }
}

impl SessionScreen {
    pub(crate) fn connect_paired(&mut self, cx: &mut Context<Self>) {
        let PairingStatus::Paired(saved) = &self.pairing else {
            return;
        };
        if !self.foreground || self.remote.connecting || self.remote.connected() {
            return;
        }
        let Some(path) = self.pairing_key_path() else {
            return;
        };
        let Ok(mut address) = saved.host.parse::<std::net::SocketAddrV4>() else {
            return;
        };
        address.set_port(sessions::SESSION_PORT);
        let Ok(id) = saved.peer_id.parse() else {
            return;
        };
        let Ok(peer) = Peer::new(id, address) else {
            return;
        };
        self.remote.connecting = true;
        self.remote.retry = None;
        self.remote.error = None;
        self.remote.history_failed_at = None;
        self.remote.connect = Some(cx.spawn(async move |weak, cx| {
            let result = farcaster_pairing::run(async move {
                let key = farcaster_pairing::load_or_create_identity(&path)?;
                Client::connect(key, &peer).await
            })
            .await;
            let _ = weak.update(cx, |screen, cx| {
                screen.remote.connecting = false;
                match result {
                    Ok(client) => {
                        screen.remote.client = Some(Arc::new(client));
                        screen.upload_voice_parts(cx);
                        screen.refresh_catalog(false, cx);
                        if let Some(session) = screen.remote.selected.as_ref() {
                            screen.start_follow(session.id, cx);
                        }
                    }
                    Err(error) => {
                        screen.remote.error = Some(connection_error(error));
                        screen.retry_connection(cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn retry_connection(&mut self, cx: &mut Context<Self>) {
        if !self.foreground || self.remote.retry.is_some() {
            return;
        }
        self.remote.retry = Some(cx.spawn(async move |screen, cx| {
            cx.background_executor().timer(Duration::from_secs(4)).await;
            let _ = screen.update(cx, |screen, cx| {
                screen.remote.retry = None;
                screen.connect_paired(cx);
            });
        }));
    }

    #[cfg(target_os = "android")]
    pub(crate) fn set_foreground(&mut self, foreground: bool, cx: &mut Context<Self>) {
        if self.foreground == foreground {
            return;
        }
        self.foreground = foreground;
        if foreground {
            self.connect_paired(cx);
        } else {
            self.capture_draft(cx);
            self.disconnect_remote();
        }
        cx.notify();
    }

    #[cfg(target_os = "android")]
    pub(crate) fn flush_drafts(
        &mut self,
        done: std::sync::mpsc::SyncSender<()>,
        cx: &mut Context<Self>,
    ) {
        self.capture_draft(cx);
        let flush = self.drafts.flush();
        cx.spawn(async move |_, _| {
            if let Err(error) = flush.await {
                log::warn!("Could not flush mobile drafts: {error}");
            }
            let _ = done.try_send(());
        })
        .detach();
    }

    fn disconnect_remote(&mut self) {
        self.remote.connect = None;
        self.remote.connecting = false;
        self.remote.retry = None;
        self.remote.voice_upload = None;
        self.remote.client = None;
        self.remote.catalog = None;
        self.remote.follow = None;
        self.remote.history = None;
    }

    pub(crate) fn refresh_catalog(&mut self, append: bool, cx: &mut Context<Self>) {
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        let offset = if append {
            self.remote.sessions.len()
        } else {
            self.remote.more = false;
            0
        };
        let query = self.sidebar_search.read(cx).value().to_string();
        self.remote.catalog = Some(cx.spawn(async move |weak, cx| {
            if !append {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
            }
            let result = request(client, Request::Catalog { query, offset }).await;
            let _ = weak.update(cx, |screen, cx| {
                match result {
                    Ok(Response::Catalog { sessions, more, .. }) => {
                        if append {
                            Arc::make_mut(&mut screen.remote.sessions).extend(sessions);
                        } else {
                            screen.remote.sessions = Arc::new(sessions);
                        }
                        screen.remote.more = more;
                        if let Some(restore) = screen.remote.restore_id
                            && let Some(session) = screen
                                .remote
                                .sessions
                                .iter()
                                .find(|session| session.id == restore.saturating_abs())
                                .cloned()
                        {
                            screen.remote.restore_id = None;
                            screen.activate_session(
                                if restore < 0 {
                                    new_chat(session)
                                } else {
                                    session
                                },
                                cx,
                            );
                        }
                    }
                    other => screen.handle_remote_error(other, cx),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn select_session(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlays(window, cx);
        self.remote.restore_id = None;
        if let Some(session) = self
            .remote
            .sessions
            .iter()
            .find(|session| session.id == id)
            .cloned()
        {
            self.switch_draft(id, window, cx);
            self.activate_session(session, cx);
        }
        cx.notify();
    }

    pub(crate) fn start_new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self
            .remote
            .selected
            .as_ref()
            .or_else(|| self.remote.sessions.first())
            .cloned()
        else {
            return;
        };
        self.close_overlays(window, cx);
        if source.id > 0 {
            let next = new_chat(source);
            self.switch_draft(next.id, window, cx);
            self.activate_session(next, cx);
        }
    }

    fn switch_draft(&mut self, id: i64, window: &mut Window, cx: &mut Context<Self>) {
        let target = id.to_string();
        if self.drafts.current_buffer() == target {
            return;
        }
        let current = self.composer_snapshot(cx);
        let draft = self.drafts.switch_to(target, current);
        let selection = draft.restore_range();
        self.draft_attachment = self.drafts.current_upload().and_then(DraftAttachment::load);
        self.remote.submission_error = None;
        self.composer.update(cx, |input, cx| {
            input.set_value(draft.text, window, cx);
            input.set_selected_range(selection, cx);
        });
    }

    pub(super) fn activate_session(&mut self, session: Session, cx: &mut Context<Self>) {
        if self
            .remote
            .selected
            .as_ref()
            .is_some_and(|active| active.id == session.id)
        {
            if self.remote.follow.is_none() {
                self.remote.error = None;
                self.start_follow(session.id, cx);
            }
            return;
        }
        let id = session.id;
        self.remote.prompt_swipe = RowSwipe::default();
        self.remote.follow = None;
        self.remote.history = None;
        self.remote.history_failed_at = None;
        self.detach_voice_tail();
        self.detach_prompt_tail();
        self.park_transcript();
        self.remote.selected = Some(session);
        self.remote.error = None;
        self.restore_transcript(id);
        if self.sync_voice_rows() {
            self.save_voice_messages();
        }
        self.sync_pending_prompts();
        self.start_follow(id, cx);
        self.save();
        cx.notify();
    }

    fn park_transcript(&mut self) {
        let Some(session) = &self.remote.selected else {
            return;
        };
        let Some(revision) = self.remote.revision else {
            return;
        };
        let id = session.id;
        let list = TranscriptListState::new();
        self.rows.move_layout_to(&list);
        self.remote.residents.remember(
            ResidentTranscript {
                id,
                revision,
                first: self.remote.first,
                items: std::mem::take(&mut self.remote.rows),
                rows: std::mem::take(&mut self.transcript_rows),
                list,
                expanded: std::mem::take(&mut self.expanded),
                running: self.remote.running,
                queued: self.remote.queued,
                steering: self.remote.steering,
            },
            |cached| cached.id == id,
        );
    }

    fn restore_transcript(&mut self, id: i64) {
        let cached = self
            .remote
            .residents
            .iter()
            .position(|entry| entry.id == id);
        if let Some(cached) = cached.and_then(|index| self.remote.residents.remove(index)) {
            cached.list.move_layout_to(&self.rows);
            self.remote.revision = Some(cached.revision);
            self.remote.rows = cached.items;
            self.remote.first = cached.first;
            self.remote.running = cached.running;
            self.remote.steering = cached.steering;
            self.remote.queued = cached.queued;
            self.transcript_rows = cached.rows;
            self.expanded = cached.expanded;
        } else {
            self.remote.revision = None;
            self.remote.rows = Arc::default();
            self.remote.first = 0;
            self.remote.running = false;
            self.remote.steering = 0;
            self.remote.queued = 0;
            self.expanded.clear();
            self.transcript_rows.reset(&[], 0, &self.rows);
        }
    }

    fn start_follow(&mut self, id: i64, cx: &mut Context<Self>) {
        if id < 1 {
            return;
        }
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        let mut revision = self.remote.revision;
        let mut running = self.remote.running;
        let mut attempts = 0;
        self.remote.follow = Some(cx.spawn(async move |weak, cx| {
            loop {
                let result = request(
                    client.clone(),
                    Request::Transcript {
                        session: id,
                        before: None,
                        revision,
                    },
                )
                .await;
                let updated = weak.update(cx, |screen, cx| {
                    if screen.remote.selected.as_ref().map(|session| session.id) != Some(id) {
                        return false;
                    }
                    match result {
                        Ok(Response::Transcript {
                            revision: current,
                            page,
                        }) => {
                            if screen.remote.joining == Some(id) {
                                screen.remote.joining = None;
                            }
                            revision = Some(current);
                            screen.remote.revision = Some(current);
                            running = page.running;
                            screen.apply_tail(page);
                            if screen.sync_voice_rows() {
                                screen.save_voice_messages();
                            }
                            screen.sync_pending_prompts();
                            cx.notify();
                            true
                        }
                        Ok(Response::Current) => true,
                        Ok(Response::Rejected(_))
                            if screen.remote.joining == Some(id) && attempts < 20 =>
                        {
                            attempts += 1;
                            true
                        }
                        other => {
                            screen.handle_remote_error(other, cx);
                            screen.remote.follow = None;
                            cx.notify();
                            false
                        }
                    }
                });
                if !matches!(updated, Ok(true)) {
                    break;
                }
                let delay = if running { 300 } else { 1500 };
                cx.background_executor()
                    .timer(Duration::from_millis(delay))
                    .await;
            }
        }));
    }

    pub(crate) fn load_earlier(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        let Some(session) = self.remote.selected.as_ref() else {
            return;
        };
        let before = self.remote.first;
        if before == 0
            || self.remote.history.is_some()
            || self.remote.history_failed_at == Some(before)
        {
            return;
        }
        let id = session.id;
        self.remote.history = Some(cx.spawn(async move |weak, cx| {
            let result = request(
                client,
                Request::Transcript {
                    session: id,
                    before: Some(before),
                    revision: None,
                },
            )
            .await;
            let _ = weak.update(cx, |screen, cx| {
                if screen.remote.selected.as_ref().map(|session| session.id) != Some(id) {
                    return;
                }
                screen.remote.history = None;
                match result {
                    Ok(Response::Transcript { page, .. })
                        if screen.remote.first == before
                            && !page.rows.is_empty()
                            && page.first + page.rows.len() == before =>
                    {
                        Arc::make_mut(&mut screen.remote.rows).splice(0..0, page.rows);
                        screen.remote.first = page.first;
                        if let Some(start) = screen.transcript_rows.prepend(
                            &screen.remote.rows,
                            page.first,
                            before,
                            &screen.rows,
                        ) && screen.expanded.remove(&Disclosure::Activity(before))
                        {
                            screen.expanded.insert(Disclosure::Activity(start));
                        }
                        if screen.sync_voice_rows() {
                            screen.save_voice_messages();
                        }
                        screen.sync_pending_prompts();
                    }
                    Ok(Response::Transcript { .. }) => {
                        screen.remote.history_failed_at = Some(before)
                    }
                    other => {
                        screen.remote.history_failed_at = Some(before);
                        screen.handle_remote_error(other, cx);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn apply_tail(&mut self, page: Transcript) {
        self.remote.running = page.running;
        self.remote.queued = page.queued.len();
        self.remote.steering = page.steering.len();
        let old_first = self.remote.first;
        let rows = Arc::make_mut(&mut self.remote.rows);
        let old_len = rows.len();
        if page.first < old_first
            || page.first > old_first + old_len
            || page.total < old_first + old_len
        {
            self.remote.first = page.first;
            *rows = page.rows;
            self.transcript_rows.reset(rows, page.first, &self.rows);
            self.voice.tail.clear();
            self.remote.prompting_tail.clear();
            self.expanded.clear();
            return;
        }
        let start = page.first - old_first;
        let shared = rows[start..]
            .iter()
            .zip(&page.rows)
            .take_while(|(old, new)| old == new)
            .count();
        let dirty = start + shared;
        rows.truncate(dirty);
        rows.extend(page.rows.into_iter().skip(shared));
        if dirty < old_len || rows.len() != old_len {
            self.transcript_rows
                .update_tail(rows, old_first, old_first + dirty, &self.rows);
        }
        self.expanded
            .retain(|disclosure| disclosure.index() < old_first + rows.len());
    }

    fn detach_prompt_tail(&mut self) {
        if self.remote.prompting_tail.is_empty() {
            return;
        }
        let first = self.transcript_rows.0.len() + self.voice.tail.len();
        let last = first + self.remote.prompting_tail.len();
        self.rows
            .splice_with_size_hints(first..last, std::iter::empty());
        self.remote.prompting_tail.clear();
    }

    fn sync_pending_prompts(&mut self) {
        let Some(session) = self.remote.selected.as_ref().map(|selected| selected.id) else {
            return;
        };
        let before = self.remote.pending.len();
        let items = &self.remote.rows;
        self.remote.pending.retain(|prompt| {
            prompt.session != session
                || !items
                    .iter()
                    .any(|item| item.submission_id.as_deref() == Some(&prompt.submission))
        });
        if self.remote.pending.len() != before {
            self.save();
        }
        let tail: Vec<_> = self
            .remote
            .pending
            .iter()
            .filter(|prompt| prompt.session == session)
            .filter(|prompt| !prompt.shadowed_by_transcript(self.remote.first, &self.remote.rows))
            .map(|prompt| prompt.id)
            .collect();
        if tail != self.remote.prompting_tail {
            let first = self.transcript_rows.0.len() + self.voice.tail.len();
            let shared = tail
                .iter()
                .zip(&self.remote.prompting_tail)
                .take_while(|(new, old)| new == old)
                .count();
            self.rows.splice_with_size_hints(
                first + shared..first + self.remote.prompting_tail.len(),
                tail[shared..].iter().map(|_| px(48.)),
            );
            self.remote.prompting_tail = tail;
        }
    }

    pub(crate) fn swipe_failed_prompt(
        &mut self,
        id: [u8; 16],
        event: &ScrollEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(dismiss) = self.remote.prompt_swipe.update(id, event) else {
            return false;
        };
        if dismiss {
            self.remote
                .pending
                .retain(|prompt| prompt.id != id || prompt.error.is_none());
            self.sync_pending_prompts();
            self.save();
        }
        cx.notify();
        true
    }

    pub(crate) fn send_from_composer(
        &mut self,
        session: i64,
        mode: Delivery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        if self.remote.selected.as_ref().map(|selected| selected.id) != Some(session) {
            return;
        }
        let text = self.composer.read(cx).value().to_string();
        let attachment = self
            .draft_attachment
            .as_ref()
            .map(|attachment| attachment.upload.clone());
        if self.remote.starting_chat(session)
            || self.machine_id().is_some_and(|machine| {
                self.voice_starting_chat(farcaster_pairing::sessions::MachineSessionId::new(
                    machine, session,
                ))
            })
            || (text.trim().is_empty() && attachment.is_none())
        {
            return;
        }
        if text.len() > sessions::MAX_PROMPT_BYTES {
            self.remote.submission_error =
                Some((session, "Enter a message of up to 32 KB.".into()));
            cx.notify();
            return;
        }
        let id = match sessions::submission_id() {
            Ok(id) => id,
            Err(error) => {
                self.remote.submission_error = Some((session, error.to_string()));
                cx.notify();
                return;
            }
        };
        self.remote.submission_error = None;
        self.remote.error = None;
        self.remote.pending.push(
            SavedPrompt {
                id,
                session,
                text: text.clone(),
                attachment: attachment.clone(),
                error: None,
                first_new_row: self
                    .remote
                    .revision
                    .map(|_| self.remote.first + self.remote.rows.len()),
            }
            .into_pending(),
        );
        self.sync_pending_prompts();
        self.clear_composer(window, cx);
        self.rows.scroll_to_end();
        self.remote.outbox.push_back(PromptSubmission {
            client,
            session,
            id,
            mode,
            text,
            attachment,
        });
        self.send_next_prompt(window, cx);
        cx.notify();
    }

    fn send_next_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.sending_session.is_some() {
            return;
        }
        let Some(PromptSubmission {
            client,
            id,
            session,
            mode,
            text,
            attachment,
        }) = self.remote.outbox.pop_front()
        else {
            return;
        };
        self.remote.sending_session = Some(session);
        self.remote.send = Some(cx.spawn_in(window, async move |weak, cx| {
            let has_attachment = attachment.is_some();
            let message = match attachment {
                Some(Upload::Image(image)) => Request::ImagePrompt {
                    session: session.abs(),
                    id,
                    mode,
                    text,
                    new_chat: session < 0,
                    image,
                },
                Some(Upload::File(file)) => Request::FilePrompt {
                    session: session.abs(),
                    id,
                    mode,
                    text,
                    new_chat: session < 0,
                    file,
                },
                None if session < 0 => Request::StartChat {
                    from: -session,
                    id,
                    text,
                },
                None => Request::Prompt {
                    session,
                    id,
                    mode,
                    text,
                },
            };
            let result = request(client, message).await;
            let _ = weak.update_in(cx, |screen, window, cx| {
                screen.remote.sending_session = None;
                let selected = screen.remote.selected.as_ref().map(|selected| selected.id);
                let error = match result {
                    Ok(Response::ChatStarted { session: started }) => {
                        screen.remote.pending.retain(|pending| pending.id != id);
                        screen.accept_started_chat(session, started, cx);
                        None
                    }
                    Ok(Response::Submitted) => {
                        screen.remote.pending.retain(|pending| pending.id != id);
                        if selected == Some(session) {
                            screen.start_follow(session, cx);
                        }
                        None
                    }
                    Ok(Response::Rejected(error)) => {
                        Some(if error == "Invalid request." && has_attachment {
                            "Update Farcaster on the paired device to send attachments.".into()
                        } else if error == "Invalid request." && session < 0 {
                            "Update Farcaster on the paired device to start chats.".into()
                        } else {
                            error
                        })
                    }
                    _ => Some(
                        "Delivery is unknown. Check the transcript before sending again.".into(),
                    ),
                };
                if let Some(error) = error
                    && let Some(index) = screen
                        .remote
                        .pending
                        .iter()
                        .position(|pending| pending.id == id)
                {
                    screen.remote.pending[index].error = Some(error);
                    if let Some(tail) = screen
                        .remote
                        .prompting_tail
                        .iter()
                        .position(|entry| *entry == id)
                    {
                        let row = screen.transcript_rows.0.len() + screen.voice.tail.len() + tail;
                        screen.rows.remeasure_items(row..row + 1);
                    }
                }
                screen.sync_pending_prompts();
                screen.save();
                if !screen.remote.outbox.is_empty() {
                    screen.send_next_prompt(window, cx);
                }
                cx.notify();
            });
        }));
    }

    fn handle_remote_error(&mut self, result: Result<Response, Error>, cx: &mut Context<Self>) {
        match result {
            Ok(Response::Rejected(message)) => {
                self.remote.error = Some(if message == "This transcript page is too large." {
                    "Update Farcaster on the paired device to load this transcript.".into()
                } else {
                    message
                })
            }
            Err(error) => {
                self.remote.error = Some(connection_error(error));
                self.disconnect_remote();
                self.retry_connection(cx);
            }
            _ => {
                self.remote.error =
                    Some("The paired device sent an unexpected response.".to_owned())
            }
        }
    }

    pub(super) fn clear_remote(&mut self) {
        self.remote = Remote::default();
        self.draft_attachment = None;
        #[cfg(target_os = "android")]
        {
            self.attachment_task = None;
        }
        self.voice.tail.clear();
        self.voice.linked.clear();
        self.transcript_rows.reset(&[], 0, &self.rows);
        self.expanded.clear();
    }

    pub(super) fn accept_started_chat(
        &mut self,
        from: i64,
        session: Session,
        cx: &mut Context<Self>,
    ) {
        let selected = self.remote.selected.as_ref().map(|current| current.id) == Some(from);
        if from < 0 {
            if selected {
                self.capture_draft(cx);
            }
            if let Some(machine) = self.machine_id() {
                let from = farcaster_pairing::sessions::MachineSessionId::new(machine, from);
                self.move_voice_messages(from, from.with_local(session.id));
            }
            self.drafts
                .promote(&from.to_string(), session.id.to_string());
        }
        if selected {
            self.remote.joining = Some(session.id);
            self.activate_session(session, cx);
        }
        self.refresh_catalog(false, cx);
    }
}

fn new_chat(mut source: Session) -> Session {
    source.id = -source.id;
    source.title = "New chat".to_owned();
    source.preview.clear();
    source.running = false;
    source
}

pub(super) async fn request(client: Arc<Client>, message: Request) -> Result<Response, Error> {
    farcaster_pairing::run(async move { client.request(message).await }).await
}

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;

fn connection_error(error: Error) -> String {
    match error {
        Error::Connection | Error::Timeout => {
            "Could not reach the paired device. Open Farcaster there and check the local network."
                .to_owned()
        }
        other => other.to_string(),
    }
}
