mod checkout;
mod machines;
mod relay;
mod relay_control;
pub(in crate::app) mod relay_management;
mod setup;
pub(in crate::app) use machines::{
    cache_machine_data, fetch_relay_offer, machines_revision, request_machine, save_machine,
    saved_machines, set_machine_address, verify_relay_offer,
};
pub(in crate::app) use relay::RelayDevice;
pub(in crate::app) use relay::{
    DevicePairing, RelayAccess, offered_relay, saved_relay_url, share_relay,
};
pub(in crate::app) use relay_control::{DeviceRoute, RelayStatus};
use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{self, Write},
    net::SocketAddrV4,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use crate::{
    agents::Backend, protocol::Model, sessions::DraftSession, storage::SessionControlSelection,
};
use farcaster_conversation::transcript_loading::TranscriptRead;
use farcaster_conversation::{ConversationState, TranscriptKind};
use farcaster_pairing::{
    DeviceId, DeviceKey, Error, Peer, RelayUrl,
    sessions::{
        self as link, CATALOG_PAGE_SIZE, Delivery, MAX_PROMPT_BYTES, Request, Response, Session,
        TRANSCRIPT_PAGE_SIZE, Transcript, Upload,
    },
};
use gpui::{Context, Task};
use netdev::interface::types::InterfaceType;
use sha2::{Digest as _, Sha256};

use crate::{
    app::{FarcasterApp, persistence, project::trust},
    projects::StartupTrust,
    protocol::{PromptImage, PromptMode},
    runtime::{HarnessAccessMode, RuntimeCommand, RuntimeSnapshot, TaskSettings},
    sessions::SessionSummary,
    storage::{TranscriptSession, TranscriptStamp},
};

type Reply = async_channel::Sender<Response>;
type Envelope = (DeviceId, RequestOrigin, Request, Reply);
#[derive(Default)]
struct SavedDisplay {
    document: Mutex<Option<(TranscriptStamp, Arc<ConversationState>)>>,
    pages: link::TranscriptCache,
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum RequestOrigin {
    Lan,
    Relay(RelayUrl, relay_control::RelayControl),
}

#[derive(Default)]
pub(super) struct MobileSessions {
    window: Option<gpui::AnyWindowHandle>,
    listener: relay::DeviceListener,
    requests: Option<async_channel::Sender<Envelope>>,
    dispatcher: Option<Task<()>>,
    saved_display: Arc<SavedDisplay>,
    pub(in crate::app) archives: HashMap<u64, async_channel::Sender<Result<(), String>>>,
    pending: HashMap<String, (Reply, Option<Session>)>,
    recent: VecDeque<String>,
    relay_status: RelayStatus,
    relay_popover_open: bool,
    relay_devices: Vec<RelayDevice>,
    relay_status_task: Option<Task<()>>,
    relay_update_task: Option<Task<()>>,
    voice_cleanup_task: Option<Task<()>>,
}

impl MobileSessions {
    pub(super) fn for_window(window: gpui::AnyWindowHandle) -> Self {
        Self {
            window: Some(window),
            ..Self::default()
        }
    }
}

impl FarcasterApp {
    pub(super) fn restore_mobile_sessions(&mut self, cx: &mut Context<Self>) {
        self.refresh_device_listener(cx);
        self.watch_relay_status(cx);
        self.mobile_sessions.relay_update_task = Some(cx.spawn(async move |entity, cx| {
            loop {
                if let Some(tag) = relay_management::pending_update_notice().await {
                    if entity.update(cx, |app, cx| {
                        app.extensions.active.push_notification(
                            "relay-update".into(), format!("Relay {tag} is available. Open Settings → Connections to upgrade."),
                            crate::protocol::NotifyTone::Info,
                        );
                        app.sync_notification_expiries(cx);
                        cx.notify();
                    }).is_err() { break; }
                }
                cx.background_executor().timer(Duration::from_secs(24 * 3600)).await;
            }
        }));

        let executor = cx.background_executor().clone();
        self.mobile_sessions.voice_cleanup_task = Some(executor.clone().spawn(async move {
            loop {
                if let Err(error) = directory().and_then(|base| prune_voice_recordings(&base)) {
                    zlog::warn!("Could not clean up expired paired-device recordings: {error}");
                }
                executor.timer(Duration::from_secs(3600)).await;
            }
        }));
    }

    fn session_requests(&mut self, cx: &mut Context<Self>) -> async_channel::Sender<Envelope> {
        if let Some(requests) = &self.mobile_sessions.requests {
            return requests.clone();
        }
        let (requests, incoming) = async_channel::bounded::<Envelope>(32);
        self.mobile_sessions.requests = Some(requests.clone());
        self.mobile_sessions.dispatcher = Some(cx.spawn(async move |weak, cx| {
            while let Ok((device, origin, request, reply)) = incoming.recv().await {
                let Ok(base) = directory() else {
                    let _ = reply.try_send(reject("Could not read the desktop pairing."));
                    continue;
                };
                if !paired(&base, device) {
                    let _ = reply.try_send(reject("This device is no longer paired."));
                    continue;
                }
                let Ok(work) = weak.update(cx, |app, cx| {
                    if let RequestOrigin::Relay(url, control) = &origin {
                        if relay_control::peer_paused(&base, device) {
                            return Work::Ready(reject(
                                "The desktop paused relay access for this device.",
                            ));
                        }
                        if !control.is_current()
                            || !saved_relay_url().is_ok_and(|saved| saved.as_ref() == Some(url))
                        {
                            return Work::Ready(reject("The desktop changed its relay settings."));
                        }
                        control.note_activity(url);
                    }
                    let route = match origin {
                        RequestOrigin::Lan => DeviceRoute::Direct,
                        RequestOrigin::Relay(..) => DeviceRoute::Relay,
                    };
                    let _ = relay_control::note_peer_activity(&base, device, route);
                    app.refresh_relay_status(cx);
                    app.prepare_mobile_request(device, request, cx)
                }) else {
                    break;
                };
                cx.background_executor()
                    .spawn(async move {
                        let _ = reply.send(work.finish().await).await;
                    })
                    .detach();
            }
        }));
        requests
    }

