use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use farcaster_pairing::sessions::{
    ChatSetup, CheckoutQuery, FileUpload, ImageAttachment, QuestionRequest, QuestionResponse,
};

use super::*;

#[derive(Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Appearance {
    pub theme: String,
    pub group_by_project: bool,
    pub device_name: String,
    #[serde(default)]
    pub relay_url: Option<String>,
    pub machine: Option<String>,
    pub session: Option<i64>,
    #[serde(default)]
    pub project_tabs: Vec<ProjectTab>,
    #[serde(default)]
    pub active_project_tab: Option<Vec<u8>>,
}

#[derive(Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ProjectTab {
    pub id: Vec<u8>,
    pub machine: String,
    pub project: Project,
    pub drawer: crate::catalog::DrawerSession,
    pub draft_machine: String,
    pub draft_buffer: Vec<u8>,
    pub launch_buffer: Vec<u8>,
    pub legacy_machine: Option<String>,
}

impl ProjectTab {
    fn matches(&self, machine: &str, project: &Project) -> bool {
        match (&self.project.locations, &project.locations) {
            (Some(saved), Some(current)) => saved.uid == current.uid,
            _ => self.machine == machine && self.project.id == project.id,
        }
    }
}

impl Appearance {
    pub(super) fn legacy(legacy: &LegacyCheckpoint, peers: &[ConfirmedPeer]) -> Self {
        let active = legacy
            .authenticated_peer
            .as_ref()
            .and_then(|peer| peers.iter().find(|saved| saved.peer_id == peer.peer_id))
            .or_else(|| peers.first());
        let session = active.and_then(|peer| {
            let owner = peer.device_id()?;
            legacy
                .remote_session_id
                .filter(|_| {
                    legacy
                        .authenticated_peer
                        .as_ref()
                        .is_some_and(|active| active.peer_id == peer.peer_id)
                })
                .or_else(|| {
                    legacy
                        .machines
                        .iter()
                        .find(|saved| saved.peer.peer_id == peer.peer_id)?
                        .selected
                })?
                .resolve(owner)
        });
        Self {
            theme: legacy.theme.clone(),
            group_by_project: legacy.group_sessions_by_project,
            device_name: legacy.device_name.clone(),
            relay_url: None,
            machine: active.map(|peer| peer.peer_id.clone()),
            session,
            project_tabs: Vec::new(),
            active_project_tab: None,
        }
    }
}

pub(super) fn import_pending(
    directory: &Path,
    legacy: &LegacyCheckpoint,
    peers: &[ConfirmedPeer],
) -> Result<(), MobileError> {
    let root = directory.join("compose-outbox");
    let migrated = root.join("legacy-imported");
    if migrated.exists() {
        return Ok(());
    }
    for peer in peers {
        let Some(owner) = peer.device_id() else {
            continue;
        };
        let active = legacy
            .authenticated_peer
            .as_ref()
            .is_some_and(|active| active.peer_id == peer.peer_id);
        let pending = legacy.machines.iter()
            .filter(|saved| saved.peer.peer_id == peer.peer_id)
            .flat_map(|saved| &saved.pending)
            .chain(legacy.pending_prompts.iter().filter(|prompt| {
                active || matches!(prompt.session, SavedSession::Qualified(key) if key.machine == owner)
            }));
        let mut seen = std::collections::HashSet::new();
        for (index, prompt) in pending.enumerate() {
            let Some(session) = prompt.session.resolve(owner) else {
                continue;
            };
            if !seen.insert(prompt.id) {
                continue;
            }
            let folder = legacy_pending_folder(&root, owner, session);
            let path = folder.join(format!(
                "{index:016}-{}.json",
                sessions::submission_key(prompt.id)
            ));
            let active = root.join(owner.to_string()).join(format!("{session}.json"));
            if read_json::<PendingSend>(&active)?.is_some_and(|send| send.id == prompt.id) {
                continue;
            }
            fs::create_dir_all(folder)?;
            drafts::write(
                &path,
                &PendingSend {
                    id: prompt.id,
                    text: prompt.text.clone(),
                    steer: false,
                    attachment: prompt.attachment.clone(),
                    composer_attachment: None,
                    voice: false,
                    voice_source: None,
                    detached_draft: false,
                    waiting_for_connection: false,
                    retry_requested: false,
                    failed: false,
                    failure_reason: None,
                },
            )?;
        }
    }
    fs::create_dir_all(root)?;
    drafts::write(&migrated, &true)?;
    Ok(())
}

