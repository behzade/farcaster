use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
    time::Duration,
};

mod history;

use farcaster_chat_ui::{list::TranscriptListState, resident::ResidentLayouts};
use farcaster_conversation::transcript_loading::TranscriptRead;
use farcaster_conversation::{
    ConversationState, EncodedImage, FileAttachment, RunStatus, TranscriptItem,
};
use farcaster_pairing::{
    Error,
    sessions::{
        self, Client, Delivery, MachineSessionId, RemoteRequest as Request,
        RemoteResponse as Response, RemoteSession as Session, Transcript,
    },
};
use gpui::{Context, ScrollEvent, Task, Window, px};
use history::RemoteFailure;
use serde::{Deserialize, Serialize};

use super::checkpoint::SavedSession;
use super::{ConfirmedPeer, Disclosure, DraftAttachment, PairingStatus, SessionScreen};
use super::{attachment::Upload, row_swipe::RowSwipe, transcript::TranscriptRows};

struct ResidentTranscript {
    id: MachineSessionId,
    revision: u64,
    first: usize,
    items: Arc<Vec<Arc<TranscriptItem>>>,
    rows: TranscriptRows,
    list: TranscriptListState,
    expanded: HashSet<Disclosure>,
    question: Option<sessions::QuestionRequest>,
    question_form: Option<super::questions::QuestionForm>,
    context_percent: Option<u8>,
    running: bool,
    status: Option<RunStatus>,
    queued: usize,
    steering: usize,
}

struct PromptSubmission {
    target: MachineSessionId,
    client: Arc<Client>,
    id: [u8; 16],
    session: MachineSessionId,
    text: String,
    mode: Delivery,
    attachment: Option<Upload>,
}

#[derive(Clone)]
pub(crate) struct PendingPrompt {
    pub(crate) id: [u8; 16],
    session: MachineSessionId,
    submission: String,
    text: Arc<str>,
    attachment: Option<Upload>,
    pub(crate) item: Arc<TranscriptItem>,
    pub(crate) error: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct SavedPrompt {
    id: [u8; 16],
    session: SavedSession,
    text: String,
    #[serde(default, alias = "image", skip_serializing_if = "Option::is_none")]
    attachment: Option<Upload>,
    error: Option<String>,
}

impl SavedPrompt {
    pub(super) fn qualify(&mut self, owner: farcaster_pairing::DeviceId) -> bool {
        if let Some(key) = self.session.resolve(owner) {
            self.session = SavedSession::Qualified(key);
            true
        } else {
            false
        }
    }

    fn into_pending(self, owner: farcaster_pairing::DeviceId) -> Option<PendingPrompt> {
        let session = self.session.resolve(owner)?;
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
        Some(PendingPrompt {
            id: self.id,
            session,
            submission: sessions::submission_key(self.id),
            item,
            text: self.text.into(),
            attachment: self.attachment,
            error: self.error,
        })
    }
}

#[derive(Default)]
pub(super) struct Remote {
    pub(super) checkout: super::checkout::Checkout,
    pub(super) client: Option<Arc<Client>>,
    connect: Option<Task<()>>,
    catalog: Option<Task<()>>,
    info: Option<Task<()>>,
    pub(super) saving_controls: Option<MachineSessionId>,
    pub(super) voice_upload: Option<Task<()>>,
    pub(super) controls: sessions::Controls,
    pub(super) question: Option<sessions::QuestionRequest>,
    pub(super) context_percent: Option<u8>,
    follow: Option<Task<()>>,
    history: Option<Task<()>>,
    history_failed_at: Option<usize>,
    send: Option<Task<()>>,
    pub(super) stop: Option<Task<()>>,
    outbox: VecDeque<PromptSubmission>,
    sending_session: Option<MachineSessionId>,
    pending: Vec<PendingPrompt>,
    prompting_tail: Vec<[u8; 16]>,
    pub(super) prompt_swipe: RowSwipe,
    residents: ResidentLayouts<ResidentTranscript>,
    joining: Option<MachineSessionId>,
    pub(super) revision: Option<u64>,
    pub(super) sessions: super::machines::SessionList,
    pub(super) selected: Option<Session>,
    pub(super) restore_id: Option<MachineSessionId>,
    restore_desktop_draft: bool,
    pub(super) rows: Arc<Vec<Arc<TranscriptItem>>>,
    pub(super) first: usize,
    pub(super) running: bool,
    pub(super) status: Option<RunStatus>,
    pub(super) queued: usize,
    pub(super) steering: usize,
    pub(super) connecting: bool,
    pub(super) submission_error: Option<(MachineSessionId, String)>,
    pub(super) error: Option<String>,
}

impl Remote {
    fn awaiting_session(&self, id: MachineSessionId) -> bool {
        self.selected
            .as_ref()
            .is_some_and(|row| row.id == id && row.awaiting_session())
    }