    fn prepare_mobile_request(
        &mut self,
        device: DeviceId,
        request: Request,
        cx: &mut Context<Self>,
    ) -> Work {
        match request {
            Request::RelayOffer => Work::Ready(match relay::offered_relay(device) {
                Ok(url) => Response::RelayOffer(url),
                Err(error) => reject(&error.to_string()),
            }),
            Request::Identify { name } => {
                Work::Ready(match save_device_name(&format!("name-{device}"), &name) {
                    Ok(()) => Response::Identified,
                    Err(e) => reject(&e.to_string()),
                })
            }
            Request::NewDraft { from } => {
                let source = from.and_then(|id| self.mobile_target(id));
                let (project, harness, profile) = match source {
                    Some(target) => (target.project, Some(target.harness), target.profile),
                    None if from.is_none() => (
                        self.workspace_project(),
                        self.active_harness().or(self.sessions.preferred_harness),
                        self.active_profile_id(),
                    ),
                    None => return Work::Ready(reject(UNAVAILABLE)),
                };
                self.new_mobile_draft(project, harness, profile, cx)
            }
            Request::Projects => {
                let projects = super::navigation::projects_by_recency(
                    &self.project.registered,
                    &self.sessions.all,
                );
                Work::Projects(projects)
            }
            Request::ProjectCheckouts => Work::ProjectCheckouts(self.project_catalog_paths()),
            Request::ProjectGitStatus { project } => Work::ProjectGitStatus {
                paths: self.project_catalog_paths(),
                project,
            },
            Request::SetupChat { project, setup } => self
                .setup_mobile_chat(device, project, setup, cx)
                .unwrap_or_else(|e| Work::Ready(Response::Rejected(e))),
            Request::NewProjectDraft { project } => {
                let Some(path) = self
                    .project
                    .registered
                    .iter()
                    .find(|path| mobile_project_id(path) == project)
                    .filter(|path| path.is_dir())
                    .cloned()
                else {
                    return Work::Ready(reject("This project is no longer available."));
                };
                let (harness, profile) = if self.sessions.preferred_harness.is_some() {
                    (
                        self.sessions.preferred_harness,
                        self.sessions.preferred_profile_id.clone(),
                    )
                } else {
                    (self.active_harness(), self.active_profile_id())
                };
                self.new_mobile_draft(path, harness, profile, cx)
            }
            Request::Checkout { session, query } => {
                let Some(target) = self.mobile_target(session) else {
                    return Work::Ready(reject(UNAVAILABLE));
                };
                Work::Checkout {
                    preference: self.project.repository.project_preference(&target.project),
                    project: target.project,
                    query,
                }
            }
            Request::ComposerDraft { session, change } => {
                self.mobile_composer_draft(session, change, cx)
            }
            Request::SessionInfo { session } => self.mobile_controls(session, None),
            Request::Archive { session } => self.archive_mobile_session(session, cx),
            Request::SetControls {
                session,
                provider,
                model,
                effort,
            } => self.mobile_controls(session, Some((provider, model, effort))),
            Request::Catalog { query, offset } => {
                if query.len() > 1024 {
                    return Work::Ready(reject("Search is too long."));
                }
                let query = query.to_lowercase();
                let drafts = self
                    .sessions
                    .drafts
                    .iter()
                    .filter(|draft| {
                        draft.app_session_id > 0 && !draft.archived && draft.can_change_project()
                    })
                    .filter_map(MobileTarget::draft)
                    .map(|target| (target.info, target.project, Arc::<str>::from("")));
                let waiting = super::session::status::roots_waiting_for_active_descendants(
                    &self.sessions.all,
                    &self.activity.agents,
                );
                let sessions = self
                    .sessions
                    .all
                    .roots()
                    .filter(|session| session.app_session_id > 0 && !session.archived)
                    .map(|row| {
                        (
                            Session {
                                status: Some(
                                    self.rail_row_status(row, waiting.contains(&row.catalog_key())),
                                ),
                                ..session_summary(row)
                            },
                            row.project.clone(),
                            row.search.clone(),
                        )
                    });
                Work::Catalog {
                    rows: drafts.chain(sessions).collect(),
                    query,
                    offset,
                }
            }
            Request::Transcript {
                session,
                before,
                revision,
            } => {
                let Some(session) = self.mobile_session(session) else {
                    return Work::Ready(reject("This session is no longer available."));
                };
                let status = self.rail_row_status(session, false);
                let session = session.clone();
                let (reply, snapshots) = async_channel::bounded(1);
                let _ = self.runtime.send(RuntimeCommand::InspectSession {
                    session: Box::new(session.clone()),
                    reply,
                });
                Work::Transcript {
                    session: Box::new(session),
                    saved_display: self.mobile_sessions.saved_display.clone(),
                    snapshots,
                    status,
                    before,
                    revision,
                }
            }
            Request::AnswerQuestions { session, response } => {
                let Some(session) = self.mobile_session(session) else {
                    return Work::Ready(reject(UNAVAILABLE));
                };
                let (reply, result) = async_channel::bounded(1);
                if self
                    .runtime
                    .send(RuntimeCommand::AnswerSessionQuestions {
                        session: Box::new(session.clone()),
                        response,
                        reply,
                    })
                    .is_err()
                {
                    return Work::Ready(reject("Could not send the answer."));
                }
                Work::Answer(result)
            }
            Request::Stop { session } => {
                let Some(session) = self.mobile_session(session) else {
                    return Work::Ready(reject(UNAVAILABLE));
                };
                let (reply, result) = async_channel::bounded(1);
                if self
                    .runtime
                    .send(RuntimeCommand::StopSessionTurn {
                        session: Box::new(session.clone()),
                        reply,
                    })
                    .is_err()
                {
                    return Work::Ready(reject("Could not stop this run."));
                }
                Work::Stop(result)
            }
            Request::Prompt {
                session,
                id,
                mode,
                text,
            } => self.prepare_mobile_submission(session, (device, id), mode, text, false, []),
            Request::StartChat { from, id, text } => {
                self.prepare_mobile_submission(from, (device, id), Delivery::Queue, text, true, [])
            }
            Request::ImagePrompt {
                session,
                id,
                mode,
                text,
                new_chat,
                image,
            } => self.prepare_mobile_submission(
                session,
                (device, id),
                mode,
                text,
                new_chat,
                [Upload::Image(image)],
            ),
            Request::FilePrompt {
                session,
                id,
                mode,
                text,
                new_chat,
                file,
            } => self.prepare_mobile_submission(
                session,
                (device, id),
                mode,
                text,
                new_chat,
                [Upload::File(file)],
            ),
            Request::CheckAttachments => Work::Ready(Response::AttachmentsSupported),
            Request::AttachmentsPrompt {
                session,
                id,
                mode,
                text,
                new_chat,
                attachments,
            } => self.prepare_mobile_submission(
                session,
                (device, id),
                mode,
                text,
                new_chat,
                attachments,
            ),
            Request::SaveVoicePart { id, index, pcm } => Work::VoicePart {
                device,
                id,
                index,
                pcm: Some(pcm),
            },
            Request::TranscribeVoicePart { id, index } => Work::VoicePart {
                device,
                id,
                index,
                pcm: None,
            },
            Request::Dictate { pcm } if pcm.is_empty() => Work::CheckDictation,
            Request::Dictate { pcm } => link::decode_dictation(&pcm).map_or_else(
                || Work::Ready(reject("The phone sent an invalid recording.")),
                Work::Dictation,
            ),
        }
    }