pub(super) fn legacy_pending_folder(root: &Path, owner: DeviceId, session: i64) -> PathBuf {
    root.join(owner.to_string()).join(session.to_string())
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
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ChatDetails {
    pub chat: Chat,
    pub controls: ChatControls,
}

#[derive(Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct CheckoutOption {
    pub id: Vec<u8>,
    pub path: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ProjectLocations {
    pub uid: Vec<u8>,
    pub new_directory: bool,
    pub revision: i64,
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
    pub legacy: bool,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct LaunchOptions {
    pub project_uid: Vec<u8>,
    pub mode_revision: i64,
    pub new_directory: bool,
    pub directory: Option<Vec<u8>>,
    pub key: Vec<u8>,
    pub backend: String,
    pub profile: Option<String>,
    pub provider: String,
    pub model: String,
    pub effort: Option<String>,
}

fn launch_setup(options: LaunchOptions) -> Result<ChatSetup, MobileError> {
    Ok(if options.project_uid.is_empty() {
        ChatSetup::Create {
            backend: options.backend,
            profile: options.profile,
            provider: options.provider,
            model: options.model,
            effort: options.effort,
        }
    } else {
        ChatSetup::Launch {
            expected_project: Some(project_id(options.project_uid)?),
            mode_revision: options.mode_revision,
            new_directory: options.new_directory,
            key: options
                .key
                .try_into()
                .map_err(|_| MobileError::message("Invalid request ID."))?,
            directory: options.directory.map(project_id).transpose()?,
            backend: options.backend,
            profile: options.profile,
            provider: options.provider,
            model: options.model,
            effort: options.effort,
        }
    })
}

#[derive(Deserialize)]
pub(super) struct LegacyProjectDraft {
    #[serde(default)]
    draft: String,
    #[serde(default)]
    upload: Option<[u8; 16]>,
    #[serde(default)]
    recording: Option<[u8; 16]>,
    #[serde(default)]
    launch: Option<LegacyProjectLaunch>,
}

#[derive(Clone, Deserialize)]
struct LegacyProjectLaunch {
    machine: DeviceId,
    setup: ChatSetup,
}

#[derive(Clone, Deserialize, Serialize)]
struct ProjectLaunch {
    options: Option<LaunchOptions>,
    submission: [u8; 16],
    #[serde(default)]
    draft: Option<Draft>,
    #[serde(default)]
    attachment: Option<Upload>,
    #[serde(default)]
    destination: Option<i64>,
    #[serde(default)]
    staged: bool,
    #[serde(default)]
    missing_attachment: bool,
    #[serde(default)]
    queued: bool,
    #[serde(default)]
    resolve_options: bool,
    #[serde(default)]
    failure_reason: Option<String>,
    #[serde(default)]
    unkeyed_attempt: bool,
    #[serde(default)]
    local_session: Option<i64>,
}

impl ProjectLaunch {
    fn can_reconfigure(&self) -> bool {
        self.local_session.is_some()
            && self.destination.is_none()
            && !self.queued
            && !self.unkeyed_attempt
            && self.failure_reason.is_some()
    }

    fn finish_staging(&mut self) {
        self.staged = true;
        // The local session's outbox owns the message and its attachment from this point.
        self.draft = None;
        self.attachment = None;
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ProjectRecovery {
    pub options: Option<LaunchOptions>,
    pub draft: Option<Draft>,
    pub attachment: Option<String>,
    pub missing_attachment: bool,
    pub queued: bool,
    pub failure_reason: Option<String>,
    pub can_reconfigure: bool,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct WaitingProjectLaunch {
    pub machine: String,
    pub tab_id: Vec<u8>,
    pub key: String,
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
    pub queued_message: Option<String>,
    pub tab_retired: bool,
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
            && let Some(owner) = store
                .peers
                .iter()
                .find(|peer| peer.peer_id == tab.machine)
                .and_then(ConfirmedPeer::device_id)
        {
            appearance.session = self.local_project_session(owner, &tab.launch_buffer)?;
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
        clients.retain(|_, client| {
            if client.relay_url().is_some() {
                client.retire();
                false
            } else {
                true
            }
        });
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
        project_id(project.id.clone())?;
        let project_uid = project
            .locations
            .as_ref()
            .map(|location| {
                project_id(location.uid.clone()).map(|id| sessions::submission_key(id.0))
            })
            .transpose()?;
        self.edit_appearance(|state| {
            let (id, draft_machine, draft_buffer, legacy_machine, updated_ms) = if let Some(id) =
                tab_id
            {
                let slot = state
                    .project_tabs
                    .iter()
                    .position(|tab| tab.id == id && tab.matches(&machine, &project))
                    .ok_or_else(|| MobileError::message("This draft is no longer available."))?;
                let tab = state.project_tabs.remove(slot);
                (
                    id,
                    tab.draft_machine,
                    tab.draft_buffer,
                    tab.legacy_machine,
                    tab.drawer.updated_ms,
                )
            } else {
                let legacy_available = !state.project_tabs.iter().any(|tab| {
                    tab.legacy_machine.as_deref() == Some(machine.as_str())
                        && tab.matches(&machine, &project)
                });
                let id = sessions::submission_id()?.to_vec();
                let draft_buffer = if legacy_available {
                    project
                        .locations
                        .as_ref()
                        .map_or_else(|| project.id.clone(), |location| location.uid.clone())
                } else {
                    id.clone()
                };
                (
                    id,
                    machine.clone(),
                    draft_buffer,
                    legacy_available.then(|| machine.clone()),
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .ok()
                        .map(|duration| duration.as_millis() as u64),
                )
            };
            let launch_buffer = if legacy_machine.as_deref() == Some(machine.as_str()) {
                project.id.clone()
            } else {
                id.clone()
            };
            state.active_project_tab = Some(id.clone());
            state.machine = Some(machine.clone());
            state.session = self.local_project_session(owner, &launch_buffer)?;
            state.project_tabs.push(ProjectTab {
                id,
                machine,
                drawer: crate::catalog::DrawerSession {
                    updated_ms,
                    project_uid,
                    project: project.name.clone(),
                },
                project,
                draft_machine,
                draft_buffer,
                launch_buffer,
                legacy_machine,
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
        let draft = Draft {
            text: String::new(),
            selection_start: 0,
            selection_end: 0,
        };
        self.save_project_draft(tab.draft_machine.clone(), tab.draft_buffer.clone(), draft)?;
        let draft_buffer = project_id(tab.draft_buffer)?;
        let owner = self.machine_id(&tab.machine)?;
        let local_session = self.local_project_session(owner, &tab.launch_buffer)?;
        if let Some(session) = local_session {
            let queue = self.send_queue(owner, session)?;
            let _state = queue.state.lock().await;
            for path in self.pending_paths(owner, session)? {
                match fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
            }
            self.with_draft(&tab.machine, session, |drafts| {
                drafts.capture_current(ComposerSnapshot::default());
                drafts.set_upload(None);
                futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)
            })?;
            voice::clear(&self.voice_session_directory(owner, session))?;
        }
        self.write_project_upload(&tab.draft_machine, draft_buffer, None)?;
        self.clear_project_voice(&tab.draft_machine, draft_buffer)?;
        self.clear_project_launch(&tab.machine, project_id(tab.launch_buffer)?)?;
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
            peers.retain(|peer| peer.peer_id != id);
            self.save_peers(&peers)?;
            store.peers = peers;
            store.peers.first().map(|peer| peer.peer_id.clone())
        };
        let previous = if fallback.is_none() {
            relay.take()
        } else {
            None
        };
        if let Some(client) = clients.remove(&owner) {
            client.retire();
        }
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

    pub async fn reconnect(
        &self,
        id: String,
        address: Option<String>,
    ) -> Result<Machine, MobileError> {
        let owner = self.machine_id(&id)?;
        let _dial = self.connection_gate(owner).await?;
        if let Some(address) = address.filter(|address| !address.trim().is_empty()) {
            let mut changes = self.network.subscribe();
            let generation = changes
                .borrow_and_update()
                .as_ref()
                .map(|network| network.generation);
            let peer = {
                let store = self.store()?;
                let peer = store
                    .peers
                    .iter()
                    .find(|peer| peer.peer_id == id)
                    .ok_or_else(state_error)?;
                peer.manual_route(&address).ok_or_else(|| {
                    if ConfirmedPeer::address_from_input(&address)
                        .is_some_and(|ip| !peer.is_address_enabled(&ip))
                    {
                        MobileError::message("Enable this LAN address first.")
                    } else {
                        MobileError::message("Enter the desktop’s local IPv4 address.")
                    }
                })?
            };
            let key = self.directory.join("pairing.key");
            let dial = farcaster_pairing::run(async move {
                let client = Client::connect_direct(load_or_create_identity(&key)?, &peer).await?;
                match client.request(Request::Projects).await? {
                    Response::Projects { .. } => Ok(client),
                    Response::Rejected(message) if message == "Invalid request." => Ok(client),
                    _ => Err(Error::Denied),
                }
            });
            let client = tokio::select! {
                _ = changes.changed() => return Err(network_changed()),
                result = dial => result?,
            };
            self.replace_client(Arc::new(client), generation).await?;
        } else {
            self.dial_peer(&id, owner, true).await?;
        }
        self.machines()?
            .into_iter()
            .find(|entry| entry.id == id)
            .ok_or_else(state_error)
    }

    pub async fn set_address_enabled(
        &self,
        id: String,
        address: String,
        enabled: bool,
    ) -> Result<(), MobileError> {
        let owner = self.machine_id(&id)?;
        let address = address.parse().map_err(|_| state_error())?;
        let _dial = self.connection_gate(owner).await?;
        let mut clients = self.clients.lock().await;
        {
            let mut store = self.store()?;
            let mut peers = store.peers.clone();
            let peer = peers
                .iter_mut()
                .find(|peer| peer.peer_id == id && peer.addresses.contains(&address))
                .ok_or_else(state_error)?;
            if peer.is_address_enabled(&address) == enabled {
                return Ok(());
            }
            peer.set_address_enabled(address, enabled);
            self.save_peers(&peers)?;
            store.peers = peers;
        }
        if let Some(client) = clients.get(&owner).filter(|client| {
            if enabled {
                client.relay_url().is_some()
            } else {
                client
                    .lan_address()
                    .is_some_and(|route| *route.ip() == address)
            }
        }) {
            client.retire();
            clients.remove(&owner);
        }
        Ok(())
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
        let owner = self.machine_id(&machine)?;
        if let Some(promoted) = self.promoted_session(owner, session)? {
            return self.chat_details(machine, promoted).await;
        }
        match self.chat_details(machine.clone(), session).await {
            Ok(details) => {
                self.clear_legacy_draft(MachineSessionId::new(
                    self.machine_id(&machine)?,
                    session,
                ))?;
                return Ok(details);
            }
            Err(MobileError::Failed { reason })
                if session < 0
                    && (reason == "Invalid request."
                        || reason == "This session is no longer available."
                            && self
                                .legacy_draft_marker(MachineSessionId::new(
                                    self.machine_id(&machine)?,
                                    session,
                                ))
                                .exists()) =>
            {
                let client = self.connected(&machine).await?;
                let chat = self.legacy_draft(client, session.saturating_abs()).await?;
                return Ok(ChatDetails {
                    chat: chat.into(),
                    controls: sessions::Controls::default().into(),
                });
            }
            Err(MobileError::Failed { reason })
                if session < 0 && reason == "This session is no longer available." => {}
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
        let client = self.connected(&machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        match self.rpc(client, Request::Archive { session }).await? {
            Response::Archived => Ok(()),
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
                legacy: false,
            }),
            Response::Rejected(reason) if reason == "Invalid request." => Ok(HarnessList {
                choices: vec![],
                preferred: None,
                legacy: true,
            }),
            other => Err(MobileError::from_response(other)),
        }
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
                    expected_project: Some(project_id),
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
                .filter_map(|project| project.locations)
                .find(|locations| locations.uid == project_id.0)
                .ok_or_else(|| {
                    MobileError::message("The project checkout changed. Choose it again.")
                }),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn create_chat(
        &self,
        machine: String,
        project: Vec<u8>,
        options: LaunchOptions,
    ) -> Result<Chat, MobileError> {
        match self
            .setup(&machine, project, launch_setup(options)?)
            .await?
        {
            Response::SessionInfo { session, .. } | Response::ChatStarted { session } => {
                self.clear_legacy_draft(session.id)?;
                Ok(session.into())
            }
            other => Err(MobileError::from_response(other)),
        }
    }

    pub fn project_draft(&self, machine: String, project: Vec<u8>) -> Result<Draft, MobileError> {
        let project = project_id(project)?;
        let path = self.project_path(&machine, project, "draft.json")?;
        if let Some(draft) = read_json(&path)? {
            return Ok(draft);
        }
        let text = self
            .store()?
            .legacy
            .project_preferences
            .get(&sessions::submission_key(project.0))
            .map(|state| state.draft.clone())
            .unwrap_or_default();
        let cursor = text.encode_utf16().count() as u32;
        Ok(Draft {
            text,
            selection_start: cursor,
            selection_end: cursor,
        })
    }

    pub fn save_project_draft(
        &self,
        machine: String,
        project: Vec<u8>,
        draft: Draft,
    ) -> Result<(), MobileError> {
        let path = self.project_path(&machine, project_id(project)?, "draft.json")?;
        fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
        Ok(drafts::write(&path, &draft)?)
    }

    pub fn project_attachment(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<Option<String>, MobileError> {
        Ok(self
            .read_project_upload(&machine, project_id(project)?)?
            .as_ref()
            .map(upload_label))
    }

    pub fn project_attachment_image(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<Option<Vec<u8>>, MobileError> {
        Ok(
            match self.read_project_upload(&machine, project_id(project)?)? {
                Some(Upload::Image(image)) => image.bytes(),
                _ => None,
            },
        )
    }

    pub fn set_project_attachment(
        &self,
        machine: String,
        project: Vec<u8>,
        name: String,
        bytes: Vec<u8>,
        image: bool,
    ) -> Result<(), MobileError> {
        let upload = decode_upload(&name, &bytes, image)?;
        self.write_project_upload(&machine, project_id(project)?, Some(upload))
    }

    pub fn clear_project_attachment(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<(), MobileError> {
        self.write_project_upload(&machine, project_id(project)?, None)
    }

    pub fn pending_project_launch(
        &self,
        machine: String,
        project: Vec<u8>,
        draft_project: Vec<u8>,
        import_legacy: bool,
    ) -> Result<Option<ProjectRecovery>, MobileError> {
        Ok(self
            .project_launch(
                &machine,
                project_id(project)?,
                project_id(draft_project)?,
                import_legacy,
            )?
            .map(|launch| ProjectRecovery {
                can_reconfigure: launch.can_reconfigure(),
                options: launch.options,
                draft: launch.draft,
                attachment: launch.attachment.as_ref().map(upload_label),
                missing_attachment: launch.missing_attachment,
                queued: launch.queued,
                failure_reason: launch.failure_reason,
            }))
    }

    pub async fn edit_project_launch(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<(), MobileError> {
        let _launch = self.launch.lock().await;
        self.clear_project_launch(&machine, project_id(project)?)
    }

    pub async fn reconfigure_project_launch(
        &self,
        tab_id: Vec<u8>,
        options: LaunchOptions,
    ) -> Result<(), MobileError> {
        let _launch = self.launch.lock().await;
        let tab = self.project_tab(&tab_id)?;
        let buffer = project_id(tab.launch_buffer)?;
        let path = self.project_path(&tab.machine, buffer, "launch.json")?;
        let mut attempt = read_json::<ProjectLaunch>(&path)?
            .filter(ProjectLaunch::can_reconfigure)
            .ok_or_else(|| {
                MobileError::message("This chat setup is no longer available to edit.")
            })?;
        if !self.project_has_messages(&tab.machine, &attempt)? {
            return Err(MobileError::message("There are no messages left to send."));
        }
        attempt.options = Some(options);
        attempt.queued = true;
        attempt.resolve_options = true;
        attempt.failure_reason = None;
        self.write_project_launch(&tab.machine, buffer, &attempt)
    }

    pub async fn queue_project_chat(
        &self,
        tab_id: Vec<u8>,
        mut options: Option<LaunchOptions>,
        draft: Draft,
    ) -> Result<QueuedProject, MobileError> {
        let _launch = self.launch.lock().await;
        let tab = self.project_tab(&tab_id)?;
        let buffer = project_id(tab.launch_buffer.clone())?;
        let draft_buffer = project_id(tab.draft_buffer.clone())?;
        if let Some(options) = &mut options {
            options.key.clear();
        }
        let mut attempt = self
            .project_launch(
                &tab.machine,
                buffer,
                draft_buffer,
                tab.legacy_machine.as_deref() == Some(tab.machine.as_str()),
            )?
            .unwrap_or(ProjectLaunch {
                options,
                submission: sessions::submission_id()?,
                draft: None,
                attachment: None,
                destination: None,
                staged: false,
                missing_attachment: false,
                queued: false,
                resolve_options: true,
                failure_reason: None,
                unkeyed_attempt: false,
                local_session: None,
            });
        if let Some(session) = attempt.local_session
            && attempt.staged
        {
            return Ok(QueuedProject {
                session,
                message: sessions::submission_key(attempt.submission),
            });
        }
        if attempt.missing_attachment {
            return Err(MobileError::message(
                "Edit the saved message to replace or remove its missing attachment.",
            ));
        }
        if attempt.draft.is_none() {
            let attachment = self.read_project_upload(&tab.draft_machine, draft_buffer)?;
            if (draft.text.trim().is_empty() && attachment.is_none())
                || draft.text.len() > sessions::MAX_PROMPT_BYTES
            {
                return Err(MobileError::message("Enter a message of up to 32 KB."));
            }
            self.save_project_draft(tab.draft_machine.clone(), tab.draft_buffer, draft.clone())?;
            attempt.draft = Some(draft);
            attempt.attachment = attachment;
        }
        attempt.failure_reason = None;
        attempt.unkeyed_attempt = false;
        attempt.queued = true;
        let owner = self.machine_id(&tab.machine)?;
        let session = attempt.local_session.unwrap_or_else(|| {
            let nonce = u128::from_le_bytes(attempt.submission);
            i64::MIN + (nonce & ((1 << 48) - 1)) as i64
        });
        attempt.local_session = Some(session);
        let reservation = self.project_outbox_path(owner, session);
        fs::create_dir_all(reservation.parent().ok_or_else(state_error)?)?;
        if let Some(reserved) = read_json::<Vec<u8>>(&reservation)?
            && reserved != tab.id
        {
            return Err(MobileError::message("Could not reserve a local draft."));
        }
        drafts::write(&reservation, &tab.id)?;
        self.write_project_launch(&tab.machine, buffer, &attempt)?;
        let queue = self.send_queue(owner, session)?;
        let _state = queue.state.lock().await;
        let key = sessions::submission_key(attempt.submission);
        if !attempt.staged {
            self.stage_project_first(owner, session, &attempt)?;
            attempt.finish_staging();
            self.write_project_launch(&tab.machine, buffer, &attempt)?;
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
            let buffer = project_id(tab.launch_buffer)?;
            let path = self.project_path(&tab.machine, buffer, "launch.json")?;
            match read_json::<ProjectLaunch>(&path) {
                Ok(Some(attempt))
                    if attempt.queued && self.project_has_messages(&tab.machine, &attempt)? =>
                {
                    waiting.push(WaitingProjectLaunch {
                        machine: tab.machine,
                        tab_id: tab.id,
                        key: sessions::submission_key(attempt.submission),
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
        let Some((tab, _, attempt)) = self.waiting_project(&waiting)? else {
            return Ok(ProjectLaunchDelivery::Changed);
        };
        let queue = if let Some(session) = attempt.local_session {
            Some(self.send_queue(self.machine_id(&tab.machine)?, session)?)
        } else {
            None
        };
        let _delivery = match &queue {
            Some(queue) => Some(queue.delivery.lock().await),
            None => None,
        };
        let (tab, buffer, mut attempt) = {
            let _launch = self.launch.lock().await;
            let Some((tab, buffer, mut attempt)) = self.waiting_project(&waiting)? else {
                return Ok(ProjectLaunchDelivery::Changed);
            };
            if let Some(session) = attempt.local_session
                && !attempt.staged
            {
                let owner = self.machine_id(&tab.machine)?;
                let queue = self.send_queue(owner, session)?;
                let _state = queue.state.lock().await;
                self.stage_project_first(owner, session, &attempt)?;
                attempt.finish_staging();
                self.write_project_launch(&tab.machine, buffer, &attempt)?;
            }
            (tab, buffer, attempt)
        };
        let result = if let Some(id) = attempt.destination {
            self.chat_details(tab.machine.clone(), id)
                .await
                .map(|details| details.chat)
        } else {
            self.create_queued_project(&waiting, &tab, buffer, &mut attempt)
                .await
        };
        let _launch = self.launch.lock().await;
        if self.waiting_project(&waiting)?.is_none() {
            return Ok(ProjectLaunchDelivery::Changed);
        }
        match result {
            Ok(chat) => {
                attempt.destination = Some(chat.id);
                self.write_project_launch(&tab.machine, buffer, &attempt)?;
                let start = self
                    .finish_project_launch(
                        tab.machine,
                        buffer,
                        (tab.draft_machine, tab.draft_buffer),
                        Some(tab.id),
                        &mut attempt,
                        chat,
                    )
                    .await?;
                Ok(ProjectLaunchDelivery::Started { start })
            }
            Err(MobileError::DesktopUnavailable) => Ok(ProjectLaunchDelivery::Waiting),
            Err(error) => {
                attempt.queued = false;
                attempt.failure_reason = Some(error.to_string());
                self.write_project_launch(&tab.machine, buffer, &attempt)?;
                if let Some(session) = attempt.local_session {
                    let owner = self.machine_id(&tab.machine)?;
                    let queue = self.send_queue(owner, session)?;
                    let _state = queue.state.lock().await;
                    if let Some((path, mut pending)) = self.pending_send(owner, session)? {
                        pending.unconfirmed(&path, error.to_string(), true)?;
                    }
                }
                Ok(ProjectLaunchDelivery::Changed)
            }
        }
    }

    pub async fn start_project_chat(
        &self,
        machine: String,
        project: Vec<u8>,
        draft_project: Vec<u8>,
        tab_id: Option<Vec<u8>>,
        mut options: Option<LaunchOptions>,
        draft: Draft,
    ) -> Result<ProjectStart, MobileError> {
        let _launch = self.launch.lock().await;
        let (local, draft_machine, import_legacy) = match &tab_id {
            Some(id) => {
                let store = self.store()?;
                let tab = store
                    .appearance
                    .project_tabs
                    .iter()
                    .find(|tab| {
                        tab.id == *id
                            && tab.machine == machine
                            && tab.project.id == project
                            && tab.draft_buffer == draft_project
                    })
                    .ok_or_else(|| MobileError::message("This draft is no longer available."))?;
                (
                    project_id(tab.launch_buffer.clone())?,
                    tab.draft_machine.clone(),
                    tab.legacy_machine.as_deref() == Some(machine.as_str()),
                )
            }
            None => (project_id(project.clone())?, machine.clone(), true),
        };
        let path = self.project_path(&machine, local, "launch.json")?;
        let draft_id = project_id(draft_project.clone())?;
        if let Some(options) = &mut options {
            options.key.clear();
        }
        let mut attempt = match self.project_launch(&machine, local, draft_id, import_legacy)? {
            Some(attempt) if attempt.options == options => attempt,
            Some(_) => {
                return Err(MobileError::message(
                    "Retry or edit the saved first message.",
                ));
            }
            None => ProjectLaunch {
                options: options.clone(),
                submission: sessions::submission_id()?,
                draft: None,
                attachment: None,
                destination: None,
                staged: false,
                missing_attachment: false,
                queued: false,
                resolve_options: false,
                failure_reason: None,
                unkeyed_attempt: false,
                local_session: None,
            },
        };
        if attempt.missing_attachment {
            return Err(MobileError::message(
                "Edit the saved message to replace or remove its missing attachment.",
            ));
        }
        if attempt.draft.is_none() {
            let attachment = self.read_project_upload(&draft_machine, draft_id)?;
            if (draft.text.trim().is_empty() && attachment.is_none())
                || draft.text.len() > sessions::MAX_PROMPT_BYTES
            {
                return Err(MobileError::message("Enter a message of up to 32 KB."));
            }
            self.save_project_draft(draft_machine.clone(), draft_project.clone(), draft.clone())?;
            attempt.draft = Some(draft);
            attempt.attachment = attachment;
        }
        fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
        drafts::write(&path, &attempt)?;
        let chat = match attempt.destination {
            Some(id) => self.chat_details(machine.clone(), id).await?.chat,
            None => {
                let chat = match attempt.options.clone() {
                    Some(mut setup) => {
                        setup.key = attempt.submission.to_vec();
                        self.create_chat(machine.clone(), project, setup).await?
                    }
                    None => self.new_chat(machine.clone(), Some(project)).await?,
                };
                attempt.destination = Some(chat.id);
                drafts::write(&path, &attempt)?;
                chat
            }
        };
        self.finish_project_launch(
            machine,
            local,
            (draft_machine, draft_project),
            tab_id,
            &mut attempt,
            chat,
        )
        .await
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

    pub fn attachment(&self, machine: String, session: i64) -> Result<Option<String>, MobileError> {
        self.with_draft(&machine, session, |drafts| {
            Ok(drafts.current_upload().as_ref().map(upload_label))
        })
    }

    pub fn attachment_image(
        &self,
        machine: String,
        session: i64,
    ) -> Result<Option<Vec<u8>>, MobileError> {
        self.with_draft(&machine, session, |drafts| {
            Ok(match drafts.current_upload() {
                Some(Upload::Image(image)) => image.bytes(),
                _ => None,
            })
        })
    }

    pub fn set_attachment(
        &self,
        machine: String,
        session: i64,
        name: String,
        bytes: Vec<u8>,
        image: bool,
    ) -> Result<(), MobileError> {
        let upload = decode_upload(&name, &bytes, image)?;
        self.write_attachment(&machine, session, Some(upload))
    }

    pub fn clear_attachment(&self, machine: String, session: i64) -> Result<(), MobileError> {
        self.write_attachment(&machine, session, None)
    }
}

impl MobileClient {
    fn project_outbox_path(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("compose-project-outbox")
            .join(owner.to_string())
            .join(format!("{session}.json"))
    }

    pub(super) fn project_outbox_tab(
        &self,
        owner: DeviceId,
        session: i64,
    ) -> Result<Option<Vec<u8>>, MobileError> {
        if session >= 0 {
            return Ok(None);
        }
        Ok(read_json(&self.project_outbox_path(owner, session))?)
    }

    pub(super) fn queued_project_submission(
        &self,
        owner: DeviceId,
        session: i64,
    ) -> Result<Option<[u8; 16]>, MobileError> {
        let Some(tab_id) = self.project_outbox_tab(owner, session)? else {
            return Ok(None);
        };
        let tab = self.project_tab(&tab_id)?;
        let buffer = project_id(tab.launch_buffer)?;
        let path = self.project_path_for(owner, buffer, "launch.json");
        Ok(read_json::<ProjectLaunch>(&path)?
            .filter(|attempt| attempt.queued && attempt.local_session == Some(session))
            .map(|attempt| attempt.submission))
    }

    fn local_project_session(
        &self,
        owner: DeviceId,
        buffer: &[u8],
    ) -> Result<Option<i64>, MobileError> {
        let buffer = project_id(buffer.to_vec())?;
        let path = self.project_path_for(owner, buffer, "launch.json");
        Ok(read_json::<ProjectLaunch>(&path)?.and_then(|attempt| attempt.local_session))
    }

    fn project_has_messages(
        &self,
        machine: &str,
        attempt: &ProjectLaunch,
    ) -> Result<bool, MobileError> {
        if let Some(session) = attempt.local_session
            && attempt.staged
        {
            let owner = self.machine_id(machine)?;
            return Ok(
                attempt.destination.is_some() || self.pending_send(owner, session)?.is_some()
            );
        }
        Ok(true)
    }

    pub(super) async fn retry_local_project(
        &self,
        owner: DeviceId,
        session: i64,
        tab_id: Vec<u8>,
        key: &str,
    ) -> Result<bool, MobileError> {
        let _launch = self.launch.lock().await;
        if self.promoted_session(owner, session)?.is_some() {
            return Ok(false);
        }
        let tab = self.project_tab(&tab_id)?;
        let buffer = project_id(tab.launch_buffer)?;
        let path = self.project_path(&tab.machine, buffer, "launch.json")?;
        let Some(mut attempt) = read_json::<ProjectLaunch>(&path)? else {
            return Ok(true);
        };
        if attempt.queued {
            return Ok(true);
        }
        let queue = self.send_queue(owner, session)?;
        let _state = queue.state.lock().await;
        if let Some((path, mut pending)) = self.pending_by_key(owner, session, key)? {
            pending.waiting_for_connection = true;
            drafts::write(&path, &pending)?;
            attempt.queued = true;
            attempt.failure_reason = None;
            attempt.unkeyed_attempt = false;
            self.write_project_launch(&tab.machine, buffer, &attempt)?;
        }
        Ok(true)
    }

    fn stage_project_first(
        &self,
        owner: DeviceId,
        session: i64,
        attempt: &ProjectLaunch,
    ) -> Result<(), MobileError> {
        let key = sessions::submission_key(attempt.submission);
        if self.pending_by_key(owner, session, &key)?.is_none() {
            let path = self.next_pending_path(owner, session, &key)?;
            let pending = PendingSend {
                id: attempt.submission,
                text: attempt.draft.as_ref().ok_or_else(state_error)?.text.clone(),
                steer: false,
                attachment: attempt.attachment.clone(),
                composer_attachment: None,
                voice: false,
                voice_source: None,
                detached_draft: true,
                waiting_for_connection: true,
                retry_requested: false,
                failed: false,
                failure_reason: None,
            };
            fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
            drafts::write(&path, &pending)?;
        }
        Ok(())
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
        waiting: &WaitingProjectLaunch,
    ) -> Result<Option<(ProjectTab, sessions::ProjectId, ProjectLaunch)>, MobileError> {
        let Some(tab) = self
            .store()?
            .appearance
            .project_tabs
            .iter()
            .find(|tab| tab.id == waiting.tab_id && tab.machine == waiting.machine)
            .cloned()
        else {
            return Ok(None);
        };
        let buffer = project_id(tab.launch_buffer.clone())?;
        let path = self.project_path(&tab.machine, buffer, "launch.json")?;
        let launch = read_json::<ProjectLaunch>(&path)?.filter(|attempt| {
            attempt.queued && sessions::submission_key(attempt.submission) == waiting.key
        });
        match launch {
            Some(attempt) if self.project_has_messages(&tab.machine, &attempt)? => {
                Ok(Some((tab, buffer, attempt)))
            }
            _ => Ok(None),
        }
    }

    fn write_project_launch(
        &self,
        machine: &str,
        buffer: sessions::ProjectId,
        attempt: &ProjectLaunch,
    ) -> Result<(), MobileError> {
        let path = self.project_path(machine, buffer, "launch.json")?;
        fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
        Ok(drafts::write(&path, attempt)?)
    }

    async fn create_queued_project(
        &self,
        waiting: &WaitingProjectLaunch,
        tab: &ProjectTab,
        buffer: sessions::ProjectId,
        attempt: &mut ProjectLaunch,
    ) -> Result<Chat, MobileError> {
        if attempt.unkeyed_attempt {
            return Err(MobileError::message(
                "Chat creation could not be confirmed. Check the session list before retrying.",
            ));
        }
        let client = self.connected(&tab.machine).await?;
        if attempt.resolve_options {
            if attempt
                .options
                .as_ref()
                .is_none_or(|options| options.backend.is_empty() || options.model.is_empty())
            {
                attempt.options = self
                    .project_launch_defaults(tab, attempt.options.take())
                    .await?;
            }
            attempt.resolve_options = false;
        }
        let project = MachineProjectId {
            machine: client.machine(),
            local: project_id(tab.project.id.clone())?,
        };
        let request = match attempt.options.clone() {
            Some(mut options) => {
                options.key = attempt.submission.to_vec();
                Request::SetupChat {
                    project,
                    setup: launch_setup(options)?,
                }
            }
            None => Request::NewProjectDraft { project },
        };
        let keyed = matches!(
            &request,
            Request::SetupChat {
                setup: ChatSetup::Launch { .. },
                ..
            }
        );
        {
            let _launch = self.launch.lock().await;
            if self.waiting_project(waiting)?.is_none() {
                return Err(MobileError::message("This draft is no longer available."));
            }
            attempt.unkeyed_attempt = !keyed;
            self.write_project_launch(&tab.machine, buffer, attempt)?;
        }
        let started = Arc::new(AtomicBool::new(false));
        let response = farcaster_pairing::run({
            let (client, started) = (client.clone(), started.clone());
            async move { client.request_tracked(request, &started).await }
        })
        .await;
        match response {
            Ok(Response::SessionInfo { session, .. } | Response::ChatStarted { session }) => {
                self.clear_legacy_draft(session.id)?;
                Ok(session.into())
            }
            Ok(other) => {
                if matches!(other, Response::Rejected(_) | Response::ApprovalRequired(_)) {
                    attempt.unkeyed_attempt = false;
                }
                Err(MobileError::from_response(other))
            }
            Err(error) => {
                let error: MobileError = error.into();
                if matches!(error, MobileError::DesktopUnavailable) {
                    self.forget_connection(&client).await;
                    if !keyed && started.load(Ordering::Acquire) {
                        return Err(MobileError::message(
                            "Chat creation could not be confirmed. Check the session list before retrying.",
                        ));
                    }
                    let _launch = self.launch.lock().await;
                    if self.waiting_project(waiting)?.is_some() {
                        attempt.unkeyed_attempt = false;
                        self.write_project_launch(&tab.machine, buffer, attempt)?;
                    }
                }
                Err(error)
            }
        }
    }

    async fn project_launch_defaults(
        &self,
        tab: &ProjectTab,
        selection: Option<LaunchOptions>,
    ) -> Result<Option<LaunchOptions>, MobileError> {
        let harnesses = self
            .harnesses(tab.machine.clone(), tab.project.id.clone())
            .await?;
        if harnesses.legacy {
            return Ok(None);
        }
        let mut options = selection.unwrap_or_else(|| LaunchOptions {
            project_uid: tab
                .project
                .locations
                .as_ref()
                .map(|value| value.uid.clone())
                .unwrap_or_default(),
            mode_revision: tab
                .project
                .locations
                .as_ref()
                .map_or(0, |value| value.revision),
            new_directory: tab
                .project
                .locations
                .as_ref()
                .is_some_and(|value| value.new_directory),
            directory: None,
            key: Vec::new(),
            backend: String::new(),
            profile: None,
            provider: String::new(),
            model: String::new(),
            effort: None,
        });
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
        Ok(Some(options))
    }

    async fn finish_project_launch(
        &self,
        machine: String,
        local: sessions::ProjectId,
        (draft_machine, draft_project): (String, Vec<u8>),
        tab_id: Option<Vec<u8>>,
        attempt: &mut ProjectLaunch,
        chat: Chat,
    ) -> Result<ProjectStart, MobileError> {
        let path = self.project_path(&machine, local, "launch.json")?;
        let draft_id = project_id(draft_project.clone())?;
        let owner = self.machine_id(&machine)?;
        let source = attempt
            .local_session
            .map(|id| self.send_queue(owner, id))
            .transpose()?;
        let _source = match &source {
            Some(source) => Some(source.state.lock().await),
            None => None,
        };
        let queue = self.send_queue(owner, chat.id)?;
        let _state = queue.state.lock().await;
        let key = sessions::submission_key(attempt.submission);
        let staged = if let Some(source) = attempt.local_session {
            if self.promoted_session(owner, source)?.is_none() {
                if let Some((path, mut pending)) = self.pending_send(owner, source)?
                    && pending.failed
                {
                    pending.failed = false;
                    pending.failure_reason = None;
                    pending.waiting_for_connection = true;
                    drafts::write(&path, &pending)?;
                }
                self.with_draft_buffer(&machine, source, false, |drafts| {
                    drafts.promote(&source.to_string(), chat.id.to_string());
                    futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)?;
                    self.move_pending(owner, source, chat.id, None)
                })?;
            }
            self.pending_by_key(owner, chat.id, &key)?.is_some()
        } else if attempt.staged {
            self.pending_by_key(owner, chat.id, &key)?.is_some()
        } else {
            self.stage_project_first(owner, chat.id, attempt)?;
            attempt.staged = true;
            drafts::write(&path, &attempt)?;
            true
        };
        self.update_appearance(|state| {
            if let Some(id) = &tab_id {
                state.project_tabs.retain(|tab| tab.id != *id);
            }
            if tab_id.is_none() || state.active_project_tab == tab_id {
                state.machine = Some(machine.clone());
                state.session = Some(chat.id);
                state.active_project_tab = None;
            }
        })?;
        let empty = Draft {
            text: String::new(),
            selection_start: 0,
            selection_end: 0,
        };
        let cleanup = self
            .save_project_draft(draft_machine.clone(), draft_project, empty)
            .and_then(|_| self.write_project_upload(&draft_machine, draft_id, None))
            .and_then(|_| self.clear_project_voice(&draft_machine, draft_id))
            .and_then(|_| self.mark_project_launch_imported(&machine, local))
            .and_then(|_| fs::remove_file(path).map_err(MobileError::from));
        Ok(ProjectStart {
            chat,
            issue: cleanup.err().map(|error| error.to_string()),
            queued_message: staged.then_some(key),
            tab_retired: tab_id.is_some(),
        })
    }

    fn clear_project_launch(
        &self,
        machine: &str,
        project: sessions::ProjectId,
    ) -> Result<(), MobileError> {
        let path = self.project_path(machine, project, "launch.json")?;
        self.mark_project_launch_imported(machine, project)?;
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn project_launch(
        &self,
        machine: &str,
        project: sessions::ProjectId,
        draft_project: sessions::ProjectId,
        import_legacy: bool,
    ) -> Result<Option<ProjectLaunch>, MobileError> {
        let path = self.project_path(machine, project, "launch.json")?;
        if let Some(launch) = read_json(&path)? {
            return Ok(Some(launch));
        }
        if !import_legacy
            || self
                .project_path(machine, project, "launch-imported")?
                .exists()
        {
            return Ok(None);
        }
        let owner = self.machine_id(machine)?;
        let preference = {
            let store = self.store()?;
            store
                .legacy
                .project_preferences
                .get(&sessions::submission_key(draft_project.0))
                .and_then(|pref| Some((pref.draft.clone(), pref.upload, pref.launch.clone()?)))
        };
        let Some((
            text,
            saved_upload,
            LegacyProjectLaunch {
                machine: launch_machine,
                setup,
            },
        )) = preference
        else {
            return Ok(None);
        };
        if launch_machine != owner {
            return Ok(None);
        }
        let ChatSetup::Launch {
            expected_project,
            mode_revision,
            new_directory,
            key,
            directory,
            backend,
            profile,
            provider,
            model,
            effort,
        } = setup
        else {
            return Ok(None);
        };
        let attachment = self.read_project_upload(machine, draft_project)?;
        let missing_attachment = saved_upload.is_some() && attachment.is_none();
        let cursor = text.encode_utf16().count() as u32;
        Ok(Some(ProjectLaunch {
            options: Some(LaunchOptions {
                project_uid: expected_project
                    .map(|project| project.0.to_vec())
                    .unwrap_or_default(),
                mode_revision,
                new_directory,
                directory: directory.map(|id| id.0.to_vec()),
                key: vec![],
                backend,
                profile,
                provider,
                model,
                effort,
            }),
            submission: key,
            draft: Some(Draft {
                text,
                selection_start: cursor,
                selection_end: cursor,
            }),
            attachment,
            destination: None,
            staged: false,
            missing_attachment,
            queued: false,
            resolve_options: false,
            failure_reason: None,
            unkeyed_attempt: false,
            local_session: None,
        }))
    }

    fn mark_project_launch_imported(
        &self,
        machine: &str,
        project: sessions::ProjectId,
    ) -> Result<(), MobileError> {
        let path = self.project_path(machine, project, "launch-imported")?;
        fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
        Ok(drafts::write(&path, &true)?)
    }

    fn read_project_upload(
        &self,
        machine: &str,
        project: sessions::ProjectId,
    ) -> Result<Option<Upload>, MobileError> {
        let path = self.project_path(machine, project, "attachment.json")?;
        if let Some(upload) = read_json(&path)? {
            return Ok(upload);
        }
        let legacy = self
            .store()?
            .legacy
            .project_preferences
            .get(&sessions::submission_key(project.0))
            .and_then(|state| state.upload);
        match legacy {
            Some(id) => Ok(read_json(
                &self
                    .directory
                    .join("project-drafts")
                    .join(sessions::submission_key(id)),
            )?),
            None => Ok(None),
        }
    }

    fn write_project_upload(
        &self,
        machine: &str,
        project: sessions::ProjectId,
        upload: Option<Upload>,
    ) -> Result<(), MobileError> {
        let path = self.project_path(machine, project, "attachment.json")?;
        fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
        Ok(drafts::write(&path, &upload)?)
    }

    pub(super) fn project_legacy_recording(
        &self,
        project: sessions::ProjectId,
    ) -> Result<Option<([u8; 16], PathBuf)>, MobileError> {
        let id = self
            .store()?
            .legacy
            .project_preferences
            .get(&sessions::submission_key(project.0))
            .and_then(|state| state.recording);
        Ok(id.map(|id| {
            (
                id,
                self.directory
                    .join("project-drafts")
                    .join(sessions::submission_key(id)),
            )
        }))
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
            .join("compose-projects")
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
        drafts::write(&self.directory.join("compose-settings.json"), &appearance)?;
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
        if !name.is_empty() {
            let _ = self.rpc(client.clone(), Request::Identify { name }).await;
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

    fn write_attachment(
        &self,
        machine: &str,
        session: i64,
        upload: Option<Upload>,
    ) -> Result<(), MobileError> {
        self.with_draft(machine, session, |drafts| {
            drafts.set_upload(upload);
            futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)
        })
    }
}

pub(super) fn project_id(bytes: Vec<u8>) -> Result<sessions::ProjectId, MobileError> {
    Ok(sessions::ProjectId(
        bytes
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
