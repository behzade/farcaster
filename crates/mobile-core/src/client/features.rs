use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use farcaster_pairing::sessions::{
    ChatSetup, CheckoutQuery, FileUpload, ImageAttachment, QuestionRequest, QuestionResponse,
};

use super::*;
pub use farcaster_pairing::sessions::SkillChoice;

#[cfg(feature = "bindings")]
#[uniffi::remote(Record)]
struct SkillChoice {
    alias: Option<String>,
    command: String,
    description: Option<String>,
}

fn skill_choices(response: Response) -> Result<Vec<SkillChoice>, MobileError> {
    match response {
        Response::Skills(skills) => Ok(skills),
        other => Err(MobileError::from_response(other)),
    }
}

#[derive(Clone, Default, Encode, Decode)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Appearance {
    #[n(0)]
    pub theme: String,
    #[n(1)]
    pub group_by_project: bool,
    #[n(2)]
    pub device_name: String,
    #[n(3)]
    pub relay_url: Option<String>,
    #[n(4)]
    pub machine: Option<String>,
    #[n(5)]
    pub session: Option<i64>,
    #[n(6)]
    pub project_tabs: Vec<ProjectTab>,
    #[cbor(n(7), with = "minicbor::bytes")]
    pub active_project_tab: Option<Vec<u8>>,
}

#[derive(Clone, Encode, Decode)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ProjectTab {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub id: Vec<u8>,
    #[n(1)]
    pub machine: String,
    #[n(2)]
    pub project: Project,
    #[n(3)]
    pub drawer: crate::catalog::DrawerSession,
    #[n(4)]
    pub draft_machine: String,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum MobileAction {
    None,
    Send,
    Steer,
    Stop,
}