    fn mobile_draft(&self, id: i64) -> Option<&DraftSession> {
        self.sessions
            .drafts
            .iter()
            .find(|d| id > 0 && d.app_session_id == id && !d.archived && d.can_change_project())
    }

    fn new_mobile_draft(
        &mut self,
        project: PathBuf,
        harness: Option<Backend>,
        profile: Option<String>,
        cx: &mut Context<Self>,
    ) -> Work {
        let Some(harness) = harness else {
            return Work::Ready(reject("Select a backend on the desktop."));
        };
        let draft = super::session::draft_store::new(project, Some(harness), profile);
        match self.save_mobile_draft(draft) {
            Ok(draft) => {
                self.invalidate_active_rail_rows(cx);
                self.mobile_controls(-draft.app_session_id, None)
            }
            Err(error) => Work::Ready(reject(&error)),
        }
    }

    fn save_mobile_draft(&mut self, mut draft: DraftSession) -> Result<DraftSession, String> {
        let id = self
            .sessions
            .writer
            .save_draft_before_handoff(draft.clone())?;
        self.sessions.drafts.insert(0, draft.clone());
        self.adopt_draft_identity(draft.id.clone(), id);
        draft.app_session_id = id.get();
        Ok(draft)
    }

    fn mobile_composer_draft(
        &mut self,
        session: i64,
        change: Option<link::DraftEdit>,
        cx: &mut Context<Self>,
    ) -> Work {
        let Some(row) = self.mobile_session(session) else {
            return Work::Ready(reject(UNAVAILABLE));
        };
        let buffer = crate::sessions::session_buffer(row.harness, &row.path);
        if change
            .as_ref()
            .is_some_and(|edit| edit.text.len() > MAX_PROMPT_BYTES)
        {
            return Work::Ready(reject("Draft is too long to sync."));
        }
        let current = self.composer.sessions.current_buffer() == buffer;
        if current {
            if self.composer.pending_restore.is_some() {
                return Work::Ready(reject("The composer is switching chats."));
            }
            self.capture_composer_text(cx);
        }
        let edit = change
            .as_ref()
            .map(|edit| (edit.revision.as_str(), edit.text.as_str()));
        let (revision, text, changed) = self.composer.sessions.sync_text(&buffer, edit);
        if text.len() > MAX_PROMPT_BYTES {
            return Work::Ready(reject("Draft is too long to sync."));
        }
        if changed && current {
            let input = self.composer.input.clone();
            let Some(handle) = self.mobile_sessions.window else {
                return Work::Ready(reject(UNAVAILABLE));
            };
            if handle
                .update(cx, |_, window, cx| {
                    input.update(cx, |input, cx| {
                        input.set_value(text.clone(), window, cx);
                        input.set_selected_range(text.len()..text.len(), cx);
                    })
                })
                .is_err()
            {
                return Work::Ready(reject(UNAVAILABLE));
            }
            cx.notify();
        }
        let response = Response::ComposerDraft(link::DraftEdit { revision, text });
        if change.is_none() {
            return Work::Ready(response);
        }
        let flush = self.composer.sessions.flush();
        let (sender, receiver) = async_channel::bounded(1);
        cx.spawn(async move |_, _| {
            let result = flush.await.map_or_else(Response::Rejected, |()| response);
            let _ = sender.send(result).await;
        })
        .detach();
        Work::Launch(receiver)
    }

    fn mobile_target(&self, id: i64) -> Option<MobileTarget> {
        if id < 0 {
            MobileTarget::draft(self.mobile_draft(id.checked_neg()?)?)
        } else {
            self.mobile_session(id).map(MobileTarget::session)
        }
    }

    fn mobile_access_mode(
        &self,
        target: &MobileTarget,
        row: Option<&SessionSummary>,
    ) -> HarnessAccessMode {
        if let Some(row) = row
            && self.snapshot.selected_session.as_ref() == Some(&row.path)
            && self.snapshot.matches_catalog_row(&self.sessions.all, row)
        {
            return self.snapshot.access_mode;
        }
        if let Some(mode) = row.and_then(|row| {
            persistence::open()
                .ok()?
                .session_access_mode_for_backend(&row.path, Some(row.harness))
                .ok()
                .flatten()
        }) {
            return mode;
        }
        persistence::open()
            .and_then(|s| s.load_session_control_defaults())
            .ok()
            .and_then(|v| {
                v.into_iter()
                    .find(|e| e.harness == target.harness && e.profile_id == target.profile)
            })
            .and_then(|e| e.access_mode)
            .unwrap_or_default()
    }