    pub(super) fn new(
        owner: Option<farcaster_pairing::DeviceId>,
        restore_id: Option<MachineSessionId>,
        restore_desktop_draft: bool,
        pending: Vec<SavedPrompt>,
    ) -> Self {
        Self {
            restore_id: restore_id.filter(|key| Some(key.machine) == owner),
            restore_desktop_draft,
            pending: pending
                .into_iter()
                .filter_map(|saved| {
                    let mut prompt = saved.into_pending(owner?)?;
                    if prompt.error.is_none() {
                        prompt.error = Some("Could not confirm delivery.".into());
                    }
                    Some(prompt)
                })
                .collect(),
            ..Default::default()
        }
    }

    pub(super) fn desktop_draft(&self) -> bool {
        self.selected
            .as_ref()
            .map_or(self.restore_desktop_draft, |s| s.draft)
    }

    pub(super) fn connected(&self) -> bool {
        self.client.is_some()
    }

    pub(super) fn transcript_status(&self) -> Option<RunStatus> {
        match self.status {
            Some(RunStatus::Done | RunStatus::Draft | RunStatus::Invalid) | None => {
                self.running.then_some(RunStatus::Working)
            }
            status => status,
        }
    }

    pub(super) fn sending(&self) -> bool {
        self.sending_session.is_some() || !self.outbox.is_empty()
    }

    pub(super) fn starting_chat(&self, session: MachineSessionId) -> bool {
        session.local < 0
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
                session: SavedSession::Qualified(prompt.session),
                text: prompt.text.to_string(),
                attachment: prompt.attachment.clone(),
                error: prompt.error.clone(),
            })
            .collect()
    }
}

impl SessionScreen {
    pub(crate) fn connect_paired(&mut self, cx: &mut Context<Self>) {
        if let Some(peer) = self.pairing.confirmed_peer() {
            self.connect_peer(peer.clone(), None, cx);
        }
    }

