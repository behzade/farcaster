mod alerts;
mod checkout;
mod machines;
mod projection;
mod relay;
mod relay_control;
pub(in crate::app) mod relay_management;
mod setup;
mod sidebar;
mod skills;
mod upload;
pub(in crate::app) use machines::{
    cache_machine_data, cached_checkouts, fetch_relay_offer, machines_revision, request_machine,
    save_machine, saved_machines, set_machine_address, verify_relay_offer,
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
    sync::Arc,
    time::Duration,
};

use crate::{
    agents::{Backend, PromptOutcome},
    protocol::Model,
    sessions::DraftSession,
    storage::SessionControlSelection,
};
use farcaster_pairing::{
    DeviceId, DeviceKey, Error, Peer, RelayUrl,
    sessions::{
        self as link, CATALOG_PAGE_SIZE, Delivery, MAX_PROMPT_BYTES, Rejection, Request, Response,
        Session, SubmitTarget, Update, Upload,
    },
};
use gpui::{Context, Task};
use netdev::interface::types::InterfaceType;
use projection::SavedDisplay;
use sha2::{Digest as _, Sha256};

use super::project::ProjectState;
use crate::{
    app::{FarcasterApp, persistence, project::trust},
    projects::StartupTrust,
    protocol::PromptMode,
    runtime::{HarnessAccessMode, RuntimeCommand, RuntimeSnapshot, TaskSettings},
    sessions::SessionSummary,
};

type Reply = async_channel::Sender<Response>;
enum Envelope {
    Request(DeviceId, RequestOrigin, Box<Request>, Reply),
    Update(DeviceId, Update),
}

impl Envelope {
    fn request(device: DeviceId, origin: RequestOrigin, request: Request, reply: Reply) -> Self {
        Self::Request(device, origin, Box::new(request), reply)
    }
}