    fn mobile_controls(&self, id: i64, change: Option<(String, String, Option<String>)>) -> Work {
        let Some(target) = self.mobile_target(id) else {
            return Work::Ready(reject(UNAVAILABLE));
        };
        let row = self.mobile_session(id);
        let catalog = setup::known_mobile_catalog(
            &self.snapshot,
            &target.project,
            target.harness,
            target.profile.as_deref(),
            (id < 0)
                .then(|| {
                    setup::mobile_launch_config(
                        self.settings.harness_profiles.clone(),
                        target.profile.clone(),
                    )
                    .ok()
                })
                .flatten()
                .as_ref(),
        );
        let mode = self.mobile_access_mode(&target, row);
        let mut choices = link::Controls {
            can_stop: row.is_some(),
            composer_drafts: row.is_some(),
            ..Default::default()
        };
        let Some(app_id) = id
            .checked_abs()
            .and_then(crate::sessions::AppSessionId::new)
        else {
            return Work::Ready(reject(UNAVAILABLE));
        };
        let saved =
            match saved_controls(app_id.get(), row.and_then(|row| row.thinking_level.clone())) {
                Ok(v) => v,
                Err(e) => return Work::Ready(reject(&e)),
            };
        choices.selected = saved
            .0
            .as_ref()
            .map(|m| (m.provider.clone(), m.id.clone()))
            .or_else(|| row.and_then(|r| r.model.clone()));
        choices.effort = saved.1;
        if let Some(row) = row
            && self.snapshot.selected_session.as_ref() == Some(&row.path)
            && self.snapshot.matches_catalog_row(&self.sessions.all, row)
        {
            let identity = self.snapshot.session_identity();
            if let Some(model) = identity.model {
                let selected = (model.provider.clone(), model.id.clone());
                if identity.effort.is_some() || choices.selected.as_ref() != Some(&selected) {
                    choices.effort = identity.effort.map(str::to_owned);
                }
                choices.selected = Some(selected);
            }
        }
        choices.models = setup::model_choices(&catalog, target.harness, mode, id < 0);
        if let Some((provider, model, effort)) = change {
            if !target.trusted() {
                return Work::Ready(reject("Approve project access on the desktop first."));
            }
            if !choices.allows(&provider, &model, &effort) {
                return Work::Ready(reject("This choice is no longer available."));
            }
            let Some(model) = catalog
                .models
                .into_iter()
                .find(|m| m.provider == provider && m.id == model)
            else {
                return Work::Ready(reject("This choice is no longer available."));
            };
            choices.selected = Some((model.provider.clone(), model.id.clone()));
            choices.effort = effort.clone();
            if let Some(row) = row {
                let (reply, result) = async_channel::bounded(1);
                let _ = self.runtime.send(RuntimeCommand::ApplySessionControls {
                    session: Box::new(row.clone()),
                    model,
                    effort,
                    reply,
                });
                return Work::Controls(
                    result,
                    Response::SessionInfo {
                        session: target.info,
                        controls: choices,
                    },
                );
            }
            if let Err(error) = persistence::open()
                .and_then(|mut s| s.save_app_session_controls(app_id, &model, effort))
            {
                return Work::Ready(reject(&error));
            }
        }
        Work::Ready(Response::SessionInfo {
            session: target.info,
            controls: choices,
        })
    }

    fn archive_mobile_session(&mut self, id: i64, cx: &mut Context<Self>) -> Work {
        let Some(row) = self.mobile_session(id) else {
            return Work::Ready(reject(UNAVAILABLE));
        };
        if super::session::activity::session_row_family_has_active_work(
            &self.sessions.all,
            Some(row),
            &row.path,
            &self.activity.run_statuses,
            &self.activity.agents,
            &self.snapshot,
            &self.composer.pending_submissions,
        ) {
            return Work::Ready(reject(
                "This chat has active work. Stop it before archiving.",
            ));
        }
        let Some(id) = crate::sessions::AppSessionId::new(id) else {
            return Work::Ready(reject(UNAVAILABLE));
        };
        match self.queue_archive_write(
            crate::runtime::ArchiveTarget::App(id),
            false,
            true,
            None,
            cx,
        ) {
            Ok(sequence) => {
                let (reply, result) = async_channel::bounded(1);
                self.mobile_sessions.archives.insert(sequence, reply);
                Work::Controls(result, Response::Archived)
            }
            Err(error) => Work::Ready(reject(&error)),
        }
    }

    fn mobile_session(&self, id: i64) -> Option<&SessionSummary> {
        self.sessions
            .all
            .by_app_id(id)
            .filter(|session| id > 0 && !session.archived && self.sessions.all.is_root_row(session))
    }

    fn prepare_mobile_submission<const N: usize>(
        &mut self,
        id: i64,
        (device, nonce): (DeviceId, [u8; 16]),
        mode: Delivery,
        text: String,
        new_chat: bool,
        attachments: [Upload; N],
    ) -> Work {
        if (text.trim().is_empty() && attachments.is_empty()) || text.len() > MAX_PROMPT_BYTES {
            return Work::Ready(reject("Enter a message of up to 32 KB."));
        }
        let draft = new_chat
            .then(|| self.mobile_draft(id.saturating_abs()).cloned())
            .flatten();
        let source = self.mobile_session(id).cloned();
        let Some(target) = draft
            .as_ref()
            .and_then(MobileTarget::draft)
            .or_else(|| source.as_ref().map(MobileTarget::session))
        else {
            return Work::Ready(reject("This session is no longer available."));
        };
        if !target.trusted() {
            return Work::Ready(reject(
                "Approve this project's access on the desktop before sending.",
            ));
        }
        let submission_id = link::submission_key(nonce);
        self.mobile_sessions
            .pending
            .retain(|_, (reply, _)| !reply.is_closed());
        if self.mobile_sessions.pending.contains_key(&submission_id)
            || self.mobile_sessions.recent.contains(&submission_id)
        {
            return Work::Ready(reject("This message has already been submitted."));
        }
        let mut images = Vec::new();
        let mut files = Vec::new();
        for attachment in attachments {
            match attachment {
                Upload::Image(image) => {
                    let Some(bytes) = image.bytes() else {
                        return Work::Ready(reject("The phone sent an invalid image."));
                    };
                    let reader = image::ImageReader::with_format(
                        io::Cursor::new(&bytes),
                        image::ImageFormat::Jpeg,
                    );
                    if !reader.into_dimensions().is_ok_and(|(width, height)| {
                        (1..=2048).contains(&width) && (1..=2048).contains(&height)
                    }) {
                        return Work::Ready(reject("The phone sent an invalid image."));
                    }
                    images.push(PromptImage::new(image.into_data(), "image/jpeg".into()));
                }
                Upload::File(file) => {
                    let Some(bytes) = file.bytes() else {
                        return Work::Ready(reject("The phone sent an invalid file."));
                    };
                    files.push((file.name().to_owned(), bytes));
                }
            }
        }
        let Ok(text) = super::composer::pastes::append_uploaded_files(text, files) else {
            return Work::Ready(reject("Could not save the files on the paired device."));
        };
        let (reply, receipt) = async_channel::bounded(1);
        let (command, started) = if new_chat {
            let draft = match draft {
                Some(draft) => draft,
                None => match self.save_mobile_draft(super::session::draft_store::new(
                    target.project.clone(),
                    Some(target.harness),
                    target.profile.clone(),
                )) {
                    Ok(draft) => draft,
                    Err(error) => return Work::Ready(reject(&error)),
                },
            };
            if self
                .mobile_sessions
                .pending
                .values()
                .any(|(_, chat)| chat.as_ref().is_some_and(|s| s.id == draft.app_session_id))
            {
                return Work::Ready(reject("This chat is already starting."));
            }
            let (model, effort) = match saved_controls(draft.app_session_id, None) {
                Ok(selection) => selection,
                Err(error) => return Work::Ready(reject(&error)),
            };
            let access_mode = self.mobile_access_mode(&target, None);
            let mut started = target.info;
            started.id = draft.app_session_id;
            started.draft = false;
            started.title = crate::sessions::provisional_session_title(&text)
                .unwrap_or_else(|| "New chat".into());
            started.preview = text.chars().take(160).collect();
            started.running = true;
            (
                RuntimeCommand::StartTask {
                    reuse_idle_draft: true,
                    submission_id: submission_id.clone(),
                    id: draft.id,
                    settings: TaskSettings {
                        project: target.project,
                        harness: Some(target.harness),
                        model,
                        effort,
                        access_mode,
                    },
                    message: text,
                    images,
                },
                Some(started),
            )
        } else {
            let Some(session) = source else {
                return Work::Ready(reject(UNAVAILABLE));
            };
            let mode = match mode {
                Delivery::Steer => PromptMode::Steer,
                Delivery::Queue => PromptMode::FollowUp,
            };
            (
                RuntimeCommand::SendToSession {
                    submission_id: submission_id.clone(),
                    target: crate::sessions::session_target(&session.path),
                    session: Some(session.target()),
                    session_key: Some(session.catalog_key()),
                    project: session.project,
                    message: text,
                    images,
                    mode: Some(mode),
                },
                None,
            )
        };
        if self.runtime.send(command).is_err() {
            return Work::Ready(reject("The desktop could not submit this message."));
        }
        self.mobile_sessions
            .pending
            .insert(submission_id.clone(), (reply, started));
        self.mobile_sessions.recent.push_back(submission_id.clone());
        if self.mobile_sessions.recent.len() > 2048 {
            self.mobile_sessions.recent.pop_front();
        }
        Work::Prompt(PromptDelivery {
            receipt,
            device,
            submission_id,
        })
    }