#[cfg_attr(feature = "bindings", uniffi::export)]
pub fn primary_action(has_content: bool, connected: bool, running: bool) -> MobileAction {
    use farcaster_sessions::ComposerAction;
    match farcaster_sessions::composer_primary_action(has_content, connected, false, running) {
        Some(ComposerAction::Send | ComposerAction::Run) => MobileAction::Send,
        Some(ComposerAction::Steer) => MobileAction::Steer,
        Some(ComposerAction::Stop) => MobileAction::Stop,
        None => MobileAction::None,
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Questions {
    pub id: String,
    pub items: Vec<QuestionItem>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct QuestionItem {
    pub id: String,
    pub header: String,
    pub prompt: String,
    pub options: Vec<QuestionChoice>,
    pub free_text: bool,
    pub secret: bool,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct QuestionChoice {
    pub label: String,
    pub description: String,
}

impl From<QuestionRequest> for Questions {
    fn from(request: QuestionRequest) -> Self {
        Self {
            id: request.id,
            items: request
                .questions
                .into_iter()
                .map(|question| QuestionItem {
                    id: question.id,
                    header: question.header,
                    prompt: question.prompt,
                    free_text: question.allow_free_text,
                    secret: question.secret,
                    options: question
                        .options
                        .into_iter()
                        .map(|option| QuestionChoice {
                            label: option.label,
                            description: option.description,
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ModelOption {
    pub provider: String,
    pub id: String,
    pub label: String,
    pub efforts: Vec<Option<String>>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct SharedComposerDraft {
    pub revision: String,
    pub text: String,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ChatControls {
    pub models: Vec<ModelOption>,
    pub selected: Option<ModelOption>,
    pub effort: Option<String>,
    pub can_stop: bool,
    pub composer_drafts: bool,
    pub skills: Option<Vec<SkillChoice>>,
}

impl From<sessions::Controls> for ChatControls {
    fn from(controls: sessions::Controls) -> Self {
        let model = |choice: &sessions::ModelChoice| ModelOption {
            provider: choice.provider.clone(),
            id: choice.id.clone(),
            label: choice.name.clone(),
            efforts: choice.efforts.clone(),
        };
        Self {
            selected: controls.selected.and_then(|(provider, id)| {
                controls
                    .models
                    .iter()
                    .find(|choice| choice.provider == provider && choice.id == id)
                    .map(model)
            }),
            models: controls.models.iter().map(model).collect(),
            effort: controls.effort,
            can_stop: controls.can_stop,
            composer_drafts: controls.composer_drafts,
            skills: controls.skills,
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ChatDetails {
    pub chat: Chat,
    pub controls: ChatControls,
}

#[derive(Clone, Encode, Decode)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct CheckoutOption {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub id: Vec<u8>,
    #[n(1)]
    pub path: String,
}

#[derive(Clone, Encode, Decode)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ProjectLocations {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub uid: Vec<u8>,
    #[n(1)]
    pub new_directory: bool,
    #[n(2)]
    pub revision: i64,
    #[n(3)]
    pub directories: Vec<CheckoutOption>,
}

impl From<sessions::ProjectLocations> for ProjectLocations {
    fn from(locations: sessions::ProjectLocations) -> Self {
        Self {
            uid: locations.uid.0.to_vec(),
            new_directory: locations.new_directory,
            revision: locations.mode_revision,
            directories: locations
                .directories
                .into_iter()
                .map(|(id, path)| CheckoutOption {
                    id: id.0.to_vec(),
                    path,
                })
                .collect(),
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Harness {
    pub backend: String,
    pub profile: Option<String>,
    pub label: String,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct HarnessList {
    pub choices: Vec<Harness>,
    pub preferred: Option<u32>,
}

#[derive(Clone, Eq, PartialEq, Encode, Decode)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct LaunchOptions {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub project_uid: Vec<u8>,
    #[n(1)]
    pub mode_revision: i64,
    #[n(2)]
    pub new_directory: bool,
    #[cbor(n(3), with = "minicbor::bytes")]
    pub directory: Option<Vec<u8>>,
    #[n(4)]
    pub backend: String,
    #[n(5)]
    pub profile: Option<String>,
    #[n(6)]
    pub provider: String,
    #[n(7)]
    pub model: String,
    #[n(8)]
    pub effort: Option<String>,
}

impl ProjectTab {
    fn check_launch(&self, options: &LaunchOptions) -> Result<(), MobileError> {
        if self.project.locations.uid != options.project_uid {
            return Err(MobileError::message(
                "The repository for this draft changed. Select the project again.",
            ));
        }
        Ok(())
    }
}

fn launch_setup(options: LaunchOptions, key: [u8; 16]) -> Result<ChatSetup, MobileError> {
    Ok(ChatSetup::Launch {
        expected_project: project_id(options.project_uid)?,
        settings: sessions::LaunchSettings {
            mode_revision: options.mode_revision,
            new_directory: options.new_directory,
            key,
            directory: options.directory.map(project_id).transpose()?,
            backend: options.backend,
            profile: options.profile,
            provider: options.provider,
            model: options.model,
            effort: options.effort,
        },
    })
}

#[derive(Encode, Decode)]
struct ProjectLaunch {
    #[n(0)]
    options: LaunchOptions,
    #[cbor(n(1), with = "minicbor::bytes")]
    submission: [u8; 16],
    #[n(2)]
    destination: Option<i64>,
    #[n(3)]
    issue: Option<String>,
}

// New tabs have a random 128-bit ID. It is also the idempotency key for
// creating the desktop draft and submitting the first message.
const PROJECT_SESSION_MASK: i64 = (1 << 48) - 1;

fn project_session(id: [u8; 16]) -> i64 {
    i64::MIN + (u128::from_le_bytes(id) as i64 & PROJECT_SESSION_MASK)
}

pub(super) fn is_project_session(id: i64) -> bool {
    id <= i64::MIN + PROJECT_SESSION_MASK
}

impl ProjectLaunch {
    fn session(&self) -> i64 {
        project_session(self.submission)
    }

    fn can_reconfigure(&self) -> bool {
        self.destination.is_none() && self.issue.is_some()
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct AttachmentDetails {
    pub name: String,
    pub image: Option<Vec<u8>>,
    /// Binary files can only be sent by reference.
    pub inline: Option<bool>,
}

impl AttachmentDetails {
    fn new(upload: Upload) -> Self {
        Self {
            name: upload_label(&upload),
            image: match &upload {
                Upload::Image(image) => Some(image.bytes().to_vec()),
                Upload::File(_) => None,
            },
            inline: upload.can_inline().then(|| upload.inline()),
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum AttachmentChange {
    Replace {
        name: String,
        data: Vec<u8>,
        image: bool,
    },
    Remove,
    ToggleInline,
}

impl AttachmentChange {
    fn apply(
        self,
        current: impl FnOnce() -> Result<Option<Upload>, MobileError>,
    ) -> Result<Option<Upload>, MobileError> {
        match self {
            Self::Replace { name, data, image } => decode_upload(&name, &data, image).map(Some),
            Self::Remove => Ok(None),
            Self::ToggleInline => {
                let mut upload =
                    current()?.ok_or_else(|| MobileError::message("Attachment is missing."))?;
                if !upload.toggle_inline() {
                    return Err(MobileError::message(
                        "This file can only be sent as a link.",
                    ));
                }
                Ok(Some(upload))
            }
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct WaitingProjectLaunch {
    pub machine: String,
    pub tab_id: Vec<u8>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct QueuedProject {
    pub session: i64,
    pub message: String,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
#[allow(
    clippy::large_enum_variant,
    reason = "Preserve the UniFFI record payload on Started"
)]
pub enum ProjectLaunchDelivery {
    Waiting,
    Started { start: ProjectStart },
    Changed,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ProjectStart {
    pub chat: Chat,
    pub issue: Option<String>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ChangedFile {
    pub key: Vec<u8>,
    pub path: String,
    pub status: String,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct CheckoutFiles {
    pub branch: String,
    pub count: u32,
    pub files: Vec<ChangedFile>,
    pub next_offset: Option<u32>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct FileDiff {
    pub patch: String,
    pub truncated: bool,
}

#[cfg_attr(feature = "bindings", uniffi::export)]
impl MobileClient {
    pub fn appearance(&self) -> Result<Appearance, MobileError> {
        let store = self.store()?;
        let mut appearance = store.appearance.clone();
        if appearance.session.is_none()
            && let Some(id) = &appearance.active_project_tab
            && let Some(tab) = appearance.project_tabs.iter().find(|tab| &tab.id == id)
            && let Some(owner) = store.peer(&tab.machine).map(|peer| peer.peer_id)
        {
            appearance.session = self.local_project_session(owner, &tab.id)?;
        }
        Ok(appearance)
    }

    pub async fn shared_relay(&self, machine: String) -> Result<String, MobileError> {
        let client = self.connected(&machine).await?;
        let Response::RelayOffer(Some(url)) = remote::request(client, Request::RelayOffer).await?
        else {
            return Err(MobileError::message(
                "This desktop hasn't shared a relay with this device.",
            ));
        };
        Ok(parse_relay_url(&url)?
            .ok_or(Error::InvalidRelayUrl)?
            .to_string())
    }

    pub async fn use_shared_relay(&self, machine: String, url: String) -> Result<(), MobileError> {
        let device = self.machine_id(&machine)?;
        let url = parse_relay_url(&url)?.ok_or(Error::InvalidRelayUrl)?;
        let configured = self.store()?.appearance.relay_url.clone();
        if parse_relay_url(configured.as_deref().unwrap_or_default())?.as_ref() == Some(&url) {
            let relay = self
                .configured_relay()
                .await?
                .ok_or(Error::InvalidRelayUrl)?;
            return Ok(
                farcaster_pairing::run(async move { relay.verify_offer(device).await }).await?,
            );
        }
        let key = self.directory.join("pairing.key");
        let candidate = url.clone();
        farcaster_pairing::run(async move {
            let relay =
                RelaySession::bind(load_or_create_identity(&key)?, candidate, false).await?;
            let result = relay.verify_offer(device).await;
            relay.close().await;
            result
        })
        .await?;
        self.save_relay_url(Some(url.to_string()), Some((&machine, configured)))
            .await
    }

    pub async fn set_relay_url(&self, url: String) -> Result<(), MobileError> {
        let value = parse_relay_url(&url)?.map(|url| url.to_string());
        self.save_relay_url(value, None).await
    }
}

impl MobileClient {
    async fn save_relay_url(
        &self,
        value: Option<String>,
        expected: Option<(&str, Option<String>)>,
    ) -> Result<(), MobileError> {
        let mut relay = self.relay.lock().await;
        let mut clients = self.clients.lock().await;
        if let Some((machine, previous)) = expected {
            self.machine_id(machine)?;
            if self.store()?.appearance.relay_url != previous {
                return Err(MobileError::message(
                    "The relay setting changed. Get the shared relay again.",
                ));
            }
        }
        if self.store()?.appearance.relay_url == value {
            return Ok(());
        }
        self.update_appearance(|state| state.relay_url = value)?;
        self.retire_clients(&mut clients, |client| client.relay_url().is_some());
        drop(clients);
        let previous = relay.take();
        drop(relay);
        if let Some(previous) = previous {
            previous.close().await;
        }
        Ok(())
    }
}

#[cfg_attr(feature = "bindings", uniffi::export)]
impl MobileClient {
    pub fn set_theme(&self, theme: String) -> Result<(), MobileError> {
        self.update_appearance(|state| state.theme = theme)
    }

    pub fn set_grouping(&self, enabled: bool) -> Result<(), MobileError> {
        self.update_appearance(|state| state.group_by_project = enabled)
    }

    pub fn select_chat(
        &self,
        machine: Option<String>,
        session: Option<i64>,
    ) -> Result<(), MobileError> {
        if let Some(machine) = &machine {
            self.machine_id(machine)?;
        }
        self.update_appearance(|state| {
            state.machine = machine;
            state.session = session;
            state.active_project_tab = None;
        })
    }

    pub async fn open_project_tab(
        &self,
        machine: String,
        project: Project,
        tab_id: Option<Vec<u8>>,
    ) -> Result<Appearance, MobileError> {
        let _launch = self.launch.lock().await;
        let owner = self.machine_id(&machine)?;
        project_id(&project.id)?;
        let project_uid = sessions::submission_key(project_id(&project.locations.uid)?.0);
        self.edit_appearance(|state| {
            let (id, draft_machine, updated_ms) = if let Some(id) = tab_id {
                let slot = state
                    .project_tabs
                    .iter()
                    .position(|tab| {
                        tab.id == id && tab.project.locations.uid == project.locations.uid
                    })
                    .ok_or_else(|| MobileError::message("This draft is no longer available."))?;
                let tab = state.project_tabs.remove(slot);
                // A staged launch already owns an outbox on its chosen desktop.
                if (tab.machine != machine || tab.project.id != project.id)
                    && self
                        .local_project_session(
                            tab.machine.parse().map_err(|_| state_error())?,
                            &id,
                        )?
                        .is_some()
                {
                    return Err(MobileError::message(
                        "This chat is already queued for its original desktop.",
                    ));
                }
                (id, tab.draft_machine, tab.drawer.updated_ms)
            } else {
                (
                    sessions::submission_id()?.to_vec(),
                    machine.clone(),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .ok()
                        .map(|duration| duration.as_millis() as u64),
                )
            };
            state.active_project_tab = Some(id.clone());
            state.machine = Some(machine.clone());
            state.session = self.local_project_session(owner, &id)?;
            state.project_tabs.push(ProjectTab {
                id,
                machine,
                drawer: crate::catalog::DrawerSession {
                    updated_ms,
                    project_uid: Some(project_uid),
                    project: project.name.clone(),
                    draft: true,
                    ..Default::default()
                },
                project,
                draft_machine,
            });
            Ok(state.clone())
        })
    }

    pub async fn discard_project_tab(&self, id: Vec<u8>) -> Result<(), MobileError> {
        let _launch = self.launch.lock().await;
        let Some(tab) = self
            .appearance()?
            .project_tabs
            .into_iter()
            .find(|tab| tab.id == id)
        else {
            return Ok(());
        };
        let buffer = project_id(&tab.id)?;
        let owner = self.machine_id(&tab.machine)?;
        let local_session = self.local_project_session(owner, &tab.id)?;
        if let Some(session) = local_session {
            let queue = self.send_queue(owner, session)?;
            let _state = queue.state.lock().await;
            for path in self.pending_paths(owner, session)? {
                storage::remove(&path)?;
            }
            self.with_draft(&tab.machine, session, |drafts| {
                drafts.capture_current(ComposerSnapshot::default());
                drafts.set_upload(None);
                futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)
            })?;
            voice::clear(&self.voice_session_directory(owner, session))?;
        }
        self.clear_project_tab(&tab, owner, buffer)?;
        self.update_appearance(|state| {
            state.project_tabs.retain(|tab| tab.id != id);
            if state.active_project_tab.as_ref() == Some(&id) {
                state.active_project_tab = None;
                state.session = None;
            }
        })
    }

    pub async fn name_device(&self, name: String) -> Result<(), MobileError> {
        let name = name
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(80)
            .collect::<String>();
        if name.is_empty() {
            return Err(MobileError::message("Enter a name for this device."));
        }
        self.update_appearance(|state| state.device_name = name.clone())?;
        let clients = self
            .clients
            .lock()
            .await
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for client in clients {
            let _ = self
                .rpc(client, Request::Identify { name: name.clone() })
                .await;
        }
        Ok(())
    }

    pub fn name_machine(&self, id: String, name: String) -> Result<(), MobileError> {
        let id = id.parse::<DeviceId>().map_err(|_| state_error())?;
        let mut store = self.store()?;
        let mut peers = store.peers.clone();
        let peer = peers
            .iter_mut()
            .find(|peer| peer.peer_id == id)
            .ok_or_else(state_error)?;
        peer.alias = name
            .trim()
            .chars()
            .filter(|ch| !ch.is_control())
            .take(80)
            .collect();
        self.save_peers(&peers)?;
        store.peers = peers;
        Ok(())
    }

    pub async fn forget_machine(&self, id: String) -> Result<(), MobileError> {
        let owner = self.machine_id(&id)?;
        let _dial = self.connection_gate(owner).await?;
        let mut relay = self.relay.lock().await;
        let mut clients = self.clients.lock().await;
        let fallback = {
            let mut store = self.store()?;
            let mut peers = store.peers.clone();
            peers.retain(|peer| peer.peer_id != owner);
            self.save_peers(&peers)?;
            store.peers = peers;
            store.peers.first().map(|peer| peer.peer_id.to_string())
        };
        let previous = if fallback.is_none() {
            relay.take()
        } else {
            None
        };
        self.retire_clients(&mut clients, |client| client.machine() == owner);
        self.cache.invalidate(owner, None);
        let result = self.update_appearance(|state| {
            state
                .project_tabs
                .retain(|tab| tab.machine != id && tab.draft_machine != id);
            if let Some(active) = &state.active_project_tab
                && !state.project_tabs.iter().any(|tab| tab.id == *active)
            {
                state.active_project_tab = None;
            }
            if state.machine.as_deref() == Some(id.as_str()) {
                state.machine = fallback;
                state.session = None;
                state.active_project_tab = None;
            }
        });
        drop(clients);
        drop(relay);
        if let Some(previous) = previous {
            previous.close().await;
        }
        result
    }

    pub async fn chat_details(
        &self,
        machine: String,
        session: i64,
    ) -> Result<ChatDetails, MobileError> {
        self.session_info(&machine, session, |session| Request::SessionInfo {
            session,
        })
        .await
    }

    pub async fn restore_chat_details(
        &self,
        machine: String,
        session: i64,
    ) -> Result<ChatDetails, MobileError> {
        let generation = self.cache.generation();
        let owner = self.machine_id(&machine)?;
        if let Some(promoted) = self.promoted_session(owner, session)? {
            return self.chat_details(machine, promoted).await;
        }
        match self.chat_details(machine.clone(), session).await {
            Ok(details) => {
                self.cache.save_selection(owner, generation, &details.chat);
                return Ok(details);
            }
            Err(MobileError::SessionMissing) if session < 0 => {}
            other => return other,
        }
        let promoted = session.saturating_abs();
        let details = self.chat_details(machine.clone(), promoted).await?;
        let queue = self.send_queue(owner, session)?;
        let _delivery = queue.delivery.lock().await;
        let checked = {
            let _state = queue.state.lock().await;
            self.pending_send(owner, session)?
                .map(|(_, pending)| pending.id)
        };
        let confirmed = if let Some(id) = checked {
            let client = self.connected(&machine).await?;
            let remote = MachineSessionId::new(client.machine(), promoted);
            transcript_contains(&client, remote, id).await
        } else {
            false
        };
        let _state = queue.state.lock().await;
        let promoted_queue = self.send_queue(owner, promoted)?;
        let _promoted = promoted_queue.state.lock().await;
        if self.promoted_session(owner, session)?.is_some() {
            return Ok(details);
        }
        if let Some((path, pending)) = self.pending_send(owner, session)?
            && confirmed
            && checked == Some(pending.id)
        {
            self.settle_send(&machine, session, &path, &pending, Some(promoted))?;
            return Ok(details);
        }
        self.with_draft_buffer(&machine, session, false, |drafts| {
            drafts.promote(&session.to_string(), promoted.to_string());
            futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)?;
            self.move_pending(owner, session, promoted, None)
        })?;
        self.select_promoted(&machine, session, promoted)?;
        Ok(details)
    }

    pub async fn chat_skills(
        &self,
        machine: String,
        session: i64,
    ) -> Result<Vec<SkillChoice>, MobileError> {
        let client = self.connected(&machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        skill_choices(self.rpc(client, Request::Skills { session }).await?)
    }

    pub async fn set_controls(
        &self,
        machine: String,
        session: i64,
        provider: String,
        model: String,
        effort: Option<String>,
    ) -> Result<ChatDetails, MobileError> {
        self.session_info(&machine, session, |session| Request::SetControls {
            session,
            provider,
            model,
            effort,
        })
        .await
    }

    pub async fn archive(&self, machine: String, session: i64) -> Result<(), MobileError> {
        self.update_sidebar(&machine, session, |session| Request::Archive { session })
            .await
    }

    pub async fn restore_session(&self, machine: String, session: i64) -> Result<(), MobileError> {
        self.update_sidebar(&machine, session, |session| Request::Restore { session })
            .await
    }

    pub async fn set_pinned(
        &self,
        machine: String,
        session: i64,
        pinned: bool,
    ) -> Result<(), MobileError> {
        self.update_sidebar(&machine, session, |session| Request::SetPinned {
            session,
            pinned,
        })
        .await
    }

    pub async fn move_session(
        &self,
        machine: String,
        session: i64,
        target: i64,
        after: bool,
        grouped: bool,
    ) -> Result<(), MobileError> {
        self.update_sidebar(&machine, session, |session| Request::MoveSession {
            session,
            target: session.with_local(target),
            after,
            grouped,
        })
        .await
    }

    pub async fn checkout_file_count(
        &self,
        machine: String,
        session: i64,
    ) -> Result<u32, MobileError> {
        match self
            .checkout(&machine, session, CheckoutQuery::Count)
            .await?
        {
            Response::CheckoutCount(count) => Ok(count as u32),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn checkout_files(
        &self,
        machine: String,
        session: i64,
        offset: u32,
    ) -> Result<CheckoutFiles, MobileError> {
        match self
            .checkout(
                &machine,
                session,
                CheckoutQuery::Files {
                    offset: offset as usize,
                },
            )
            .await?
        {
            Response::CheckoutFiles(page) => Ok(CheckoutFiles {
                branch: page.branch,
                count: page.file_count as u32,
                next_offset: (page.more && !page.files.is_empty())
                    .then_some((page.offset + page.files.len()) as u32),
                files: page
                    .files
                    .into_iter()
                    .map(|file| ChangedFile {
                        key: file.key.to_vec(),
                        path: file.path,
                        status: file.status,
                    })
                    .collect(),
            }),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn checkout_diff(
        &self,
        machine: String,
        session: i64,
        key: Vec<u8>,
    ) -> Result<FileDiff, MobileError> {
        let key = key
            .try_into()
            .map_err(|_| MobileError::message("Invalid file."))?;
        match self
            .checkout(&machine, session, CheckoutQuery::Diff { key })
            .await?
        {
            Response::CheckoutDiff { patch, truncated } => Ok(FileDiff { patch, truncated }),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn harnesses(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<HarnessList, MobileError> {
        match self.setup(&machine, project, ChatSetup::Harnesses).await? {
            Response::Harnesses { choices, preferred } => Ok(HarnessList {
                choices: choices
                    .into_iter()
                    .map(|choice| Harness {
                        backend: choice.backend,
                        profile: choice.profile,
                        label: choice.label,
                    })
                    .collect(),
                preferred: preferred.map(|choice| choice as u32),
            }),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn project_skills(
        &self,
        machine: String,
        project: Vec<u8>,
        directory: Option<Vec<u8>>,
        harness: Harness,
    ) -> Result<Vec<SkillChoice>, MobileError> {
        let setup = ChatSetup::Skills {
            directory: directory.map(project_id).transpose()?,
            backend: harness.backend,
            profile: harness.profile,
        };
        skill_choices(self.setup(&machine, project, setup).await?)
    }

    pub async fn project_models(
        &self,
        machine: String,
        project: Vec<u8>,
        directory: Option<Vec<u8>>,
        harness: Harness,
        refresh: bool,
    ) -> Result<ChatControls, MobileError> {
        match self
            .setup(
                &machine,
                project,
                ChatSetup::Models {
                    directory: directory.map(project_id).transpose()?,
                    backend: harness.backend,
                    profile: harness.profile,
                    refresh,
                },
            )
            .await?
        {
            Response::ChatModels(models) => Ok(models.into()),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn set_project_mode(
        &self,
        machine: String,
        project: Vec<u8>,
        uid: Vec<u8>,
        revision: i64,
        new_directory: bool,
    ) -> Result<ProjectLocations, MobileError> {
        let project_id = project_id(uid)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let revision = now.max(revision.saturating_add(1));
        match self
            .setup(
                &machine,
                project,
                ChatSetup::SetMode {
                    expected_project: project_id,
                    revision,
                    new_directory,
                },
            )
            .await?
        {
            Response::Current => self
                .projects(machine)
                .await?
                .into_iter()
                .map(|project| project.locations)
                .find(|locations| locations.uid == project_id.0)
                .ok_or_else(|| {
                    MobileError::message("The project checkout changed. Choose it again.")
                }),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub fn project_draft(&self, machine: String, project: Vec<u8>) -> Result<Draft, MobileError> {
        let project = project_id(project)?;
        let path = self.project_path(&machine, project, "draft.cbor")?;
        Ok(storage::read(&path)?.unwrap_or_default())
    }

    pub fn save_project_draft(
        &self,
        machine: String,
        project: Vec<u8>,
        draft: Draft,
    ) -> Result<(), MobileError> {
        let path = self.project_path(&machine, project_id(project)?, "draft.cbor")?;
        if draft.text.is_empty() {
            return Ok(storage::remove(&path)?);
        }
        fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
        Ok(storage::write(&path, &draft)?)
    }

    pub fn project_attachment(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<Option<AttachmentDetails>, MobileError> {
        Ok(self
            .read_project_upload(&machine, project_id(project)?)?
            .map(AttachmentDetails::new))
    }

    pub fn change_project_attachment(
        &self,
        machine: String,
        project: Vec<u8>,
        change: AttachmentChange,
    ) -> Result<Option<AttachmentDetails>, MobileError> {
        let project = project_id(project)?;
        let upload = change.apply(|| self.read_project_upload(&machine, project))?;
        self.write_project_upload(&machine, project, upload.clone())?;
        Ok(upload.map(AttachmentDetails::new))
    }

    pub fn failed_project_setup(
        &self,
        tab_id: Vec<u8>,
    ) -> Result<Option<LaunchOptions>, MobileError> {
        let tab = self.project_tab(&tab_id)?;
        let owner = self.machine_id(&tab.machine)?;
        Ok(self
            .project_launch(owner, project_id(tab_id)?)?
            .filter(ProjectLaunch::can_reconfigure)
            .map(|launch| launch.options))
    }

    pub async fn reconfigure_project_launch(
        &self,
        tab_id: Vec<u8>,
        options: LaunchOptions,
    ) -> Result<(), MobileError> {
        let _launch = self.launch.lock().await;
        let tab = self.project_tab(&tab_id)?;
        let owner = self.machine_id(&tab.machine)?;
        let mut attempt = self
            .project_launch(owner, project_id(tab_id)?)?
            .filter(ProjectLaunch::can_reconfigure)
            .ok_or_else(|| {
                MobileError::message("This chat setup is no longer available to edit.")
            })?;
        if !self.project_has_messages(owner, &attempt)? {
            return Err(MobileError::message("There are no messages left to send."));
        }
        tab.check_launch(&options)?;
        attempt.options = options;
        attempt.issue = None;
        self.write_project_launch(owner, &attempt)
    }

    pub async fn queue_project_chat(
        &self,
        tab_id: Vec<u8>,
        options: LaunchOptions,
        draft: Draft,
    ) -> Result<QueuedProject, MobileError> {
        let _launch = self.launch.lock().await;
        let tab = self.project_tab(&tab_id)?;
        tab.check_launch(&options)?;
        let buffer = project_id(tab_id)?;
        let owner = self.machine_id(&tab.machine)?;
        let session = project_session(buffer.0);
        let queue = self.send_queue(owner, session)?;
        let _state = queue.state.lock().await;
        let key = sessions::submission_key(buffer.0);
        let prior = self.project_launch(owner, buffer)?;
        let empty = self.pending_paths(owner, session)?.is_empty();
        if prior.is_none() && (!empty || self.promoted_session(owner, session)?.is_some()) {
            return Err(MobileError::message("Could not reserve a local draft."));
        }
        if empty && prior.is_none_or(|attempt| attempt.destination.is_none()) {
            let attachment = self.read_project_upload(&tab.draft_machine, buffer)?;
            let pending = PendingSend::message(buffer.0, draft.text, false, attachment)?;
            // Publish setup first. A setup without an outbox entry is still an
            // editable draft. Only the outbox ever stores the submitted body.
            self.write_project_launch(
                owner,
                &ProjectLaunch {
                    options,
                    submission: buffer.0,
                    destination: None,
                    issue: None,
                },
            )?;
            let path = self.next_pending_path(owner, session, &key)?;
            fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
            storage::write(&path, &pending)?;
        }
        self.update_appearance(|state| {
            if state.active_project_tab.as_ref() == Some(&tab.id) {
                state.session = Some(session);
            }
        })?;
        Ok(QueuedProject {
            session,
            message: key,
        })
    }

    pub fn waiting_project_launches(&self) -> Result<Vec<WaitingProjectLaunch>, MobileError> {
        let mut waiting = Vec::new();
        let tabs = self.store()?.appearance.project_tabs.clone();
        for tab in tabs {
            let owner = self.machine_id(&tab.machine)?;
            match self.project_launch(owner, project_id(&tab.id)?) {
                Ok(Some(attempt))
                    if attempt.issue.is_none() && self.project_has_messages(owner, &attempt)? =>
                {
                    waiting.push(WaitingProjectLaunch {
                        machine: tab.machine,
                        tab_id: tab.id,
                    })
                }
                Ok(_) => {}
                Err(error) => log::warn!("Could not read saved project send: {error}"),
            }
        }
        Ok(waiting)
    }

    pub async fn resume_project_launch(
        &self,
        waiting: WaitingProjectLaunch,
    ) -> Result<ProjectLaunchDelivery, MobileError> {
        let owner = self.machine_id(&waiting.machine)?;
        let buffer = project_id(waiting.tab_id)?;
        let queue = self.send_queue(owner, project_session(buffer.0))?;
        let _delivery = queue.delivery.lock().await;
        let (tab, mut attempt) = {
            let _launch = self.launch.lock().await;
            let Some(current) = self.waiting_project(owner, buffer)? else {
                return Ok(ProjectLaunchDelivery::Changed);
            };
            current
        };
        let result = if let Some(id) = attempt.destination {
            self.chat_details(tab.machine.clone(), id)
                .await
                .map(|details| details.chat)
        } else {
            self.create_queued_project(owner, &tab, buffer, &mut attempt)
                .await
        };
        let _launch = self.launch.lock().await;
        if self.waiting_project(owner, buffer)?.is_none() {
            return Ok(ProjectLaunchDelivery::Changed);
        }
        match result {
            Ok(chat) => {
                if chat.id == 0 || is_project_session(chat.id) {
                    return Err(state_error());
                }
                attempt.destination = Some(chat.id);
                self.write_project_launch(owner, &attempt)?;
                let start = self
                    .finish_project_launch(tab, buffer, &attempt, chat)
                    .await?;
                Ok(ProjectLaunchDelivery::Started { start })
            }
            Err(MobileError::DesktopUnavailable) => Ok(ProjectLaunchDelivery::Waiting),
            Err(error) => {
                attempt.issue = Some(error.to_string());
                self.write_project_launch(owner, &attempt)?;
                Ok(ProjectLaunchDelivery::Changed)
            }
        }
    }

    pub async fn answer_questions(
        &self,
        machine: String,
        session: i64,
        id: String,
        answers: HashMap<String, Vec<String>>,
        cancelled: bool,
    ) -> Result<(), MobileError> {
        let client = self.connected(&machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        let response = QuestionResponse {
            id,
            answers: answers.into_iter().collect::<BTreeMap<_, _>>(),
            cancelled,
        };
        match self
            .rpc(client, Request::AnswerQuestions { session, response })
            .await?
        {
            Response::Submitted => Ok(()),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub fn attachment(
        &self,
        machine: String,
        session: i64,
    ) -> Result<Option<AttachmentDetails>, MobileError> {
        self.with_draft(&machine, session, |drafts| {
            Ok(drafts.current_upload().map(AttachmentDetails::new))
        })
    }

    pub fn change_attachment(
        &self,
        machine: String,
        session: i64,
        change: AttachmentChange,
    ) -> Result<Option<AttachmentDetails>, MobileError> {
        self.with_draft(&machine, session, |drafts| {
            let upload = change.apply(|| Ok(drafts.current_upload()))?;
            drafts.set_upload(upload.clone());
            futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)?;
            Ok(upload.map(AttachmentDetails::new))
        })
    }
}

impl MobileClient {
    fn project_outbox_path(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("project-outbox")
            .join(owner.to_string())
            .join(format!("{session}.cbor"))
    }

    fn project_launch(
        &self,
        owner: DeviceId,
        tab: sessions::ProjectId,
    ) -> Result<Option<ProjectLaunch>, MobileError> {
        let path = self.project_outbox_path(owner, project_session(tab.0));
        let launch = storage::read::<ProjectLaunch>(&path)?;
        if launch
            .as_ref()
            .is_some_and(|attempt| attempt.submission != tab.0)
        {
            return Err(MobileError::message("Could not reserve a local draft."));
        }
        Ok(launch)
    }

    fn local_project_session(
        &self,
        owner: DeviceId,
        buffer: &[u8],
    ) -> Result<Option<i64>, MobileError> {
        let Some(attempt) = self.project_launch(owner, project_id(buffer)?)? else {
            return Ok(None);
        };
        Ok(self
            .project_has_messages(owner, &attempt)?
            .then(|| attempt.session()))
    }

    fn project_has_messages(
        &self,
        owner: DeviceId,
        attempt: &ProjectLaunch,
    ) -> Result<bool, MobileError> {
        Ok(attempt.destination.is_some()
            || !self.pending_paths(owner, attempt.session())?.is_empty())
    }

    pub(super) fn project_issue(
        &self,
        owner: DeviceId,
        session: i64,
    ) -> Result<Option<String>, MobileError> {
        if !is_project_session(session) {
            return Ok(None);
        }
        Ok(
            storage::read::<ProjectLaunch>(&self.project_outbox_path(owner, session))?
                .and_then(|attempt| attempt.issue),
        )
    }

    pub(super) async fn retry_local_project(
        &self,
        owner: DeviceId,
        session: i64,
        key: &str,
    ) -> Result<bool, MobileError> {
        if !is_project_session(session) {
            return Ok(false);
        }
        let _launch = self.launch.lock().await;
        if self.promoted_session(owner, session)?.is_some() {
            return Ok(false);
        }
        let queue = self.send_queue(owner, session)?;
        let _state = queue.state.lock().await;
        let path = self.project_outbox_path(owner, session);
        if let Some(mut attempt) = storage::read::<ProjectLaunch>(&path)?
            && attempt.session() == session
            && attempt.issue.take().is_some()
            && self
                .pending_paths(owner, session)?
                .first()
                .and_then(|path| staged_key(path))
                == Some(key)
        {
            self.write_project_launch(owner, &attempt)?;
        }
        Ok(true)
    }

    fn project_tab(&self, id: &[u8]) -> Result<ProjectTab, MobileError> {
        self.store()?
            .appearance
            .project_tabs
            .iter()
            .find(|tab| tab.id == id)
            .cloned()
            .ok_or_else(|| MobileError::message("This draft is no longer available."))
    }

    fn waiting_project(
        &self,
        owner: DeviceId,
        buffer: sessions::ProjectId,
    ) -> Result<Option<(ProjectTab, ProjectLaunch)>, MobileError> {
        let machine = owner.to_string();
        let Some(tab) = self
            .store()?
            .appearance
            .project_tabs
            .iter()
            .find(|tab| tab.id == buffer.0 && tab.machine == machine)
            .cloned()
        else {
            return Ok(None);
        };
        let Some(attempt) = self.project_launch(owner, buffer)? else {
            return Ok(None);
        };
        if attempt.issue.is_some() || !self.project_has_messages(owner, &attempt)? {
            return Ok(None);
        }
        tab.check_launch(&attempt.options)?;
        Ok(Some((tab, attempt)))
    }

    fn write_project_launch(
        &self,
        owner: DeviceId,
        attempt: &ProjectLaunch,
    ) -> Result<(), MobileError> {
        let path = self.project_outbox_path(owner, attempt.session());
        fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
        Ok(storage::write(&path, attempt)?)
    }

    async fn create_queued_project(
        &self,
        owner: DeviceId,
        tab: &ProjectTab,
        buffer: sessions::ProjectId,
        attempt: &mut ProjectLaunch,
    ) -> Result<Chat, MobileError> {
        let client = self.connected(&tab.machine).await?;
        if attempt.options.backend.is_empty() || attempt.options.model.is_empty() {
            self.resolve_project_options(tab, &mut attempt.options)
                .await?;
        }
        let request = Request::SetupChat {
            project: MachineProjectId {
                machine: client.machine(),
                local: project_id(&tab.project.id)?,
            },
            setup: launch_setup(attempt.options.clone(), attempt.submission)?,
        };
        {
            let _launch = self.launch.lock().await;
            if self.waiting_project(owner, buffer)?.is_none() {
                return Err(MobileError::message("This draft is no longer available."));
            }
            self.write_project_launch(owner, attempt)?;
        }
        match self.rpc(client, request).await? {
            Response::SessionInfo { session, .. } => Ok(session.into()),
            other => Err(MobileError::from_response(other)),
        }
    }

    async fn resolve_project_options(
        &self,
        tab: &ProjectTab,
        options: &mut LaunchOptions,
    ) -> Result<(), MobileError> {
        let harnesses = self
            .harnesses(tab.machine.clone(), tab.project.id.clone())
            .await?;
        let index = if options.backend.is_empty() {
            harnesses
                .preferred
                .map(|index| index as usize)
                .filter(|&index| index < harnesses.choices.len())
                .or((!harnesses.choices.is_empty()).then_some(0))
        } else {
            harnesses.choices.iter().position(|choice| {
                choice.backend == options.backend && choice.profile == options.profile
            })
        }
        .ok_or_else(|| MobileError::message("Choose an available harness."))?;
        let harness = harnesses
            .choices
            .into_iter()
            .nth(index)
            .ok_or_else(state_error)?;
        options.backend = harness.backend.clone();
        options.profile = harness.profile.clone();
        let controls = self
            .project_models(
                tab.machine.clone(),
                tab.project.id.clone(),
                options.directory.clone(),
                harness,
                false,
            )
            .await?;
        let model = if options.model.is_empty() {
            controls
                .selected
                .as_ref()
                .or_else(|| controls.models.first())
        } else {
            controls
                .models
                .iter()
                .find(|model| model.provider == options.provider && model.id == options.model)
        }
        .ok_or_else(|| MobileError::message("Choose an available model."))?;
        options.provider = model.provider.clone();
        options.model = model.id.clone();
        if options.effort.is_none() {
            options.effort = controls.effort;
        }
        if !model.efforts.contains(&options.effort) {
            options.effort = model.efforts.first().cloned().flatten();
        }
        Ok(())
    }

    async fn finish_project_launch(
        &self,
        tab: ProjectTab,
        buffer: sessions::ProjectId,
        attempt: &ProjectLaunch,
        chat: Chat,
    ) -> Result<ProjectStart, MobileError> {
        let owner = self.machine_id(&tab.machine)?;
        let source = attempt.session();
        let original = self.send_queue(owner, source)?;
        let _source = original.state.lock().await;
        let queue = self.send_queue(owner, chat.id)?;
        let _state = queue.state.lock().await;
        if self.promoted_session(owner, source)?.is_none() {
            self.with_draft_buffer(&tab.machine, source, false, |drafts| {
                drafts.promote(&source.to_string(), chat.id.to_string());
                futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)?;
                self.move_pending(owner, source, chat.id, None)
            })?;
        }
        self.update_appearance(|state| {
            state.project_tabs.retain(|saved| saved.id != tab.id);
            if state.active_project_tab.as_ref() == Some(&tab.id) {
                state.machine = Some(tab.machine.clone());
                state.session = Some(chat.id);
                state.active_project_tab = None;
            }
        })?;
        let cleanup = self.clear_project_tab(&tab, owner, buffer);
        Ok(ProjectStart {
            chat,
            issue: cleanup.err().map(|error| error.to_string()),
        })
    }

    fn clear_project_tab(
        &self,
        tab: &ProjectTab,
        owner: DeviceId,
        buffer: sessions::ProjectId,
    ) -> Result<(), MobileError> {
        for name in ["draft.cbor", "attachment.cbor"] {
            storage::remove(&self.project_path(&tab.draft_machine, buffer, name)?)?;
        }
        self.clear_project_voice(&tab.draft_machine, buffer)?;
        storage::remove(&self.project_outbox_path(owner, project_session(buffer.0)))?;
        Ok(())
    }

    pub(super) fn read_project_upload(
        &self,
        machine: &str,
        project: sessions::ProjectId,
    ) -> Result<Option<Upload>, MobileError> {
        let path = self.project_path(machine, project, "attachment.cbor")?;
        Ok(storage::read(&path)?)
    }

    fn write_project_upload(
        &self,
        machine: &str,
        project: sessions::ProjectId,
        upload: Option<Upload>,
    ) -> Result<(), MobileError> {
        let path = self.project_path(machine, project, "attachment.cbor")?;
        if let Some(upload) = upload {
            fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
            storage::write(&path, &upload)?;
        } else {
            storage::remove(&path)?;
        }
        Ok(())
    }

    pub(super) fn project_path(
        &self,
        machine: &str,
        project: sessions::ProjectId,
        name: &str,
    ) -> Result<PathBuf, MobileError> {
        let owner = self.machine_id(machine)?;
        Ok(self.project_path_for(owner, project, name))
    }

    fn project_path_for(
        &self,
        owner: DeviceId,
        project: sessions::ProjectId,
        name: &str,
    ) -> PathBuf {
        self.directory
            .join("projects")
            .join(owner.to_string())
            .join(sessions::submission_key(project.0))
            .join(name)
    }

    fn update_appearance(&self, update: impl FnOnce(&mut Appearance)) -> Result<(), MobileError> {
        self.edit_appearance(|state| {
            update(state);
            Ok(())
        })
    }

    fn edit_appearance<T>(
        &self,
        update: impl FnOnce(&mut Appearance) -> Result<T, MobileError>,
    ) -> Result<T, MobileError> {
        let mut store = self.store()?;
        let mut appearance = store.appearance.clone();
        let result = update(&mut appearance)?;
        storage::write(&self.directory.join("compose-settings.cbor"), &appearance)?;
        store.appearance = appearance;
        Ok(result)
    }

    pub(super) fn select_promoted(
        &self,
        machine: &str,
        previous: i64,
        id: i64,
    ) -> Result<(), MobileError> {
        self.update_appearance(|state| {
            if state.machine.as_deref() == Some(machine) && state.session == Some(previous) {
                state.session = Some(id);
            }
        })
    }

    pub(super) async fn identified(&self, machine: &str) -> Result<Arc<Client>, MobileError> {
        let client = self.connected(machine).await?;
        let name = self.store()?.appearance.device_name.clone();
        if !name.is_empty()
            && let Err(error @ Error::Incompatible(_)) =
                self.rpc(client.clone(), Request::Identify { name }).await
        {
            return Err(error.into());
        }
        Ok(client)
    }

    async fn checkout(
        &self,
        machine: &str,
        session: i64,
        query: CheckoutQuery,
    ) -> Result<Response, MobileError> {
        let client = self.connected(machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        Ok(self
            .rpc(client, Request::Checkout { session, query })
            .await?)
    }

    async fn update_sidebar(
        &self,
        machine: &str,
        session: i64,
        request: impl FnOnce(MachineSessionId) -> Request,
    ) -> Result<(), MobileError> {
        let client = self.connected(machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        let request = request(session);
        let archive = match request {
            Request::Archive { .. } => Some(true),
            Request::Restore { .. } => Some(false),
            _ => None,
        };
        match (archive, self.rpc(client, request).await?) {
            (Some(true), Response::Archived) => self.cache.set_archived(session, true),
            (Some(false), Response::SidebarUpdated) => self.cache.set_archived(session, false),
            (None, Response::SidebarUpdated) => self.cache.order_changed(),
            (_, other) => return Err(MobileError::from_response(other)),
        }
        Ok(())
    }

    async fn session_info(
        &self,
        machine: &str,
        session: i64,
        request: impl FnOnce(MachineSessionId) -> Request,
    ) -> Result<ChatDetails, MobileError> {
        let client = self.connected(machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        match self.rpc(client, request(session)).await? {
            Response::SessionInfo { session, controls } => Ok(ChatDetails {
                chat: session.into(),
                controls: controls.into(),
            }),
            other => Err(MobileError::from_response(other)),
        }
    }

    async fn setup(
        &self,
        machine: &str,
        project: Vec<u8>,
        setup: ChatSetup,
    ) -> Result<Response, MobileError> {
        let client = self.connected(machine).await?;
        let project = MachineProjectId {
            machine: client.machine(),
            local: project_id(project)?,
        };
        Ok(self
            .rpc(client, Request::SetupChat { project, setup })
            .await?)
    }
}

pub(super) fn project_id(bytes: impl AsRef<[u8]>) -> Result<sessions::ProjectId, MobileError> {
    Ok(sessions::ProjectId(
        bytes
            .as_ref()
            .try_into()
            .map_err(|_| MobileError::message("Invalid project."))?,
    ))
}

fn decode_upload(name: &str, bytes: &[u8], image: bool) -> Result<Upload, MobileError> {
    let upload = if image {
        ImageAttachment::jpeg(bytes).map(Upload::Image)
    } else {
        FileUpload::new(name, bytes).map(Upload::File)
    };
    upload.ok_or_else(|| MobileError::message("This attachment is too large or could not be read."))
}

pub(super) fn upload_label(upload: &Upload) -> String {
    match upload {
        Upload::File(file) => file.name().into(),
        Upload::Image(_) => sessions::ATTACHED_IMAGE_LABEL.into(),
    }
}