fn update_notice(requests: async_channel::Sender<Envelope>) -> impl Fn(DeviceId, Update) + Clone {
    move |device, update| {
        let _ = requests.try_send(Envelope::Update(device, update));
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
enum RequestOrigin {
    Lan,
    Relay(RelayUrl, relay_control::RelayControl),
}

impl RequestOrigin {
    fn authorize(&self, base: &Path, device: DeviceId) -> Result<(), &'static str> {
        if !paired(base, device) {
            return Err("This device is no longer paired.");
        }
        if let Self::Relay(url, control) = self {
            if relay_control::peer_paused(base, device) {
                return Err("The desktop paused relay access for this device.");
            }
            if !control.is_current()
                || !saved_relay_url().is_ok_and(|saved| saved.as_ref() == Some(url))
            {
                return Err("The desktop changed its relay settings.");
            }
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct MobileSessions {
    pub(super) alerts: alerts::SessionAlerts,
    window: Option<gpui::AnyWindowHandle>,
    listener: relay::DeviceListener,
    requests: Option<async_channel::Sender<Envelope>>,
    dispatcher: Option<Task<()>>,
    saved_display: Arc<SavedDisplay>,
    pub(in crate::app) archives: HashMap<u64, async_channel::Sender<Result<(), String>>>,
    pending: HashMap<String, (Reply, Option<Session>)>,
    recent: VecDeque<(String, PromptOutcome)>,
    update_notices: HashMap<DeviceId, Update>,
    relay_status: RelayStatus,
    relay_popover_open: bool,
    relay_devices: Vec<RelayDevice>,
    relay_status_task: Option<Task<()>>,
    relay_update_task: Option<Task<()>>,
    voice_cleanup_task: Option<Task<()>>,
}

impl MobileSessions {
    fn prior_outcome(&self, id: &str, stored: Option<PromptOutcome>) -> Option<PromptOutcome> {
        // Another request or a late receipt may have arrived during preparation.
        let recent = self
            .recent
            .iter()
            .find_map(|(key, result)| (key == id).then_some(*result));
        if stored == Some(PromptOutcome::Accepted) || recent == Some(PromptOutcome::Accepted) {
            Some(PromptOutcome::Accepted)
        } else if self.pending.contains_key(id) {
            Some(PromptOutcome::DeliveryUnknown)
        } else {
            recent.or(stored)
        }
    }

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
                if let Some(tag) = relay_management::pending_update_notice().await
                    && entity.update(cx, |app, cx| {
                        app.extensions.active.push_notification(
                            "relay-update".into(),
                            format!("Relay {tag} is available. Open Settings → Connections to upgrade."),
                            crate::protocol::NotifyTone::Info,
                        );
                        app.sync_notification_expiries(cx);
                        cx.notify();
                    }).is_err()
                {
                    break;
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
            while let Ok(envelope) = incoming.recv().await {
                let (device, origin, request, reply) = match envelope {
                    Envelope::Request(device, origin, request, reply) => {
                        (device, origin, request, reply)
                    }
                    Envelope::Update(device, update) => {
                        if directory().is_ok_and(|base| paired(&base, device))
                            && weak
                                .update(cx, |app, cx| app.notice_session_update(device, update, cx))
                                .is_err()
                        {
                            break;
                        }
                        continue;
                    }
                };
                let Ok(base) = directory() else {
                    let _ = reply.try_send(reject("Could not read the desktop pairing."));
                    continue;
                };
                let Ok(work) = weak.update(cx, |app, cx| {
                    if let Err(error) = origin.authorize(&base, device) {
                        return Work::Ready(reject(error));
                    }
                    if let RequestOrigin::Relay(url, control) = &origin {
                        control.note_activity(url);
                    }
                    let route = match origin {
                        RequestOrigin::Lan => DeviceRoute::Direct,
                        RequestOrigin::Relay(..) => DeviceRoute::Relay,
                    };
                    let _ = relay_control::note_peer_activity(&base, device, route);
                    app.refresh_relay_status(cx);
                    if app.mobile_sessions.update_notices.get(&device) == Some(&Update::Client) {
                        app.mobile_sessions.update_notices.remove(&device);
                        app.clear_session_update(device, cx);
                    }
                    match app.prepare_mobile_request(device, *request, cx) {
                        Work::Upload(upload) => upload.start(device, origin, cx),
                        work => work,
                    }
                }) else {
                    break;
                };
                cx.background_executor()
                    .spawn(async move {
                        tokio::select! {
                            _ = reply.closed(), if matches!(work, Work::Alerts(_)) => {}
                            response = work.finish() => { let _ = reply.try_send(response); }
                        }
                    })
                    .detach();
            }
        }));
        requests
    }

    fn clear_session_update(&mut self, device: DeviceId, cx: &mut Context<Self>) {
        let id = format!("session-update-{device}");
        self.extensions
            .active
            .notifications
            .retain(|notice| notice.id != id);
        self.sync_notification_expiries(cx);
        cx.notify();
    }

    fn notice_session_update(&mut self, device: DeviceId, update: Update, cx: &mut Context<Self>) {
        match self.mobile_sessions.update_notices.insert(device, update) {
            Some(previous) if previous == update => return,
            Some(_) => self.clear_session_update(device, cx),
            None => {}
        }
        let name =
            peer_name(device).unwrap_or_else(|| format!("paired device {}", device.fmt_short()));
        let message = match update {
            Update::Client | Update::ClientForFeature => {
                format!("Update Farcaster on {name} to reconnect to this desktop.")
            }
            Update::Server | Update::ServerForFeature => {
                format!("Update Farcaster on this desktop to handle requests from {name}.")
            }
        };
        self.extensions.active.push_notification(
            format!("session-update-{device}"),
            message,
            crate::protocol::NotifyTone::Info,
        );
        self.sync_notification_expiries(cx);
        cx.notify();
    }

    fn prepare_mobile_request(
        &mut self,
        device: DeviceId,
        request: Request,
        cx: &mut Context<Self>,
    ) -> Work {
        match request {
            Request::Alerts(watch) => {
                self.mobile_sessions
                    .alerts
                    .watch(&self.sessions.all, watch, cx)
            }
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
                .unwrap_or_else(|e| Work::Ready(Response::Rejected(e.into()))),
            Request::Checkout { session, query } => {
                let Some(target) = self.mobile_target(session) else {
                    return Work::Ready(Response::Rejected(Rejection::SessionMissing));
                };
                Work::Checkout {
                    preference: self.project.repository.project_preference(&target.project),
                    project: target.project,
                    query,
                }
            }
            Request::ReadDraft { session, .. } => self.mobile_composer_draft(session, None, cx),
            Request::WriteDraft { session, change } => {
                self.mobile_composer_draft(session, Some(change), cx)
            }
            Request::SessionInfo { session } => self.mobile_session_info(session),
            Request::Skills { session } => self.mobile_skills(session),
            Request::Archive { session } => self.set_mobile_archived(session, true, cx),
            Request::Restore { session } => self.set_mobile_archived(session, false, cx),
            Request::SetPinned { session, pinned } => self.pin_mobile_session(session, pinned, cx),
            Request::MoveSession {
                session,
                target,
                after,
                grouped,
            } => self.move_mobile_session(session, target, after, grouped, cx),
            Request::SetControls {
                session,
                provider,
                model,
                effort,
            } => self.mobile_controls(session, Some((provider, model, effort))),
            Request::Catalog { query, offset, .. } => self.mobile_catalog(query, offset),
            Request::Transcript { session, query } => {
                let Some(session) = self.mobile_root(session) else {
                    return Work::Ready(Response::Rejected(Rejection::SessionMissing));
                };
                let status = self.rail_row_status(session, false);
                let session = session.clone();
                let snapshots = self.inspect_mobile_session(&session);
                Work::Transcript {
                    session: Box::new(session),
                    saved_display: self.mobile_sessions.saved_display.clone(),
                    snapshots,
                    status,
                    query,
                }
            }
            Request::AnswerQuestions { session, response } => {
                let Some(session) = self.mobile_session(session) else {
                    return Work::Ready(Response::Rejected(Rejection::SessionMissing));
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
                    return Work::Ready(Response::Rejected(Rejection::SessionMissing));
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
            Request::Submit {
                target,
                id,
                mode,
                text,
                attachments,
            } => self.prepare_mobile_submission(
                target,
                (device, id),
                mode,
                text,
                upload::Submission::Incoming(attachments),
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
            Request::CheckDictation => Work::CheckDictation,
        }
    }

    fn mobile_draft(&self, id: i64) -> Option<&DraftSession> {
        self.unarchived_mobile_draft(id)
            .filter(|d| d.can_change_project())
    }

    fn unarchived_mobile_draft(&self, id: i64) -> Option<&DraftSession> {
        self.sessions
            .drafts
            .iter()
            .find(|d| id > 0 && d.app_session_id == id && !d.archived)
    }

    fn mobile_composer_draft(
        &mut self,
        session: i64,
        change: Option<link::DraftEdit>,
        cx: &mut Context<Self>,
    ) -> Work {
        let Some(row) = self.mobile_session(session) else {
            return Work::Ready(Response::Rejected(Rejection::SessionMissing));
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
                return Work::Ready(Response::Rejected(Rejection::SessionMissing));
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
                return Work::Ready(Response::Rejected(Rejection::SessionMissing));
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
            let result = flush
                .await
                .map_or_else(|message| Response::Rejected(message.into()), |()| response);
            let _ = sender.send(result).await;
        })
        .detach();
        Work::Launch(receiver)
    }

    fn mobile_target(&self, id: i64) -> Option<MobileTarget> {
        if id < 0 {
            let draft = self.mobile_draft(id.checked_neg()?)?;
            MobileTarget::draft(draft, &self.project)
        } else {
            let row = self.mobile_session(id)?;
            Some(MobileTarget::session(row, &self.project))
        }
    }

    fn inspect_mobile_session(&self, row: &SessionSummary) -> MobileInspection {
        let (reply, snapshots) = async_channel::bounded(1);
        let _ = self.runtime.send(RuntimeCommand::InspectSession {
            session: Box::new(row.clone()),
            reply,
        });
        snapshots
    }

    fn mobile_session_selected(&self, row: &SessionSummary) -> bool {
        self.snapshot.selected_session.as_ref() == Some(&row.path)
            && self.snapshot.matches_catalog_row(&self.sessions.all, row)
    }

    fn mobile_access_mode(
        &self,
        target: &MobileTarget,
        row: Option<&SessionSummary>,
    ) -> HarnessAccessMode {
        if row.is_some_and(|row| self.mobile_session_selected(row)) {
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
            return Work::Ready(Response::Rejected(Rejection::SessionMissing));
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
        let selected = row.is_some_and(|row| self.mobile_session_selected(row));
        let mut choices = link::Controls {
            can_stop: row.is_some(),
            composer_drafts: row.is_some(),
            ..Default::default()
        };
        if selected || row.is_none() {
            choices.skills = target
                .known_skills(&self.snapshot)
                .filter(|_| target.trusted());
        }
        let Some(app_id) = id
            .checked_abs()
            .and_then(crate::sessions::AppSessionId::new)
        else {
            return Work::Ready(Response::Rejected(Rejection::SessionMissing));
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
        if selected {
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
        if let Some(row) = row
            && !selected
            && target.trusted()
        {
            // Inspect the requested session only. Viewing a chat must never launch a backend.
            let snapshots = self.inspect_mobile_session(row);
            return Work::Skills(Box::pin(async move {
                choices.skills = target.session_skills(snapshots).await;
                Response::SessionInfo {
                    session: target.info,
                    controls: choices,
                }
            }));
        }
        Work::Ready(Response::SessionInfo {
            session: target.info,
            controls: choices,
        })
    }

    fn mobile_root(&self, id: i64) -> Option<&SessionSummary> {
        self.sessions
            .all
            .by_app_id(id)
            .filter(|session| id > 0 && self.sessions.all.is_root_row(session))
    }

    fn mobile_session(&self, id: i64) -> Option<&SessionSummary> {
        self.mobile_root(id).filter(|session| !session.archived)
    }

    fn prepare_mobile_submission(
        &mut self,
        requested: SubmitTarget<i64>,
        (device, nonce): (DeviceId, [u8; 16]),
        mode: Delivery,
        text: String,
        submission: upload::Submission,
    ) -> Work {
        if let upload::Submission::Incoming(files) = &submission
            && ((text.trim().is_empty() && files.is_empty()) || text.len() > MAX_PROMPT_BYTES)
        {
            return Work::Ready(reject("Enter a message of up to 32 KB."));
        }
        let starting = matches!(requested, SubmitTarget::Draft(_));
        let session_id = match requested {
            SubmitTarget::Draft(id) if id < 0 && id != i64::MIN => -id,
            SubmitTarget::Session(id) if id > 0 => id,
            _ => return Work::Ready(Response::Rejected(Rejection::SessionMissing)),
        };
        // A lost ChatStarted reply can outlive the draft's promotion to a catalog row.
        let source = self.mobile_session(session_id);
        let draft = if starting && source.is_none() {
            self.unarchived_mobile_draft(session_id)
        } else {
            None
        };
        let target = match source {
            Some(row) => Some(MobileTarget::session(row, &self.project)),
            None => draft.and_then(|draft| MobileTarget::draft(draft, &self.project)),
        };
        let Some(target) = target else {
            return Work::Ready(Response::Rejected(Rejection::SessionMissing));
        };
        let Some(trust) = setup::approved_access(&target.project, target.harness) else {
            return Work::Ready(reject(
                "Approve this project's access on the desktop before sending.",
            ));
        };
        let Ok(backend_trust) =
            crate::agents::project_trust_snapshot(target.harness, &target.project)
        else {
            return Work::Ready(reject("Could not check project access for this message."));
        };
        let destination = upload::Destination {
            trust,
            backend_trust,
            target: requested,
            project: target.project.clone(),
            harness: target.harness,
            profile: target.profile.clone(),
            draft: draft.map(|d| (d.id.clone(), d.can_change_project())),
            session: source.map(SessionSummary::target),
        };
        let (submission_id, stored, prompt, expected) = match submission {
            upload::Submission::Incoming(files) => {
                return Work::Upload(Box::new(upload::Pending {
                    destination,
                    nonce,
                    mode,
                    text,
                    files,
                }));
            }
            upload::Submission::Prepared {
                submission_id,
                stored,
                prompt,
                expected,
            } => (submission_id, stored, prompt, expected),
        };
        if destination.trust != expected.trust
            || destination.backend_trust != expected.backend_trust
        {
            return Work::Ready(reject("Project access changed. Retry the message."));
        }
        match self.mobile_sessions.prior_outcome(&submission_id, stored) {
            Some(PromptOutcome::Accepted) => {
                return Work::Ready(if starting {
                    let mut session = target.info;
                    session.id = session_id;
                    session.draft = false;
                    Response::ChatStarted { session }
                } else {
                    Response::Submitted
                });
            }
            Some(PromptOutcome::DeliveryUnknown | PromptOutcome::Cancelled) => {
                return Work::Ready(Response::Rejected(Rejection::DeliveryUnknown));
            }
            None if !destination.accepts_new_prompt() => {
                return Work::Ready(Response::Rejected(Rejection::SessionMissing));
            }
            _ => {}
        }
        if destination != *expected {
            return Work::Ready(reject(
                "The chat changed during submission. Retry the message.",
            ));
        }
        let (text, images) = match prompt {
            Some(prompt) => (prompt.message, prompt.images),
            None => (text, Vec::new()),
        };
        let (reply, receipt) = async_channel::bounded(1);
        let (command, started) = if let Some(draft) = draft {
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
                    id: draft.id.clone(),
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
                return Work::Ready(Response::Rejected(Rejection::SessionMissing));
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
                    project: target.project,
                    message: text,
                    images,
                    mode: Some(mode),
                },
                starting.then_some(target.info),
            )
        };
        if self.runtime.send(command).is_err() {
            return Work::Ready(reject("The desktop could not submit this message."));
        }
        self.mobile_sessions
            .pending
            .insert(submission_id, (reply, started));
        Work::Prompt(PromptDelivery {
            receipt,
            device,
            submission_id: link::submission_key(nonce),
        })
    }

    pub(super) fn mobile_prompt_result(&mut self, id: Option<&str>, outcome: PromptOutcome) {
        let Some(id) = id.filter(|id| id.starts_with("mobile-")) else {
            return;
        };
        let recent = &mut self.mobile_sessions.recent;
        recent.retain(|(key, _)| key != id);
        if matches!(
            outcome,
            PromptOutcome::Accepted | PromptOutcome::DeliveryUnknown
        ) {
            recent.push_back((id.to_owned(), outcome));
            if recent.len() > 2048 {
                recent.pop_front();
            }
        }
        if let Some((reply, started)) = self.mobile_sessions.pending.remove(id) {
            let response = match outcome {
                PromptOutcome::Accepted => started.map_or(Response::Submitted, |session| {
                    Response::ChatStarted { session }
                }),
                PromptOutcome::DeliveryUnknown => Response::Rejected(Rejection::DeliveryUnknown),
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
                update_notice(dispatcher.clone()),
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
        .send(Envelope::request(device, origin, request, reply))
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
    fn draft(draft: &DraftSession, projects: &ProjectState) -> Option<Self> {
        let harness = draft.harness?;
        Some(Self {
            info: Session {
                sidebar: None,
                draft: true,
                id: -draft.app_session_id,
                title: draft
                    .title
                    .as_deref()
                    .unwrap_or("New chat")
                    .chars()
                    .take(240)
                    .collect(),
                project_uid: None,
                status: None,
                updated_ms: Some(draft.created_ms),
                project: projects.label(&draft.project),
                backend: harness.to_string(),
                preview: String::new(),
                running: false,
            },
            project: draft.project.clone(),
            harness,
            profile: draft.profile_id.clone(),
        })
    }

    fn session(row: &SessionSummary, projects: &ProjectState) -> Self {
        Self {
            info: session_summary(row, projects),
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
            SessionControlSelection::Model(m) => model = Some(*m),
            SessionControlSelection::Effort(e) => effort = e,
            _ => {}
        }
    }
    (model, effort)
}

fn session_summary(session: &SessionSummary, projects: &ProjectState) -> Session {
    Session {
        sidebar: None,
        draft: false,
        id: session.app_session_id,
        title: session.title.chars().take(240).collect(),
        project: projects.label(&session.project),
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
fn voice_part(dir: &Path, index: u64, pcm: Option<Vec<u8>>) -> io::Result<Response> {
    let path = dir.join(format!("{index}.wav"));
    if let Some(audio) = pcm {
        if audio.is_empty()
            || audio.len() > link::VOICE_PART_BYTES
            || !audio.len().is_multiple_of(2)
        {
            return Ok(reject("Invalid voice part."));
        }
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

type MobileInspection =
    async_channel::Receiver<(Option<Arc<RuntimeSnapshot>>, Option<link::QuestionRequest>)>;

enum Work {
    Alerts(futures::future::BoxFuture<'static, Response>),
    Skills(futures::future::BoxFuture<'static, Response>),
    Catalog(sidebar::Catalog),
    SaveOrder(futures::future::BoxFuture<'static, Result<(), String>>),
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
        snapshots: MobileInspection,
        status: crate::runtime::RunStatus,
        query: link::TranscriptQuery,
    },
    Controls(async_channel::Receiver<Result<(), String>>, Response),
    Answer(async_channel::Receiver<Result<(), String>>),
    Stop(async_channel::Receiver<Result<(), String>>),
    Upload(Box<upload::Pending>),
    Prompt(PromptDelivery),
    VoicePart {
        device: DeviceId,
        id: [u8; 16],
        index: u64,
        pcm: Option<Vec<u8>>,
    },
    CheckDictation,
}

impl Work {
    async fn finish(self) -> Response {
        match self {
            Self::Alerts(response) | Self::Skills(response) => response.await,
            Self::Checkout {
                project,
                preference,
                query,
            } => match trust::repository_execution_allowed(&project) {
                Ok(true) => checkout::read(&project, preference, query)
                    .unwrap_or_else(|message| Response::Rejected(message.into())),
                Ok(false) => reject("Trust this project on the desktop to view changes."),
                Err(error) => reject(&error),
            },
            Self::Catalog(catalog) => catalog.finish(),
            Self::SaveOrder(saved) => match saved.await {
                Ok(()) => Response::SidebarUpdated,
                Err(error) => reject(&error),
            },
            Self::Projects(projects) => setup::projects(projects)
                .unwrap_or_else(|message| Response::Rejected(message.into())),
            Self::ProjectCheckouts(paths) => crate::app::project::checkout_catalog(paths)
                .map(Response::ProjectCheckouts)
                .unwrap_or_else(|message| Response::Rejected(message.into())),
            Self::ProjectGitStatus { paths, project } => {
                crate::app::project::git_status::paired_status(paths, project)
                    .map(Response::ProjectGitStatus)
                    .unwrap_or_else(|message| Response::Rejected(message.into()))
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
            Self::Launch(receipt) => receipt
                .recv()
                .await
                .unwrap_or(Response::Rejected(Rejection::DeliveryUnknown)),
            Self::Upload(_) => reject("The desktop could not start the upload."),
            Self::Prompt(PromptDelivery {
                receipt,
                device,
                submission_id,
            }) => {
                let response = receipt
                    .recv()
                    .await
                    .unwrap_or(Response::Rejected(Rejection::DeliveryUnknown));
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
            Self::CheckDictation => {
                Response::DictationAvailable(super::workspace::voice::check_hex_streams().is_ok())
            }
            Self::Transcript {
                session,
                saved_display,
                snapshots,
                status,
                query,
            } => {
                let (resident, question) = snapshots.recv().await.unwrap_or_default();
                match saved_display.transcript(
                    &session,
                    resident.as_deref(),
                    question,
                    status,
                    query,
                ) {
                    Ok(response) => response,
                    Err(_) => reject("The desktop could not load this transcript."),
                }
            }
        }
    }
}
fn reject(message: &str) -> Response {
    Response::Rejected(message.into())
}

#[cfg(test)]
#[path = "mobile_sessions_tests.rs"]
mod tests;