    pub(super) fn mobile_prompt_result(
        &mut self,
        id: Option<&str>,
        outcome: crate::agents::PromptOutcome,
    ) {
        if let Some((reply, started)) = id.and_then(|id| self.mobile_sessions.pending.remove(id)) {
            use crate::agents::PromptOutcome;
            let response = match outcome {
                PromptOutcome::Accepted => started.map_or(Response::Submitted, |session| {
                    Response::ChatStarted { session }
                }),
                PromptOutcome::DeliveryUnknown => {
                    reject("Delivery is unknown. Check the transcript before sending again.")
                }
                _ => reject("The desktop backend did not accept this message."),
            };
            let _ = reply.try_send(response);
        }
    }
}

async fn serve_lan(
    directory: PathBuf,
    address: SocketAddrV4,
    identity: DeviceKey,
    requests: async_channel::Sender<Envelope>,
) -> Result<(), Error> {
    let listen = async {
        let mut last_error = None;
        loop {
            let directory = directory.clone();
            let dispatcher = requests.clone();
            let result = link::serve(
                identity.clone(),
                address,
                |_| last_error = None,
                move |device| paired(&directory, device),
                move |device, request| {
                    dispatch_request(dispatcher.clone(), device, RequestOrigin::Lan, request)
                },
            )
            .await;
            let Err(error) = result else {
                return;
            };
            let message = error.to_string();
            if last_error.as_ref() != Some(&message) {
                zlog::warn!("Farcaster device connection: {message}");
                last_error = Some(message);
            }
            // A network change can close the endpoint or leave its port briefly busy.
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    tokio::select! {
        _ = requests.closed() => {}
        _ = listen => {}
    }
    Ok(())
}

async fn dispatch_request(
    requests: async_channel::Sender<Envelope>,
    device: DeviceId,
    origin: RequestOrigin,
    request: Request,
) -> Response {
    let (reply, result) = async_channel::bounded(1);
    if requests
        .send((device, origin, request, reply))
        .await
        .is_err()
    {
        return reject("The desktop session window closed.");
    }
    result
        .recv()
        .await
        .unwrap_or_else(|_| reject("The desktop did not finish the request."))
}

fn paired(directory: &Path, device: DeviceId) -> bool {
    let path = directory.join(format!("peer-{device}"));
    fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file())
        && fs::read_to_string(path)
            .ok()
            .and_then(|value| value.trim().parse().ok())
            .is_some_and(|address| Peer::new(device, address).is_ok())
}

pub(in crate::app) fn directory() -> io::Result<PathBuf> {
    let directory = crate::app::paths::data_dir()
        .map_err(io::Error::other)?
        .join("pairing");
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(&directory)?;
    Ok(directory)
}

pub(in crate::app) fn lan_address(port: u16) -> Result<SocketAddrV4, Error> {
    select_lan_address(netdev::get_interfaces(), port)
}

fn select_lan_address(
    interfaces: impl IntoIterator<Item = netdev::Interface>,
    port: u16,
) -> Result<SocketAddrV4, Error> {
    interfaces
        .into_iter()
        .filter(|interface| {
            interface.is_up()
                && interface.is_running()
                && !interface.is_loopback()
                && !["docker", "virbr", "veth", "utun", "tailscale"]
                    .iter()
                    .any(|prefix| interface.name.starts_with(prefix))
                && !interface.name.strip_prefix("br-").is_some_and(|id| {
                    id.len() == 12 && id.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
        })
        .flat_map(|interface| {
            let bridge_name = interface.name.starts_with("br-")
                || interface.name.starts_with("bridge")
                || interface.name.strip_prefix("br").is_some_and(|suffix| {
                    !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
                });
            let preferred = !bridge_name
                && matches!(
                    interface.if_type,
                    InterfaceType::Wireless80211
                        | InterfaceType::Ethernet
                        | InterfaceType::GigabitEthernet
                );
            interface
                .ipv4
                .into_iter()
                .map(move |address| (preferred, address.addr()))
        })
        .filter(|(_, ip)| ip.is_private() || ip.is_link_local())
        .min_by_key(|(preferred, ip)| (ip.is_link_local(), !*preferred))
        .map(|(_, ip)| SocketAddrV4::new(ip, port))
        .ok_or(Error::InvalidAddress)
}

pub(in crate::app) fn machine_name() -> String {
    directory()
        .ok()
        .and_then(|p| fs::read_to_string(p.join("machine-name")).ok())
        .unwrap_or_else(|| {
            gethostname::gethostname()
                .to_string_lossy()
                .chars()
                .take(80)
                .collect()
        })
}

pub(in crate::app) fn peer_name(device: DeviceId) -> Option<String> {
    fs::read_to_string(directory().ok()?.join(format!("name-{device}"))).ok()
}

pub(in crate::app) fn save_device_name(key: &str, name: &str) -> io::Result<()> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Use a machine name of 1–80 characters.",
        ));
    }
    let dir = directory()?;
    let path = dir.join(key);
    if fs::read_to_string(&path).is_ok_and(|old| old == name) {
        return Ok(());
    }
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(name.as_bytes())?;
    file.persist(path)?;
    Ok(())
}