    pub(crate) fn connect_at_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = self.pairing.confirmed_peer().cloned() else {
            return;
        };
        let address = self.machine_address.read(cx).value();
        let Some(peer) = saved.manual_route(&address) else {
            self.remote.error = Some("Enter the machine’s local IPv4 address.".into());
            cx.notify();
            return;
        };
        self.dismiss_keyboard(window, cx);
        self.connect_peer(saved, Some(peer), cx);
    }

    fn connect_peer(
        &mut self,
        saved: ConfirmedPeer,
        route: Option<farcaster_pairing::Peer>,
        cx: &mut Context<Self>,
    ) {
        if !self.foreground || self.remote.connecting || self.remote.connected() {
            return;
        }
        let Some(path) = self.pairing_key_path() else {
            return;
        };
        let Some(owner) = saved.device_id() else {
            return;
        };
        let name = self.device_name.clone();
        let direct = route.is_some();
        self.remote.connecting = true;
        self.remote.error = None;
        self.remote.history_failed_at = None;
        self.remote.connect = Some(cx.spawn(async move |weak, cx| {
            let result = farcaster_pairing::run(async move {
                let key = farcaster_pairing::load_or_create_identity(&path)?;
                if let Some(route) = route {
                    let client = Client::connect_direct(key, &route).await?;
                    match client.request(Request::Identify { name }).await? {
                        Response::Identified => Ok(client),
                        Response::Rejected(message) if message == "Invalid request." => Ok(client),
                        _ => Err(Error::Denied),
                    }
                } else {
                    saved.connect(key).await
                }
            })
            .await;
            let _ = weak.update(cx, |screen, cx| {
                if screen.machine_id() != Some(owner) {
                    return;
                }
                screen.remote.connecting = false;
                match result {
                    Ok(client) => {
                        if let PairingStatus::Paired(saved) = &mut screen.pairing
                            && let Some(address) = client.lan_address()
                        {
                            saved.add_address(*address.ip());
                            screen.save();
                        }
                        screen.remote.client = Some(Arc::new(client));
                        if !direct {
                            screen.identify(cx);
                        }
                        screen.upload_voice_parts(cx);
                        screen.refresh_catalog(false, cx);
                        if let Some(session) = screen.remote.selected.as_ref() {
                            let id = session.id;
                            screen.refresh_checkout(0, cx);
                            screen.start_follow(id, cx);
                            screen.request_info(id, Request::SessionInfo { session: id }, cx);
                        } else if let Some(id) = screen.remote.restore_id {
                            screen.request_info(id, Request::SessionInfo { session: id }, cx);
                        }
                    }
                    Err(error) => {
                        screen.remote.error = Some(if direct {
                            "Could not reach this paired machine at that address.".into()
                        } else {
                            connection_error(error)
                        });
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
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
        let state = self.checkpoint_writer.as_ref().map(|w| w.flush());
        let voice = self.voice.writer.as_ref().map(|w| w.flush());
        cx.spawn(async move |_, _| {
            if let Err(error) = flush.await {
                log::warn!("Could not flush mobile drafts: {error}");
            }
            for receipt in [state, voice].into_iter().flatten() {
                if let Err(error) = receipt.wait().await {
                    log::warn!("Could not flush mobile state: {error}");
                }
            }
            let _ = done.try_send(());
        })
        .detach();
    }

    fn disconnect_remote(&mut self) {
        self.remote.checkout = Default::default();
        if self.overlay == super::Overlay::CheckoutDiff {
            self.overlay = super::Overlay::Checkout;
        }
        self.remote.connect = None;
        self.remote.connecting = false;
        self.remote.client = None;
        self.remote.catalog = None;
        self.remote.info = None;
        self.remote.saving_controls = None;
        self.remote.voice_upload = None;
        self.remote.stop = None;
        self.remote.follow = None;
        self.remote.history = None;
    }

    pub(crate) fn refresh_catalog(&mut self, append: bool, cx: &mut Context<Self>) {
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        let owner = client.machine();
        let query = self.sidebar_search.read(cx).value();
        let Some((offset, message)) = self.remote.sessions.request(&query, append) else {
            return;
        };
        self.remote.catalog = Some(cx.spawn(async move |weak, cx| {
            if !append {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
            }
            let result = request(client, message).await;
            let _ = weak.update(cx, |screen, cx| {
                if screen.machine_id() != Some(owner) {
                    return;
                }
                match result {
                    Ok(Response::Catalog {
                        counts,
                        sessions,
                        more,
                        machine_name,
                    }) => {
                        if let PairingStatus::Paired(peer) = &mut screen.pairing
                            && !machine_name.is_empty()
                            && peer.name != machine_name
                        {
                            peer.name = machine_name;
                            screen.save();
                        }
                        if let Some(selected) = screen.remote.selected.as_mut()
                            && let Some(row) = sessions.iter().find(|row| row.id == selected.id)
                            && row.archived() != selected.archived()
                        {
                            let id = row.id;
                            selected.sidebar.clone_from(&row.sidebar);
                            screen.request_info(id, Request::SessionInfo { session: id }, cx);
                            screen.refresh_checkout(0, cx);
                        }
                        screen
                            .remote
                            .sessions
                            .update(offset, sessions, more, counts);
                        if let Some(restore) = screen.remote.restore_id
                            && let Some(session) = screen
                                .remote
                                .sessions
                                .rows
                                .iter()
                                .find(|session| {
                                    session.id == restore
                                        || session.id
                                            == restore.with_local(restore.local.saturating_abs())
                                })
                                .cloned()
                        {
                            screen.restore_selection(restore, session, cx);
                        }
                    }
                    other => screen.handle_remote_error(other.into()),
                }
                cx.notify();
            });
        }));
    }

    pub(crate) fn change_drawer_session(
        &mut self,
        id: MachineSessionId,
        request: Request,
        cx: &mut Context<Self>,
    ) {
        let Some(peer) = self.paired_machine(id.machine).cloned() else {
            return;
        };
        let Some(path) = self.pairing_key_path() else {
            return;
        };
        let existing = self
            .remote
            .client
            .as_ref()
            .filter(|client| client.machine() == id.machine)
            .cloned();
        let restore = matches!(request, Request::Restore { .. });
        self.drawer_error = None;
        cx.spawn(async move |weak, cx| {
            let result = farcaster_pairing::run(async move {
                let client = match existing {
                    Some(client) => client,
                    None => Arc::new(
                        peer.connect(farcaster_pairing::load_or_create_identity(&path)?)
                            .await?,
                    ),
                };
                client.request(request).await
            })
            .await;
            let _ = weak.update(cx, |screen, cx| {
                screen.drawer_error = match result {
                    Ok(response @ (Response::Archived | Response::SidebarUpdated)) => {
                        if matches!(response, Response::Archived)
                            && screen.remote_selected_key() == Some(id)
                        {
                            screen.remote.follow = None;
                            screen.clear_unavailable_selection(cx);
                        } else if restore
                            && let Some(selected) =
                                screen.remote.selected.as_mut().filter(|row| row.id == id)
                        {
                            if let Some(item) = &mut selected.sidebar {
                                item.archived = false;
                            }
                            screen.request_info(id, Request::SessionInfo { session: id }, cx);
                            screen.refresh_checkout(0, cx);
                        }
                        screen.refresh_catalog(false, cx);
                        screen.refresh_machines(false, cx);
                        None
                    }
                    Ok(Response::Rejected(e)) if e == "Invalid request." => {
                        Some("Update Farcaster on the paired desktop to change sessions.".into())
                    }
                    Ok(Response::Rejected(e)) => Some(e),
                    Err(e) => Some(connection_error(e)),
                    _ => Some("Could not confirm the change.".into()),
                }
                .map(|message| (id, message));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn clear_unavailable_selection(&mut self, cx: &mut Context<Self>) {
        self.capture_draft(cx);
        self.remote.selected = None;
        self.refresh_keyboard_target();
        self.remote.restore_id = None;
        self.remote.history = None;
        self.remote.joining = None;
        self.detach_voice_tail();
        self.detach_prompt_tail();
        self.restore_transcript(None);
        self.remote.error = None;
        self.save();
    }

    fn restore_selection(
        &mut self,
        saved: MachineSessionId,
        mut session: Session,
        cx: &mut Context<Self>,
    ) {
        if saved.machine != session.id.machine || self.machine_id() != Some(saved.machine) {
            return;
        }
        if saved.local < 0 && session.id.local > 0 {
            if self.remote.restore_desktop_draft || self.remote.awaiting_session(saved) {
                self.capture_draft(cx);
                self.move_voice_messages(saved, session.id);
                self.drafts
                    .promote(&saved.local.to_string(), session.id.local.to_string());
            } else {
                session = new_chat(session);
            }
        }
        self.remote.restore_id = None;
        self.activate_session(session, cx);
    }

    pub(crate) fn select_session(
        &mut self,
        id: MachineSessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.switch_machine(&id.machine.to_string(), window, cx) {
            return;
        }
        self.close_overlays(window, cx);
        self.remote.restore_id = None;
        if let Some(session) = self
            .remote
            .sessions
            .rows
            .iter()
            .find(|session| session.id == id)
            .cloned()
        {
            self.switch_draft(id, window, cx);
            self.activate_session(session, cx);
        }
        cx.notify();
    }

    pub(super) fn open_created_chat(
        &mut self,
        client: Arc<Client>,
        session: Session,
        controls: sessions::Controls,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let machine = client.machine();
        if session.id.machine != machine
            || session.id.local >= 0
            || !session.draft
            || !self.activate_machine(&machine.to_string(), window, cx)
        {
            return false;
        }
        if !self.remote.connected() {
            self.remote.connect = None;
            self.remote.connecting = false;
            if let PairingStatus::Paired(peer) = &mut self.pairing
                && let Some(address) = client.lan_address()
            {
                peer.add_address(*address.ip());
            }
            self.remote.client = Some(client);
            self.identify(cx);
            self.upload_voice_parts(cx);
        }
        self.remote.restore_id = None;
        self.switch_draft(session.id, window, cx);
        self.activate_session(session, cx);
        self.remote.controls = controls;
        self.refresh_catalog(false, cx);
        true
    }

    pub(crate) fn set_controls(
        &mut self,
        id: MachineSessionId,
        provider: String,
        model: String,
        effort: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.remote.selected.as_ref().is_some_and(|s| s.id == id) {
            self.request_info(
                id,
                Request::SetControls {
                    session: id,
                    provider,
                    model,
                    effort,
                },
                cx,
            );
        }
    }

    pub(crate) fn stop_run(&mut self, id: MachineSessionId, cx: &mut Context<Self>) {
        if self.remote_selected_key() != Some(id)
            || !self.remote.running
            || !self.remote.controls.can_stop
            || self.remote.stop.is_some()
        {
            return;
        }
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        self.remote.error = None;
        self.remote.stop = Some(cx.spawn(async move |weak, cx| {
            let result = request(client, Request::Stop { session: id }).await;
            let _ = weak.update(cx, |screen, cx| {
                screen.remote.stop = None;
                if screen.remote_selected_key() != Some(id) {
                    return;
                }
                match result {
                    Ok(Response::StopRequested) => {}
                    Ok(Response::Rejected(message)) => screen.remote.error = Some(message),
                    _ => {
                        screen.remote.error = Some("Could not confirm that the run stopped.".into())
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn request_info(&mut self, id: MachineSessionId, message: Request, cx: &mut Context<Self>) {
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        if self.remote.saving_controls == Some(id) {
            return;
        }
        let changing = matches!(&message, Request::SetControls { .. });
        self.remote.saving_controls = changing.then_some(id);
        cx.notify();
        let restoring = self.remote.awaiting_session(id)
            || self.remote.selected.is_none() && self.remote.restore_id == Some(id);
        self.remote.info = Some(cx.spawn(async move |weak, cx| {
            let mut result = request(client.clone(), message).await;
            if restoring && id.local < 0 && matches!(&result, Ok(Response::Rejected(e)) if e == "This session is no longer available.") {
                result = request(client, Request::SessionInfo {session: id.with_local(id.local.saturating_abs())}).await;
            }
            let _ = weak.update(cx, |screen, cx| {
                if screen
                    .remote
                    .selected
                    .as_ref()
                    .map(|s| s.id)
                    .or(screen.remote.restore_id)
                    != Some(id)
                {
                    return;
                }
                screen.remote.saving_controls = None;
                match result {
                    Ok(Response::SessionInfo { session, controls }) if session.id == id || (restoring && id.local < 0 && session.id == id.with_local(id.local.saturating_abs())) => {
                        screen.apply_session_info(id, session, cx);
                        screen.remote.controls = controls;
                    }
                    Ok(Response::Rejected(e)) if changing => {
                        screen.remote.error = Some(e);
                    }
                    Ok(Response::Rejected(e))
                        if e == "Invalid request."
                            || (screen.remote.joining == Some(id)
                                && e == "This session is no longer available.") => {}
                    Ok(Response::Rejected(e))
                        if e == "This session is no longer available."
                            && screen.remote.selected.is_none() =>
                    {
                        screen.remote.restore_id = None;
                        screen.save();
                    }
                    Ok(Response::Rejected(e)) => {
                        log::debug!("Desktop session request declined: {e}")
                    }
                    Err(e) => {
                        log::debug!("Desktop session request failed: {e}");
                        screen.remote.error = Some(connection_error(e));
                        screen.disconnect_remote();
                    }
                    _ => log::debug!("Unexpected session response"),
                }
                cx.notify();
            });
        }));
    }

    fn apply_session_info(
        &mut self,
        id: MachineSessionId,
        session: Session,
        cx: &mut Context<Self>,
    ) {
        if self.remote.restore_id.is_some() || session.id != id {
            self.restore_selection(id, session, cx);
            return;
        }
        let Some(selected) = &mut self.remote.selected else {
            return;
        };
        let awaiting = session.awaiting_session() && !session.archived();
        if selected.archived() != session.archived()
            || selected.awaiting_session() != session.awaiting_session()
        {
            selected.sidebar = session.sidebar;
        }
        // Submitted drafts have no transcript to follow until the desktop
        // promotes them to a positive session ID.
        if awaiting {
            self.remote.follow = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
                let _ = weak.update(cx, |screen, cx| {
                    if screen.remote.awaiting_session(id) {
                        screen.request_info(id, Request::SessionInfo { session: id }, cx);
                    }
                });
            }));
        }
    }

    fn switch_draft(&mut self, id: MachineSessionId, window: &mut Window, cx: &mut Context<Self>) {
        let target = id.local.to_string();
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
        if self.machine_id() != Some(session.id.machine) {
            return;
        }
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
        self.remote.controls = Default::default();
        self.remote.stop = None;
        self.remote.selected = Some(session);
        self.remote.checkout = Default::default();
        self.refresh_checkout(0, cx);
        self.refresh_keyboard_target();
        self.remote.error = None;
        self.restore_transcript(Some(id));
        self.sync_local_messages();
        self.start_follow(id, cx);
        self.request_info(id, Request::SessionInfo { session: id }, cx);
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
                question: self.remote.question.take(),
                question_form: self.question_form.take().filter(|form| !form.sending),
                context_percent: self.remote.context_percent,
                running: self.remote.running,
                status: self.remote.status,
                queued: self.remote.queued,
                steering: self.remote.steering,
            },
            |cached| cached.id == id,
        );
    }

    fn restore_transcript(&mut self, id: Option<MachineSessionId>) {
        let cached = self
            .remote
            .residents
            .iter()
            .position(|entry| Some(entry.id) == id);
        if let Some(cached) = cached.and_then(|index| self.remote.residents.remove(index)) {
            cached.list.move_layout_to(&self.rows);
            self.remote.revision = Some(cached.revision);
            self.remote.rows = cached.items;
            self.remote.first = cached.first;
            self.question_form = cached.question_form;
            self.remote.question = cached.question;
            self.remote.context_percent = cached.context_percent;
            self.remote.running = cached.running;
            self.remote.status = cached.status;
            self.remote.steering = cached.steering;
            self.remote.queued = cached.queued;
            self.transcript_rows = cached.rows;
            self.expanded = cached.expanded;
        } else {
            self.remote.revision = None;
            self.remote.rows = Arc::default();
            self.remote.first = 0;
            self.question_form = None;
            self.remote.question = None;
            self.remote.context_percent = None;
            self.remote.running = false;
            self.remote.status = None;
            self.remote.steering = 0;
            self.remote.queued = 0;
            self.expanded.clear();
            self.transcript_rows.reset(&[], 0, &self.rows);
        }
    }

    fn start_follow(&mut self, id: MachineSessionId, cx: &mut Context<Self>) {
        if id.local < 1 {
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
                let result = history::read(&client, id, None, revision).await;
                let updated = weak.update(cx, |screen, cx| {
                    if screen.remote.selected.as_ref().map(|session| session.id) != Some(id) {
                        return false;
                    }
                    match result {
                        Ok(TranscriptRead::Page(current, page)) => {
                            if screen.remote.joining == Some(id) {
                                screen.remote.joining = None;
                                screen.request_info(id, Request::SessionInfo { session: id }, cx);
                            }
                            revision = Some(current);
                            screen.remote.revision = Some(current);
                            running = page.running;
                            screen.apply_tail(page);
                            screen.sync_local_messages();
                            cx.notify();
                            true
                        }
                        Ok(TranscriptRead::Resident(_)) => true,
                        Ok(TranscriptRead::Missing) | Err(RemoteFailure::Rejected(_))
                            if screen.remote.joining == Some(id) && attempts < 20 =>
                        {
                            attempts += 1;
                            true
                        }
                        Ok(TranscriptRead::Missing) => {
                            screen.clear_unavailable_selection(cx);
                            screen.refresh_catalog(false, cx);
                            cx.notify();
                            false
                        }
                        Err(error) => {
                            screen.handle_remote_error(error);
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
            let result = history::read(&client, id, Some(before), None).await;
            let _ = weak.update(cx, |screen, cx| {
                if screen.remote.selected.as_ref().map(|session| session.id) != Some(id) {
                    return;
                }
                screen.remote.history = None;
                match result {
                    Ok(TranscriptRead::Page(_, page))
                        if screen.remote.first == before
                            && !page.rows.is_empty()
                            && page.first + page.rows.len() == before =>
                    {
                        Arc::make_mut(&mut screen.remote.rows)
                            .splice(0..0, page.rows.into_iter().map(history::item));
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
                        screen.sync_local_messages();
                    }
                    Ok(TranscriptRead::Page(..) | TranscriptRead::Resident(_)) => {
                        screen.remote.history_failed_at = Some(before)
                    }
                    Ok(TranscriptRead::Missing) => {
                        screen.remote.history_failed_at = Some(before);
                        screen.remote.error = Some("This session is no longer available.".into());
                    }
                    Err(error) => {
                        screen.remote.history_failed_at = Some(before);
                        screen.handle_remote_error(error);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn apply_tail(&mut self, page: Transcript) {
        let previous_status = self.remote.transcript_status();
        self.remote.question = page.question;
        self.remote.context_percent = page.context_percent;
        self.remote.running = page.running;
        self.remote.status = page.status;
        let status_changed = self.remote.transcript_status() != previous_status;
        self.remote.queued = page.queued as usize;
        self.remote.steering = page.steering as usize;
        let old_first = self.remote.first;
        let rows = Arc::make_mut(&mut self.remote.rows);
        let old_len = rows.len();
        let changed = page.total - page.rows.len();
        if changed == page.first || changed < old_first || changed > old_first + old_len {
            self.remote.first = changed;
            *rows = page.rows.into_iter().map(history::item).collect();
            self.transcript_rows.reset(rows, changed, &self.rows);
            self.voice.tail.clear();
            self.remote.prompting_tail.clear();
            self.expanded.clear();
            return;
        }
        let dirty = changed - old_first;
        rows.truncate(dirty);
        rows.extend(page.rows.into_iter().map(history::item));
        if dirty < old_len || rows.len() != old_len {
            self.transcript_rows
                .update_tail(rows, old_first, old_first + dirty, &self.rows);
        }
        if status_changed {
            let len = self.rows.item_count();
            self.rows.remeasure_items(len.saturating_sub(1)..len);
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

    fn sync_local_messages(&mut self) {
        if self.sync_voice_rows() {
            self.save_voice_messages();
        }
        self.sync_pending_prompts();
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
        session: MachineSessionId,
        mode: Delivery,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.queue_composer(session, mode, None, window, cx);
    }

    pub(super) fn queue_composer(
        &mut self,
        session: MachineSessionId,
        mode: Delivery,
        project: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(client) = self.remote.client.clone() else {
            return false;
        };
        let Some(selected) = self
            .remote
            .selected
            .as_ref()
            .filter(|s| s.id == session && s.can_edit())
        else {
            return false;
        };
        let target = selected.submission_target();
        let text = self.composer.read(cx).value().to_string();
        let attachment = self
            .draft_attachment
            .as_ref()
            .map(|attachment| attachment.upload.clone());
        if self.remote.saving_controls == Some(session)
            || self.remote.starting_chat(session)
            || self.voice_starting_chat(session)
            || (text.trim().is_empty() && attachment.is_none())
        {
            return false;
        }
        if text.len() > sessions::MAX_PROMPT_BYTES {
            self.remote.submission_error =
                Some((session, "Enter a message of up to 32 KB.".into()));
            cx.notify();
            return false;
        }
        let id = match sessions::submission_id() {
            Ok(id) => id,
            Err(error) => {
                self.remote.submission_error = Some((session, error.to_string()));
                cx.notify();
                return false;
            }
        };
        self.remote.submission_error = None;
        self.remote.error = None;
        let saved = SavedPrompt {
            id,
            session: SavedSession::Qualified(session),
            text: text.clone(),
            attachment: attachment.clone(),
            error: None,
        };
        let Some(pending) = saved.into_pending(client.machine()) else {
            return false;
        };
        self.remote.pending.push(pending);
        if let Some(key) = project {
            self.finish_project_handoff(key, session.machine, cx);
        }
        self.sync_pending_prompts();
        self.clear_composer(window, cx);
        self.rows.scroll_to_end();
        self.remote.outbox.push_back(PromptSubmission {
            target,
            client,
            session,
            id,
            mode,
            text,
            attachment,
        });
        self.save();
        self.send_next_prompt(window, cx);
        cx.notify();
        true
    }

    fn send_next_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.sending_session.is_some() {
            return;
        }
        let Some(PromptSubmission {
            target,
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
        // Keep the pending submission recoverable if the app stops during delivery.
        let saved = self.checkpoint_writer.as_ref().map(|writer| writer.flush());
        self.remote.send = Some(cx.spawn_in(window, async move |weak, cx| {
            let has_attachment = attachment.is_some();
            let message = match attachment {
                Some(Upload::Image(image)) => Request::ImagePrompt {
                    session: target,
                    id,
                    mode,
                    text,
                    new_chat: session.local < 0,
                    image,
                },
                Some(Upload::File(file)) => Request::FilePrompt {
                    session: target,
                    id,
                    mode,
                    text,
                    new_chat: session.local < 0,
                    file,
                },
                None if session.local < 0 => Request::StartChat {
                    from: target,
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
            let result = if let Some(saved) = saved
                && saved.wait().await.is_err()
            {
                Ok(Response::Rejected(
                    "Could not save this message on the phone.".into(),
                ))
            } else {
                request(client, message).await
            };
            let _ = weak.update_in(cx, |screen, window, cx| {
                if screen.machine_id() != Some(session.machine) {
                    return;
                }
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
                        } else if error == "Invalid request." && session.local < 0 {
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

    fn handle_remote_error(&mut self, failure: RemoteFailure) {
        match failure {
            RemoteFailure::Rejected(message) => {
                self.remote.error = Some(if message == "This transcript page is too large." {
                    "Update Farcaster on the paired device to load this transcript.".into()
                } else {
                    message
                })
            }
            RemoteFailure::Connection(error) => {
                self.remote.error = Some(connection_error(error));
                self.disconnect_remote();
            }
            RemoteFailure::Unexpected => {
                self.remote.error =
                    Some("The paired device sent an unexpected response.".to_owned())
            }
        }
    }

    pub(super) fn clear_remote(&mut self) {
        self.remote = Remote::default();
        self.refresh_keyboard_target();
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
        from: MachineSessionId,
        session: Session,
        cx: &mut Context<Self>,
    ) {
        if from.machine != session.id.machine || self.machine_id() != Some(from.machine) {
            return;
        }
        let selected = self.remote_selected_key() == Some(from);
        if from.local < 0 {
            if selected {
                self.capture_draft(cx);
            }
            self.move_voice_messages(from, session.id);
            self.drafts
                .promote(&from.local.to_string(), session.id.local.to_string());
        }
        if selected {
            self.remote.joining = Some(session.id);
            self.activate_session(session, cx);
        }
        self.refresh_catalog(false, cx);
    }
}

pub(super) fn new_chat(mut source: Session) -> Session {
    source.sidebar = None;
    source.id = source.id.with_local(-source.id.local);
    source.title = "New chat".to_owned();
    source.preview.clear();
    source.running = false;
    source
}

pub(super) use farcaster_mobile_core::remote::request;

#[cfg(test)]
#[path = "remote_tests.rs"]
mod tests;

pub(super) fn connection_error(error: Error) -> String {
    match error {
        Error::Connection | Error::Timeout => {
            "Could not reach the paired device. Open Farcaster there and check the local network."
                .to_owned()
        }
        other => other.to_string(),
    }
}