fn save_peer(directory: &Path, peer: &Peer) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    writeln!(file, "{}", peer.address())?;
    file.as_file().sync_all()?;
    file.persist(directory.join(format!("peer-{}", peer.id())))?;
    Ok(())
}

pub(in crate::app) fn saved_peers() -> Vec<Peer> {
    let Ok(base) = crate::app::paths::data_dir() else {
        return Vec::new();
    };
    read_saved_peers(&base.join("pairing")).unwrap_or_default()
}

fn read_saved_peers(base: &Path) -> io::Result<Vec<Peer>> {
    let mut peers = fs::read_dir(base)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            let id = entry
                .file_name()
                .to_str()?
                .strip_prefix("peer-")?
                .parse()
                .ok()?;
            let address = fs::read_to_string(entry.path()).ok()?.trim().parse().ok()?;
            Peer::new(id, address).ok()
        })
        .collect::<Vec<_>>();
    peers.sort_by_key(|peer| peer.address());
    Ok(peers)
}

pub(in crate::app) fn forget_device(device: DeviceId) -> Result<(), Error> {
    let base = directory()?;
    let legacy = if base.join(format!("peer-{device}")).is_file()
        || base.join(format!("machine-{device}")).is_file()
    {
        relay_management::clear_legacy_removals(&base, device)
    } else {
        Ok(())
    };
    let peer = remove_pairing_file(format!("peer-{device}"));
    let machine = machines::remove_machine(device);
    let voice = remove_voice_recording(&base, &base.join("voice").join(device.to_string()));
    peer?;
    machine?;
    remove_pairing_file(format!("relay-offer-{device}"))?;
    remove_pairing_file(format!("relay-paused-{device}"))?;
    remove_pairing_file(format!("peer-route-{device}"))?;
    voice?;
    Ok(legacy?)
}

fn remove_pairing_file(name: String) -> io::Result<()> {
    match fs::remove_file(directory()?.join(name)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

const UNAVAILABLE: &str = "This session is no longer available.";

fn mobile_project_id(path: &Path) -> link::ProjectId {
    let mut hash = Sha256::new();
    hash.update(b"farcaster/mobile-project/v1\0");
    hash.update(path.as_os_str().as_encoded_bytes());
    let digest = hash.finalize();
    let mut id = [0; 16];
    id.copy_from_slice(&digest[..16]);
    link::ProjectId(id)
}

struct MobileTarget {
    info: Session,
    project: PathBuf,
    harness: Backend,
    profile: Option<String>,
}

impl MobileTarget {
    fn draft(draft: &DraftSession) -> Option<Self> {
        let harness = draft.harness?;
        Some(Self {
            info: Session {
                draft: true,
                id: -draft.app_session_id,
                title: "New chat".into(),
                project_uid: None,
                status: None,
                updated_ms: None,
                project: draft
                    .project
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                backend: harness.to_string(),
                preview: String::new(),
                running: false,
            },
            project: draft.project.clone(),
            harness,
            profile: draft.profile_id.clone(),
        })
    }

    fn session(row: &SessionSummary) -> Self {
        Self {
            info: session_summary(row),
            project: row.project.clone(),
            harness: row.harness,
            profile: row.profile_id.clone(),
        }
    }

    fn trusted(&self) -> bool {
        setup::trusted(&self.project, self.harness)
    }
}

fn saved_controls(
    id: i64,
    session_effort: Option<String>,
) -> Result<(Option<Model>, Option<String>), String> {
    let selections = persistence::open()?.load_app_session_controls(id)?;
    Ok(resolve_controls(selections, session_effort))
}

fn resolve_controls(
    selections: Vec<SessionControlSelection>,
    mut effort: Option<String>,
) -> (Option<Model>, Option<String>) {
    let mut model = None;
    for selection in selections {
        match selection {
            SessionControlSelection::Model(m) => model = Some(m),
            SessionControlSelection::Effort(e) => effort = e,
            _ => {}
        }
    }
    (model, effort)
}

fn session_summary(session: &SessionSummary) -> Session {
    Session {
        draft: false,
        id: session.app_session_id,
        title: session.title.chars().take(240).collect(),
        project: session
            .project
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        backend: session.harness.to_string(),
        preview: session.first_user_message.chars().take(160).collect(),
        running: session.is_running,
        project_uid: None,
        status: None,
        updated_ms: session
            .modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .and_then(|time| time.as_millis().try_into().ok()),
    }
}

// Device and message IDs are typed protocol values. A retry can publish the same
// part twice, including concurrently after an acknowledgement is lost.
fn voice_part(dir: &Path, index: u64, pcm: Option<String>) -> io::Result<Response> {
    let path = dir.join(format!("{index}.wav"));
    if let Some(encoded) = pcm {
        let Some(audio) =
            link::decode_dictation(&encoded).filter(|a| a.len() <= link::VOICE_PART_BYTES)
        else {
            return Ok(reject("Invalid voice part."));
        };
        fs::create_dir_all(dir)?;
        let wav = link::pcm_wav(&audio);
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&wav)?;
        tmp.as_file().sync_all()?;
        match tmp.persist_noclobber(&path) {
            Ok(_) => {}
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(&path)? != wav {
                    return Ok(reject("A different voice part already exists."));
                }
            }
            Err(e) => return Err(e.error),
        }
        return Ok(Response::VoicePartSaved);
    }
    let text_path = path.with_extension("txt");
    match fs::read_to_string(&text_path) {
        Ok(text) => return Ok(Response::Dictated { text }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let wav = match fs::read(path) {
        Ok(wav) => wav,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Response::VoicePartMissing),
        Err(e) => return Err(e),
    };
    Ok(match wav.get(link::PCM_WAV_HEADER_BYTES..) {
        Some(audio) => match super::workspace::voice::transcribe_pcm(audio) {
            Ok(text) => {
                let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
                tmp.write_all(text.as_bytes())?;
                tmp.persist(text_path)?;
                Response::Dictated { text }
            }
            Err(e) => reject(&e),
        },
        None => reject("Incomplete voice part on the desktop."),
    })
}

fn lock_voice_storage(base: &Path) -> io::Result<fs::File> {
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(base.join("voice.lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn remove_voice_directory(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn remove_voice_recording(base: &Path, path: &Path) -> io::Result<()> {
    let _lock = lock_voice_storage(base)?;
    remove_voice_directory(path)
}

fn prune_voice_recordings(base: &Path) -> io::Result<()> {
    const RETENTION: Duration = Duration::from_secs(7 * 86400);
    fn directories(path: &Path) -> impl Iterator<Item = fs::DirEntry> + use<> {
        fs::read_dir(path)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
    }
    fn expired(path: &Path) -> bool {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age >= RETENTION))
    }

    let mut result = Ok(());
    for recording in directories(&base.join("voice")).flat_map(|device| directories(&device.path()))
    {
        let path = recording.path();
        if expired(&path) {
            let _lock = lock_voice_storage(base)?;
            if expired(&path) {
                result = result.and(remove_voice_directory(&path));
            }
        }
    }
    result
}

struct PromptDelivery {
    receipt: async_channel::Receiver<Response>,
    device: DeviceId,
    submission_id: String,
}

enum Work {
    Catalog {
        rows: Vec<(Session, PathBuf, Arc<str>)>,
        query: String,
        offset: usize,
    },
    Launch(async_channel::Receiver<Response>),
    Projects(Vec<(PathBuf, Option<u64>)>),
    ProjectCheckouts(Vec<PathBuf>),
    ProjectGitStatus {
        paths: Vec<PathBuf>,
        project: link::ProjectId,
    },
    Checkout {
        project: PathBuf,
        preference: crate::repository::BackendPreference,
        query: link::CheckoutQuery,
    },
    Ready(Response),
    Transcript {
        session: Box<SessionSummary>,
        saved_display: Arc<SavedDisplay>,
        snapshots:
            async_channel::Receiver<(Option<Arc<RuntimeSnapshot>>, Option<link::QuestionRequest>)>,
        status: crate::runtime::RunStatus,
        before: Option<usize>,
        revision: Option<u64>,
    },
    Controls(async_channel::Receiver<Result<(), String>>, Response),
    Answer(async_channel::Receiver<Result<(), String>>),
    Stop(async_channel::Receiver<Result<(), String>>),
    Prompt(PromptDelivery),
    VoicePart {
        device: DeviceId,
        id: [u8; 16],
        index: u64,
        pcm: Option<String>,
    },
    CheckDictation,
    Dictation(Vec<u8>),
}

impl Work {
    async fn finish(self) -> Response {
        match self {
            Self::Checkout {
                project,
                preference,
                query,
            } => match trust::repository_execution_allowed(&project) {
                Ok(true) => {
                    checkout::read(&project, preference, query).unwrap_or_else(Response::Rejected)
                }
                Ok(false) => reject("Trust this project on the desktop to view changes."),
                Err(error) => reject(&error),
            },
            Self::Catalog {
                rows,
                query,
                offset,
            } => {
                let mut store = crate::app::project::locations::open_store().ok();
                let mut locations = HashMap::new();
                let mut sessions: Vec<_> = rows
                    .into_iter()
                    .filter_map(|(mut session, path, search)| {
                        if let Some(location) = locations.entry(path.clone()).or_insert_with(|| {
                            let s = store.as_mut()?;
                            s.known_project_location(&path)
                                .ok()
                                .flatten()
                                .or_else(|| s.project_location(&path).ok())
                        }) {
                            session.project_uid = Some(link::ProjectId(location.uid));
                            session.project.clone_from(&location.name);
                        }
                        query
                            .split_whitespace()
                            .all(|word| {
                                search.contains(word)
                                    || session.title.to_lowercase().contains(word)
                                    || session.project.to_lowercase().contains(word)
                                    || path.to_string_lossy().to_lowercase().contains(word)
                            })
                            .then_some(session)
                    })
                    .skip(offset)
                    .take(CATALOG_PAGE_SIZE + 1)
                    .collect();
                let more = sessions.len() > CATALOG_PAGE_SIZE;
                sessions.truncate(CATALOG_PAGE_SIZE);
                Response::Catalog {
                    machine_name: machine_name(),
                    sessions,
                    more,
                }
            }
            Self::Projects(projects) => {
                setup::projects(projects).unwrap_or_else(Response::Rejected)
            }
            Self::ProjectCheckouts(paths) => crate::app::project::checkout_catalog(paths)
                .map(Response::ProjectCheckouts)
                .unwrap_or_else(Response::Rejected),
            Self::ProjectGitStatus { paths, project } => {
                crate::app::project::git_status::paired_status(paths, project)
                    .map(Response::ProjectGitStatus)
                    .unwrap_or_else(Response::Rejected)
            }
            Self::Ready(response) => response,
            Self::Controls(result, response) => match result.recv().await {
                Ok(Ok(())) => response,
                Ok(Err(e)) => reject(&e),
                Err(_) => reject("Could not change session settings."),
            },
            Self::Answer(result) => match result.recv().await {
                Ok(Ok(())) => Response::Submitted,
                Ok(Err(e)) => reject(&e),
                Err(_) => reject("Could not send the answer."),
            },
            Self::Stop(result) => match result.recv().await {
                Ok(Ok(())) => Response::StopRequested,
                Ok(Err(error)) => reject(&error),
                Err(_) => reject("Could not stop this run."),
            },
            Self::Launch(receipt) => receipt.recv().await.unwrap_or_else(|_| {
                reject("Delivery is unknown. Check the transcript before sending again.")
            }),
            Self::Prompt(PromptDelivery {
                receipt,
                device,
                submission_id,
            }) => {
                let response = receipt.recv().await.unwrap_or_else(|_| {
                    reject("Delivery is unknown. Check the transcript before sending again.")
                });
                if matches!(response, Response::Submitted | Response::ChatStarted { .. })
                    && let Err(error) = directory().and_then(|base| {
                        let path = base
                            .join("voice")
                            .join(device.to_string())
                            .join(submission_id);
                        remove_voice_recording(&base, &path)
                    })
                {
                    zlog::warn!("Could not remove a delivered paired-device recording: {error}");
                }
                response
            }
            Self::VoicePart {
                device,
                id,
                index,
                pcm,
            } => {
                match directory().and_then(|base| {
                    let _upload_lock = pcm
                        .as_ref()
                        .map(|_| lock_voice_storage(&base))
                        .transpose()?;
                    if !paired(&base, device) {
                        return Ok(reject("This device is no longer paired."));
                    }
                    voice_part(
                        &base
                            .join("voice")
                            .join(device.to_string())
                            .join(link::submission_key(id)),
                        index,
                        pcm,
                    )
                }) {
                    Ok(response) => response,
                    Err(e) => reject(&format!(
                        "Could not access this voice message on the desktop: {e}"
                    )),
                }
            }
            Self::CheckDictation => match super::workspace::voice::check_hex_streams() {
                Ok(()) => Response::DictationReady,
                Err(error) => Response::Rejected(error),
            },
            Self::Dictation(audio) => match super::workspace::voice::transcribe_pcm(&audio) {
                Ok(text) => Response::Dictated { text },
                Err(error) => Response::Rejected(error),
            },
            Self::Transcript {
                session,
                saved_display,
                snapshots,
                status,
                before,
                revision,
            } => {
                let (resident, question) = snapshots.recv().await.unwrap_or_default();
                match transcript(
                    &session,
                    &saved_display,
                    resident.as_deref(),
                    question,
                    status,
                    before,
                    revision,
                ) {
                    Ok(response) => response,
                    Err(_) => reject("The desktop could not load this transcript."),
                }
            }
        }
    }
}

fn transcript(
    session: &SessionSummary,
    saved_display: &SavedDisplay,
    resident: Option<&RuntimeSnapshot>,
    question: Option<link::QuestionRequest>,
    status: crate::runtime::RunStatus,
    before: Option<usize>,
    revision: Option<u64>,
) -> Result<Response, String> {
    let locator = TranscriptSession {
        path: &session.path,
        project: &session.project,
        harness: session.harness,
        profile_id: session.profile_id.as_deref(),
    };
    let live = resident.filter(|snapshot| snapshot.document_ready);
    let stored;
    let (prefix, prefix_len, conversation) = if let Some(snapshot) = live.filter(|snapshot| {
        snapshot.history_coverage() == Some(crate::agents::HistoryCoverage::Complete)
    }) {
        (None, 0, snapshot.conversation.as_ref())
    } else {
        stored = saved_transcript(saved_display, locator)?;
        match live.filter(|snapshot| {
            snapshot.conversation.running && !snapshot.conversation.items.is_empty()
        }) {
            Some(snapshot) if stored.items.is_empty() => (None, 0, snapshot.conversation.as_ref()),
            Some(snapshot) => match saved_prefix(&stored, &snapshot.conversation) {
                Some(length) => (
                    Some(stored.as_ref()),
                    length,
                    snapshot.conversation.as_ref(),
                ),
                None => (None, 0, stored.as_ref()),
            },
            None => (None, 0, stored.as_ref()),
        }
    };
    let total = prefix_len + conversation.items.len();
    let end = before.unwrap_or(total).min(total);
    let start = end.saturating_sub(TRANSCRIPT_PAGE_SIZE);
    let prefix_range = start.min(prefix_len)..end.min(prefix_len);
    let live_range = start.saturating_sub(prefix_len)..end.saturating_sub(prefix_len);
    let queue = resident
        .map(RuntimeSnapshot::prompt_queue)
        .unwrap_or(&conversation.queue);
    let mut page = Transcript {
        question: if before.is_none() { question } else { None },
        context_percent: resident.and_then(super::views::usage::context_percent),
        first: start,
        total,
        rows: prefix
            .into_iter()
            .flat_map(|saved| saved.items.iter_range(prefix_range.clone()))
            .chain(conversation.items.iter_range(live_range))
            .cloned()
            .collect(),
        running: resident.map_or(session.is_running, |snapshot| snapshot.conversation.running),
        status: Some(status),
        steering: queue.steering.len() as u32,
        queued: queue.follow_up.len() as u32,
    };
    let receipts = page
        .rows
        .iter()
        .filter(|item| item.kind == TranscriptKind::User)
        .filter_map(|item| item.submission_id.as_deref())
        .collect::<Vec<_>>();
    if !receipts.is_empty() {
        let client_ids =
            persistence::shared()?.transcript_client_submission_ids(locator, &receipts)?;
        for item in &mut page.rows {
            if item.kind == TranscriptKind::User
                && let Some(id) = item
                    .submission_id
                    .as_deref()
                    .and_then(|id| client_ids.get(id))
                && id.starts_with("mobile-")
            {
                Arc::make_mut(item).submission_id = Some(id.clone());
            }
        }
    }
    saved_display
        .pages
        .respond(session.app_session_id, page, revision)
        .map_err(|error| error.to_string())
}

fn saved_transcript(
    cache: &SavedDisplay,
    locator: TranscriptSession<'_>,
) -> Result<Arc<ConversationState>, String> {
    let repository = persistence::shared()?;
    let cached = cache.document.lock().ok().and_then(|cache| cache.clone());
    let revision = cached.as_ref().map(|(stamp, _)| Some(*stamp));
    match persistence::read_display(
        &repository,
        locator,
        revision,
        persistence::TranscriptDisplay::Document,
    )? {
        TranscriptRead::Resident(_) => Ok(cached.expect("validated resident").1),
        TranscriptRead::Missing => Ok(Arc::default()),
        TranscriptRead::Page(_, page) => {
            let stamp = page.stamp;
            let conversation = Arc::new(page.content);
            if let Ok(mut cache) = cache.document.lock() {
                *cache = Some((stamp, conversation.clone()));
            }
            Ok(conversation)
        }
    }
}

fn saved_prefix(saved: &ConversationState, live: &ConversationState) -> Option<usize> {
    // A suffix and the saved document have different row offsets. Only join them
    // when their rows agree where the live suffix begins.
    let tail = saved.items.len().saturating_sub(TRANSCRIPT_PAGE_SIZE);
    (tail..saved.items.len()).find(|&start| {
        let overlap = (saved.items.len() - start).min(live.items.len());
        let matching = saved
            .items
            .iter_range(start..start + overlap)
            .zip(live.items.iter_range(0..overlap))
            .take_while(|(stored, current)| stored == current)
            .count();
        matching == overlap || (matching >= 2 && matching + 1 == overlap)
    })
}

fn reject(message: &str) -> Response {
    Response::Rejected(message.to_owned())
}

#[cfg(test)]
#[path = "mobile_sessions_tests.rs"]
mod tests;
