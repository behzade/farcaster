mod features;
mod voice;
pub use features::*;
pub use voice::*;

use std::{
    collections::{BTreeSet, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use farcaster_conversation::{
    RunStatus, ToolExecutionState, ToolReviewState, TranscriptItem, TranscriptKind,
    activity::{ActivityPart, activity_header_for_parts},
    transcript_loading::TranscriptRead,
};
use farcaster_pairing::{
    DeviceId, Error, Invite, PairingEndpoint, PendingConfirmation, load_or_create_identity,
    sessions::{
        self, Client, Delivery, Ipv4Subnet, MachineProjectId, MachineSessionId, RelaySession,
        RemoteRequest as Request, RemoteResponse as Response, RemoteSession, parse_relay_url,
        with_relay_fallback,
    },
};
use farcaster_sessions::ComposerSnapshot;
use serde::{Deserialize, Serialize};

use crate::{
    ConfirmedPeer, LegacyDraft, Upload,
    drafts::{self, Drafts},
    remote::{self, RemoteFailure},
};

#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "bindings", derive(uniffi::Error))]
pub enum MobileError {
    #[error("{reason}")]
    Failed { reason: String },
    #[error("The paired desktop is unavailable.")]
    DesktopUnavailable,
    #[error("This message is being sent.")]
    MessageSending,
}

impl MobileError {
    fn message(reason: impl Into<String>) -> Self {
        Self::Failed {
            reason: reason.into(),
        }
    }

    fn from_response(response: Response) -> Self {
        match response {
            Response::Rejected(reason) => Self::message(reason),
            Response::ApprovalRequired(reason) => Self::message(reason),
            _ => Self::message("Unexpected response from the paired desktop."),
        }
    }
}

impl From<Error> for MobileError {
    fn from(error: Error) -> Self {
        match error {
            Error::Connection | Error::Timeout => Self::DesktopUnavailable,
            Error::Io(ref error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NetworkDown
                        | io::ErrorKind::NetworkUnreachable
                        | io::ErrorKind::HostUnreachable
                        | io::ErrorKind::NotConnected
                ) =>
            {
                Self::DesktopUnavailable
            }
            _ => Self::message(error.to_string()),
        }
    }
}

impl From<String> for MobileError {
    fn from(reason: String) -> Self {
        Self::message(reason)
    }
}

impl From<io::Error> for MobileError {
    fn from(error: io::Error) -> Self {
        Self::message(error.to_string())
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
#[derive(Debug)]
pub struct Machine {
    pub id: String,
    pub label: String,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
#[derive(Debug, Eq, PartialEq)]
pub enum ConnectionRoute {
    Direct { address: String },
    Relay,
}

impl From<&Client> for ConnectionRoute {
    fn from(client: &Client) -> Self {
        match client.lan_address() {
            Some(address) => Self::Direct {
                address: address.ip().to_string(),
            },
            None => Self::Relay,
        }
    }
}

enum Dial {
    Automatic,
    Reconnect(Option<String>),
    PreferDirect(Arc<Client>),
}

#[derive(Default)]
struct DialState {
    unavailable_at: Option<Instant>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
#[derive(Clone)]
pub struct LanNetwork {
    pub generation: u64,
    pub routes: Vec<LanRoute>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
#[derive(Clone)]
pub struct LanRoute {
    pub address: u32,
    pub prefix_length: u8,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Chat {
    pub id: i64,
    pub title: String,
    pub project: String,
    pub backend: String,
    pub drawer: crate::catalog::DrawerSession,
    pub preview: String,
    pub draft: bool,
    pub running: bool,
    pub status: Option<String>,
}

impl From<RemoteSession> for Chat {
    fn from(chat: RemoteSession) -> Self {
        Self {
            id: chat.id.local,
            drawer: crate::catalog::DrawerSession::from(&chat),
            title: chat.title,
            project: chat.project,
            backend: chat.backend,
            preview: chat.preview,
            draft: chat.draft,
            running: chat.running,
            status: chat.status.map(|status| status.label().to_owned()),
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct CatalogPage {
    pub chats: Vec<Chat>,
    pub next_offset: Option<u32>,
}

#[derive(Clone, Deserialize, Serialize)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Project {
    pub id: Vec<u8>,
    pub name: String,
    pub locations: Option<ProjectLocations>,
    pub legacy: bool,
    pub recent_session: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_ms: Option<u64>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum RowKind {
    User,
    Assistant,
    Thinking,
    Tool,
    Error,
    Notice,
}

impl From<TranscriptKind> for RowKind {
    fn from(kind: TranscriptKind) -> Self {
        match kind {
            TranscriptKind::User => Self::User,
            TranscriptKind::Assistant
            | TranscriptKind::AgentResult
            | TranscriptKind::PeerMessage => Self::Assistant,
            TranscriptKind::Thinking => Self::Thinking,
            TranscriptKind::Tool => Self::Tool,
            TranscriptKind::Error => Self::Error,
            TranscriptKind::Notice | TranscriptKind::Compaction(_) | TranscriptKind::Custom => {
                Self::Notice
            }
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Row {
    pub index: u64,
    pub kind: RowKind,
    pub label: String,
    pub text: String,
    pub attachments: Vec<String>,
    pub output: String,
    pub streaming: bool,
    pub html: Option<String>,
    pub activity: Option<ActivityPart>,
    pub tool: Option<ActivityTool>,
    pub submission_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum ActivityToolStatus {
    AwaitingApproval,
    Rejected,
    Running,
    Succeeded,
    Failed,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ActivityTool {
    pub status: Option<ActivityToolStatus>,
    pub command: Option<String>,
    pub targets: Vec<String>,
    pub review_detail: Option<String>,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
}

impl ActivityTool {
    fn from_item(item: &TranscriptItem, text: &mut String) -> Option<Self> {
        if item.kind != TranscriptKind::Tool {
            return None;
        }
        let review = item.tool_review.as_ref();
        let status = match review.map(|review| review.state) {
            Some(ToolReviewState::Reviewing) => Some(ActivityToolStatus::AwaitingApproval),
            Some(ToolReviewState::Blocked) => Some(ActivityToolStatus::Rejected),
            _ => match item.tool_execution_state() {
                Some(ToolExecutionState::Running) => Some(ActivityToolStatus::Running),
                Some(ToolExecutionState::Succeeded) => Some(ActivityToolStatus::Succeeded),
                Some(ToolExecutionState::Failed) => Some(ActivityToolStatus::Failed),
                _ => None,
            },
        };
        let details = item.tool_details.as_deref();
        let command = details
            .and_then(|details| details.display_command())
            .map(|command| command.into_owned());
        let presentation = item.tool_presentation.as_ref();
        let path = presentation.map(|tool| tool.path());
        let mut targets = Vec::new();
        for target in details
            .into_iter()
            .flat_map(|details| details.metadata.targets.iter().map(String::as_str))
            .chain(path)
            .filter(|target| !target.trim().is_empty())
        {
            if !targets.iter().any(|seen| seen == target) {
                targets.push(target.to_owned());
            }
        }
        if let Some(remaining) = details.and_then(|details| {
            details.remaining_arguments(text, |field, value| {
                (field == "command" && command.is_some())
                    || (matches!(field, "path" | "file_path" | "filePath" | "target")
                        && value
                            .as_str()
                            .is_some_and(|path| targets.iter().any(|target| target == path)))
            })
        }) {
            *text = remaining;
        }
        Some(Self {
            status,
            command,
            targets,
            review_detail: review.and_then(|review| review.detail.clone()),
            additions: presentation.map(|tool| tool.counts().0 as u64),
            deletions: presentation.map(|tool| tool.counts().1 as u64),
        })
    }
}

#[cfg(feature = "bindings")]
mod activity_binding {
    use farcaster_conversation::activity::{ActivityPart, ToolCategory};

    #[uniffi::remote(Enum)]
    enum ToolCategory {
        Read,
        Search,
        List,
        Change,
        Execute,
        Fetch,
        Delegate,
        Other,
    }

    #[uniffi::remote(Record)]
    struct ActivityPart {
        category: Option<ToolCategory>,
        custom_title: Option<String>,
        live: bool,
    }
}

#[cfg_attr(feature = "bindings", uniffi::export)]
pub fn activity_heading(parts: Vec<ActivityPart>) -> String {
    activity_header_for_parts(parts.into_iter())
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct HistoryPage {
    pub revision: u64,
    pub first: u64,
    pub total: u64,
    pub rows: Vec<Row>,
    pub running: bool,
    pub status: Option<String>,
    pub questions: Option<Questions>,
    pub context_percent: Option<u8>,
    pub queued: Vec<String>,
    pub steering: Vec<String>,
    pub submission_ids: Vec<String>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum HistoryUpdate {
    Unchanged,
    Missing,
    Page { page: HistoryPage },
}

#[derive(Clone, Deserialize, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Draft {
    pub text: String,
    pub selection_start: u32,
    pub selection_end: u32,
}

impl From<ComposerSnapshot> for Draft {
    fn from(snapshot: ComposerSnapshot) -> Self {
        let selection = snapshot.restore_range();
        let as_utf16 = |byte: usize| {
            snapshot.text[..snapshot.text.floor_char_boundary(byte)]
                .encode_utf16()
                .count() as u32
        };
        Self {
            selection_start: as_utf16(selection.start),
            selection_end: as_utf16(selection.end),
            text: snapshot.text,
        }
    }
}

impl From<Draft> for ComposerSnapshot {
    fn from(draft: Draft) -> Self {
        let as_byte = |units: u32| {
            let mut used = 0;
            for (byte, ch) in draft.text.char_indices() {
                used += ch.len_utf16() as u32;
                if used > units {
                    return byte;
                }
            }
            draft.text.len()
        };
        let start = as_byte(draft.selection_start);
        let end = as_byte(draft.selection_end);
        Self::new(draft.text, end, start..end)
    }
}

#[derive(Deserialize, Serialize)]
struct PendingSend {
    id: [u8; 16],
    text: String,
    steer: bool,
    #[serde(default)]
    attachment: Option<Upload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    composer_attachment: Option<Upload>,
    #[serde(default)]
    voice: bool,
    #[serde(default)]
    voice_source: Option<i64>,
    #[serde(default)]
    detached_draft: bool,
    #[serde(default)]
    waiting_for_connection: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    retry_requested: bool,
    #[serde(default)]
    failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure_reason: Option<String>,
}

impl PendingSend {
    fn queued(&self) -> bool {
        self.waiting_for_connection || self.retry_requested
    }

    fn unconfirmed(
        &mut self,
        path: &Path,
        reason: String,
        failed: bool,
    ) -> Result<SendResult, MobileError> {
        self.waiting_for_connection = false;
        self.retry_requested = false;
        self.failed = failed;
        self.failure_reason = Some(reason.clone());
        drafts::write(path, self)?;
        Ok(SendResult::Unconfirmed { reason })
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum SendResult {
    Submitted { cleared_draft: Option<String> },
    Started { chat: Chat },
    WaitingForConnection,
    Unconfirmed { reason: String },
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct PendingReceipt {
    pub cleared_draft: Option<String>,
    pub pending: Vec<PendingMessage>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct PendingMessage {
    pub key: String,
    pub text: String,
    pub attachment: Option<String>,
    pub waiting_for_connection: bool,
    pub voice: bool,
    pub failed: bool,
    pub can_retry: bool,
    pub failure_reason: Option<String>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct WaitingMessage {
    pub machine: String,
    pub session: i64,
    pub key: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(untagged)]
enum SavedSession {
    Qualified(MachineSessionId),
    Local(i64),
}

impl SavedSession {
    fn resolve(self, owner: DeviceId) -> Option<i64> {
        match self {
            Self::Local(id) => Some(id),
            Self::Qualified(id) => (id.machine == owner).then_some(id.local),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct LegacyCheckpoint {
    authenticated_peer: Option<ConfirmedPeer>,
    machines: Vec<LegacyMachine>,
    legacy_draft: Option<LegacyDraft>,
    remote_session_id: Option<SavedSession>,
    desktop_draft: bool,
    draft: String,
    #[serde(alias = "draft_image")]
    draft_attachment: Option<Upload>,
    theme: String,
    group_sessions_by_project: bool,
    device_name: String,
    pending_prompts: Vec<LegacyPrompt>,
    project_preferences: HashMap<String, LegacyProjectDraft>,
}

#[derive(Deserialize)]
struct LegacyMachine {
    peer: ConfirmedPeer,
    #[serde(default)]
    selected: Option<SavedSession>,
    #[serde(default)]
    desktop_draft: bool,
    #[serde(default)]
    pending: Vec<LegacyPrompt>,
}

#[derive(Deserialize)]
struct LegacyPrompt {
    session: SavedSession,
    id: [u8; 16],
    text: String,
    #[serde(default, alias = "image")]
    attachment: Option<Upload>,
}

struct Store {
    peers: Vec<ConfirmedPeer>,
    drafts: HashMap<DeviceId, Drafts>,
    legacy: LegacyCheckpoint,
    appearance: Appearance,
}

impl Store {
    fn peer(&self, id: &str) -> Option<&ConfirmedPeer> {
        self.peers.iter().find(|peer| peer.peer_id == id)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeliveryPhase {
    Preparing,
    Sending,
    Dismissed,
}

struct DeliveryAttempt {
    key: String,
    path: PathBuf,
    phase: tokio::sync::watch::Sender<DeliveryPhase>,
    prior_uncertain: bool,
}

#[derive(Default)]
struct SendQueue {
    // Local mutations can proceed while the delivery owner waits on the desktop.
    state: tokio::sync::Mutex<Weak<DeliveryAttempt>>,
    delivery: tokio::sync::Mutex<()>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Object))]
pub struct MobileClient {
    directory: PathBuf,
    store: Mutex<Store>,
    clients: tokio::sync::Mutex<HashMap<DeviceId, Arc<Client>>>,
    routes_changed: tokio::sync::Notify,
    relay: tokio::sync::Mutex<Option<RelaySession>>,
    network: tokio::sync::watch::Sender<Option<LanNetwork>>,
    dials: Mutex<HashMap<DeviceId, Arc<tokio::sync::Mutex<DialState>>>>,
    transcriptions: Mutex<HashMap<DeviceId, Arc<tokio::sync::Mutex<()>>>>,
    sends: Mutex<HashMap<(DeviceId, i64), Arc<SendQueue>>>,
    launch: tokio::sync::Mutex<()>,
    markdown: Mutex<HashMap<String, Option<String>>>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Object))]
pub struct PairingConfirmation {
    code: String,
    pending: Mutex<Option<(PairingEndpoint, PendingConfirmation)>>,
}

#[cfg_attr(feature = "bindings", uniffi::export)]
impl PairingConfirmation {
    pub fn code(&self) -> String {
        self.code.clone()
    }
}

impl MobileClient {
    pub fn open(directory: String) -> Result<Self, MobileError> {
        let directory = PathBuf::from(directory);
        let legacy: LegacyCheckpoint =
            read_json(&directory.join("replay.json"))?.unwrap_or_default();
        let machines_path = directory.join("compose-machines.json");
        let saved = read_json::<Vec<serde_json::Value>>(&machines_path)?;
        let migrate = saved.as_ref().is_none_or(|peers| {
            peers.iter().any(|peer| {
                ["host", "previous_addresses", "disabled_addresses"]
                    .iter()
                    .any(|field| peer.get(field).is_some())
            })
        });
        let peers = match saved {
            Some(peers) => serde_json::from_value::<Vec<ConfirmedPeer>>(peers.into())
                .map_err(io::Error::from)?,
            None => legacy
                .authenticated_peer
                .iter()
                .cloned()
                .chain(legacy.machines.iter().map(|machine| machine.peer.clone()))
                .collect(),
        };
        let mut valid = Vec::<ConfirmedPeer>::new();
        for mut peer in peers.into_iter().filter_map(ConfirmedPeer::validate) {
            // Mobile discovers routes by identity, even for previously disabled IPs.
            peer.disabled_addresses.clear();
            if let Some(entry) = valid.iter_mut().find(|entry| entry.peer_id == peer.peer_id) {
                for address in peer.addresses {
                    entry.add_address(address);
                }
            } else {
                valid.push(peer);
            }
        }
        let mut appearance = read_json(&directory.join("compose-settings.json"))?
            .unwrap_or_else(|| Appearance::legacy(&legacy, &valid));
        if let Some(saved) = &appearance.relay_url
            && let Ok(url) = parse_relay_url(saved)
        {
            appearance.relay_url = url.map(|url| url.to_string());
        }
        features::import_pending(&directory, &legacy, &valid)?;
        if migrate && !valid.is_empty() {
            drafts::write(&machines_path, &valid)?;
        }
        let client = Self {
            directory,
            store: Mutex::new(Store {
                peers: valid,
                drafts: HashMap::new(),
                legacy,
                appearance,
            }),
            clients: Default::default(),
            routes_changed: Default::default(),
            relay: Default::default(),
            network: tokio::sync::watch::channel(None).0,
            dials: Default::default(),
            transcriptions: Default::default(),
            sends: Default::default(),
            launch: Default::default(),
            markdown: Default::default(),
        };
        client.import_synthetic_drafts()?;
        Ok(client)
    }
}

#[cfg(feature = "bindings")]
#[uniffi::export]
fn open_client(directory: String) -> Result<Arc<MobileClient>, MobileError> {
    MobileClient::open(directory).map(Arc::new)
}

#[cfg_attr(feature = "bindings", uniffi::export)]
impl MobileClient {
    pub async fn set_lan_network(&self, network: LanNetwork) {
        let mut relay = self.relay.lock().await;
        let mut clients = self.clients.lock().await;
        if self
            .network
            .borrow()
            .as_ref()
            .is_some_and(|seen| seen.generation >= network.generation)
        {
            return;
        }
        let previous = relay.take();
        self.retire_clients(&mut clients, |_| true);
        self.network.send_replace(Some(network));
        drop(clients);
        drop(relay);
        if let Some(previous) = previous {
            previous.close().await;
        }
    }

    fn import_synthetic_drafts(&self) -> Result<(), MobileError> {
        let root = self.directory.join("compose-legacy-drafts");
        let imported = root.join("imported");
        if imported.is_file() {
            return Ok(());
        }
        let store = self.store()?;
        let legacy = &store.legacy;
        for peer in &store.peers {
            let Some(owner) = peer.device_id() else {
                continue;
            };
            let selected = if legacy
                .authenticated_peer
                .as_ref()
                .is_some_and(|active| active.peer_id == peer.peer_id)
                && legacy.remote_session_id.is_some()
            {
                (!legacy.desktop_draft)
                    .then_some(legacy.remote_session_id)
                    .flatten()
            } else {
                legacy
                    .machines
                    .iter()
                    .find(|saved| saved.peer.peer_id == peer.peer_id && !saved.desktop_draft)
                    .and_then(|saved| saved.selected)
            };
            if let Some(session) = selected
                .and_then(|selected| selected.resolve(owner))
                .filter(|&session| session < 0)
            {
                self.mark_legacy_draft(MachineSessionId::new(owner, session))?;
            }
        }
        fs::create_dir_all(&root)?;
        drafts::write(&imported, &true)?;
        Ok(())
    }

    pub fn machines(&self) -> Result<Vec<Machine>, MobileError> {
        Ok(self.store()?.peers.iter().map(machine).collect())
    }

    /// Return the current routes, or wait for a change if the caller has them already.
    pub async fn connection_routes(
        &self,
        previous: Option<HashMap<String, ConnectionRoute>>,
    ) -> HashMap<String, ConnectionRoute> {
        loop {
            let changed = self.routes_changed.notified();
            let routes = self
                .clients
                .lock()
                .await
                .iter()
                .map(|(id, client)| (id.to_string(), ConnectionRoute::from(client.as_ref())))
                .collect();
            if previous.as_ref() != Some(&routes) {
                return routes;
            }
            changed.await;
        }
    }

    pub async fn reconnect(
        &self,
        id: String,
        address: Option<String>,
    ) -> Result<Machine, MobileError> {
        let owner = self.machine_id(&id)?;
        let _dial = self.connection_gate(owner).await?;
        let address = address.filter(|address| !address.trim().is_empty());
        self.dial_peer(&id, Dial::Reconnect(address)).await?;
        self.store()?.peer(&id).map(machine).ok_or_else(state_error)
    }

    pub async fn prefer_direct(&self, id: String) -> Result<bool, MobileError> {
        let owner = self.machine_id(&id)?;
        let relay = self.clients.lock().await.get(&owner).cloned();
        let Some(relay) = relay.filter(|client| client.relay_url().is_some()) else {
            return Ok(false);
        };
        // Do not take the dial lock. Normal traffic can keep using the relay
        // until a direct request succeeds on the same network.
        match self.dial_peer(&id, Dial::PreferDirect(relay)).await {
            Ok(_) => Ok(true),
            Err(MobileError::DesktopUnavailable) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub async fn begin_pairing(
        &self,
        uri: String,
    ) -> Result<Arc<PairingConfirmation>, MobileError> {
        let path = self.directory.join("pairing.key");
        let invite = Invite::from_uri(uri.trim())?;
        let (endpoint, pending) = farcaster_pairing::run(async move {
            let endpoint = PairingEndpoint::bind_outbound(load_or_create_identity(&path)?).await?;
            let pending = endpoint.begin_pairing(&invite).await?;
            Ok((endpoint, pending))
        })
        .await?;
        Ok(Arc::new(PairingConfirmation {
            code: pending.code().into(),
            pending: Mutex::new(Some((endpoint, pending))),
        }))
    }

    pub async fn confirm_pairing(
        &self,
        confirmation: Arc<PairingConfirmation>,
    ) -> Result<Machine, MobileError> {
        let (endpoint, pending) = confirmation
            .pending
            .lock()
            .map_err(|_| state_error())?
            .take()
            .ok_or_else(|| MobileError::message("This pairing request has already finished."))?;
        let peer = farcaster_pairing::run(async move {
            let result = pending.finish().await;
            drop(endpoint);
            result
        })
        .await?;
        let _dial = self.connection_gate(peer.id()).await?;
        let mut clients = self.clients.lock().await;
        let mut store = self.store()?;
        let mut peers = store.peers.clone();
        let confirmed = if let Some(saved) = peers
            .iter_mut()
            .find(|saved| saved.device_id() == Some(peer.id()))
        {
            saved.add_address(*peer.address().ip());
            saved.clone()
        } else {
            let confirmed = ConfirmedPeer::from_peer(&peer);
            peers.push(confirmed.clone());
            confirmed
        };
        self.save_peers(&peers)?;
        store.peers = peers;
        self.retire_clients(&mut clients, |client| client.machine() == peer.id());
        Ok(machine(&confirmed))
    }

    pub async fn catalog(
        &self,
        machine: String,
        query: String,
        offset: u32,
    ) -> Result<CatalogPage, MobileError> {
        let client = self.identified(&machine).await?;
        match self
            .rpc(
                client,
                Request::Catalog {
                    query,
                    offset: offset as usize,
                },
            )
            .await?
        {
            Response::Catalog {
                sessions,
                more,
                machine_name,
            } => {
                if !machine_name.is_empty() {
                    let mut store = self.store()?;
                    let mut peers = store.peers.clone();
                    if let Some(peer) = peers.iter_mut().find(|peer| peer.peer_id == machine)
                        && peer.name != machine_name
                    {
                        peer.name = machine_name;
                        self.save_peers(&peers)?;
                        store.peers = peers;
                    }
                }
                let count = sessions.len() as u32;
                Ok(CatalogPage {
                    chats: sessions.into_iter().map(Chat::from).collect(),
                    next_offset: (more && count > 0).then(|| offset.saturating_add(count)),
                })
            }
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn projects(&self, machine: String) -> Result<Vec<Project>, MobileError> {
        let owner = self.machine_id(&machine)?;
        let client = self.connected(&machine).await?;
        let projects = match self.rpc(client.clone(), Request::Projects).await? {
            Response::Projects { projects } => Ok(projects
                .into_iter()
                .map(|project| Project {
                    id: project.id.local.0.to_vec(),
                    name: project.label,
                    locations: project.locations.map(ProjectLocations::from),
                    legacy: false,
                    recent_session: None,
                    updated_ms: project.updated_ms,
                })
                .collect()),
            Response::Rejected(reason) if reason == "Invalid request." => {
                match self
                    .rpc(
                        client,
                        Request::Catalog {
                            query: String::new(),
                            offset: 0,
                        },
                    )
                    .await?
                {
                    Response::Catalog { sessions, .. } => {
                        let mut seen = std::collections::HashSet::new();
                        let mut projects = sessions
                            .into_iter()
                            .filter(|session| {
                                session.id.local > 0 && seen.insert(session.project.clone())
                            })
                            .map(|session| Project {
                                id: vec![],
                                name: session.project,
                                locations: None,
                                legacy: true,
                                recent_session: Some(session.id.local),
                                updated_ms: session.updated_ms,
                            })
                            .collect::<Vec<_>>();
                        if projects.is_empty() {
                            projects.push(Project {
                                id: vec![],
                                name: "Current project".into(),
                                locations: None,
                                legacy: true,
                                recent_session: None,
                                updated_ms: None,
                            });
                        }
                        Ok(projects)
                    }
                    other => Err(MobileError::from_response(other)),
                }
            }
            other => Err(MobileError::from_response(other)),
        }?;
        if let Err(error) = drafts::write(&self.project_catalog_path(owner), &projects) {
            log::warn!("Could not cache the mobile project list: {error}");
        }
        Ok(projects)
    }

    pub fn cached_projects(&self, machine: String) -> Result<Vec<Project>, MobileError> {
        let owner = self.machine_id(&machine)?;
        Ok(read_json(&self.project_catalog_path(owner))?.unwrap_or_default())
    }

    pub async fn new_legacy_project_chat(
        &self,
        machine: String,
        recent_session: Option<i64>,
    ) -> Result<Chat, MobileError> {
        let client = self.connected(&machine).await?;
        let from = recent_session.map(|id| MachineSessionId::new(client.machine(), id));
        let session = match self.rpc(client.clone(), Request::NewDraft { from }).await? {
            Response::SessionInfo { session, .. } => {
                self.clear_legacy_draft(session.id)?;
                session
            }
            Response::Rejected(reason)
                if reason == "Invalid request." && recent_session.is_some() =>
            {
                self.legacy_draft(client, recent_session.ok_or_else(state_error)?)
                    .await?
            }
            other => return Err(MobileError::from_response(other)),
        };
        self.select_chat(Some(machine), Some(session.id.local))?;
        Ok(session.into())
    }

    pub async fn new_chat(
        &self,
        machine: String,
        project: Option<Vec<u8>>,
    ) -> Result<Chat, MobileError> {
        let client = self.connected(&machine).await?;
        let request = match project {
            Some(project) => Request::NewProjectDraft {
                project: MachineProjectId {
                    machine: client.machine(),
                    local: sessions::ProjectId(
                        project
                            .try_into()
                            .map_err(|_| MobileError::message("Invalid project."))?,
                    ),
                },
            },
            None => Request::NewDraft { from: None },
        };
        match self.rpc(client, request).await? {
            Response::SessionInfo { session, .. } => {
                self.clear_legacy_draft(session.id)?;
                Ok(session.into())
            }
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn history(
        &self,
        machine: String,
        session: i64,
        before: Option<u64>,
        revision: Option<u64>,
    ) -> Result<HistoryUpdate, MobileError> {
        let client = self.connected(&machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        match remote::read(
            &client,
            session,
            before.map(|start| start as usize),
            revision,
        )
        .await
        {
            Ok(TranscriptRead::Resident(_)) => Ok(HistoryUpdate::Unchanged),
            Ok(TranscriptRead::Missing) => Ok(HistoryUpdate::Missing),
            Ok(TranscriptRead::Page(revision, page)) => Ok(HistoryUpdate::Page {
                page: HistoryPage {
                    revision,
                    first: page.first as u64,
                    total: page.total as u64,
                    running: page.running,
                    status: match page.status {
                        None | Some(RunStatus::Draft | RunStatus::Done | RunStatus::Invalid) => {
                            page.running.then_some(RunStatus::Working)
                        }
                        status => status,
                    }
                    .map(|status| status.label().to_owned()),
                    questions: page.question.map(Questions::from),
                    context_percent: page.context_percent,
                    queued: page.queued,
                    steering: page.steering,
                    submission_ids: page
                        .rows
                        .iter()
                        .filter(|row| row.kind == TranscriptKind::User)
                        .filter_map(|row| row.submission_id.clone())
                        .collect(),
                    rows: page
                        .rows
                        .iter()
                        .enumerate()
                        .map(|(index, row)| {
                            let mut text = row.complete_text();
                            let tool = ActivityTool::from_item(row, &mut text);
                            let output = if row.tool_output == text {
                                String::new()
                            } else {
                                row.tool_output.clone()
                            };
                            let kind = RowKind::from(row.kind);
                            let html = if matches!(kind, RowKind::Assistant | RowKind::User) {
                                self.history_markdown(&text)
                            } else {
                                None
                            };
                            let image = row.kind == TranscriptKind::User
                                && (!row.images.is_empty()
                                    || row.label == sessions::ATTACHED_IMAGE_LABEL);
                            Row {
                                index: (page.first + index) as u64,
                                kind,
                                label: if image && row.label == sessions::ATTACHED_IMAGE_LABEL {
                                    String::new()
                                } else {
                                    row.label.clone()
                                },
                                text,
                                attachments: row
                                    .files
                                    .iter()
                                    .map(|file| file.name.clone())
                                    .chain(image.then(|| sessions::ATTACHED_IMAGE_LABEL.to_owned()))
                                    .collect(),
                                output,
                                streaming: row.streaming,
                                html,
                                activity: ActivityPart::from_item(row),
                                tool,
                                submission_id: row.submission_id.clone(),
                            }
                        })
                        .collect(),
                },
            }),
            Err(RemoteFailure::Connection(error)) => {
                self.forget_connection(&client).await;
                Err(error.into())
            }
            Err(RemoteFailure::Rejected(reason)) => Err(MobileError::message(reason)),
            Err(RemoteFailure::Unexpected) => {
                Err(MobileError::message("Unexpected transcript response."))
            }
        }
    }

    pub async fn sync_composer_text(
        &self,
        machine: String,
        session: i64,
        change: Option<SharedComposerDraft>,
    ) -> Result<SharedComposerDraft, MobileError> {
        let client = self.connected(&machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        let change = change.map(|draft| sessions::DraftEdit {
            revision: draft.revision,
            text: draft.text,
        });
        match self
            .rpc(client, Request::ComposerDraft { session, change })
            .await?
        {
            Response::ComposerDraft(draft) => Ok(SharedComposerDraft {
                revision: draft.revision,
                text: draft.text,
            }),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub fn draft(&self, machine: String, session: i64) -> Result<Draft, MobileError> {
        self.with_draft(&machine, session, |drafts| Ok(drafts.current().into()))
    }

    pub fn save_draft(
        &self,
        machine: String,
        session: i64,
        draft: Draft,
    ) -> Result<(), MobileError> {
        self.with_draft(&machine, session, |drafts| {
            drafts.capture_current(draft.into());
            futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)
        })
    }

    pub fn pending_messages(
        &self,
        machine: String,
        session: i64,
    ) -> Result<Vec<PendingMessage>, MobileError> {
        let owner = self.machine_id(&machine)?;
        self.pending_messages_for(
            owner,
            self.promoted_session(owner, session)?.unwrap_or(session),
        )
    }

    pub fn confirm_pending(
        &self,
        machine: String,
        session: i64,
        submission_ids: Vec<String>,
    ) -> Result<Option<PendingReceipt>, MobileError> {
        if submission_ids.is_empty() {
            return Ok(None);
        }
        let owner = self.machine_id(&machine)?;
        let queue = self.send_queue(owner, session)?;
        let Ok(state) = queue.state.try_lock() else {
            return Ok(None);
        };
        let active = state.upgrade();
        let matches = |key: &str| submission_ids.iter().any(|id| id == key);
        let mut confirmed = false;
        let mut cleared_draft = None;
        for path in self.pending_paths(owner, session)? {
            if staged_key(&path).is_some_and(|key| !matches(key)) {
                continue;
            }
            if let Some(pending) = read_pending(&path).ok().flatten()
                && matches(&sessions::submission_key(pending.id))
                && active
                    .as_ref()
                    .is_none_or(|attempt| attempt.key != sessions::submission_key(pending.id))
            {
                if self.settle_send(&machine, session, &path, &pending, None)? {
                    cleared_draft = Some(pending.text);
                }
                confirmed = true;
            }
        }
        if !confirmed {
            return Ok(None);
        }
        Ok(Some(PendingReceipt {
            cleared_draft,
            pending: self.pending_messages_for(owner, session)?,
        }))
    }

    pub async fn discard_pending(
        &self,
        machine: String,
        session: i64,
        key: String,
    ) -> Result<(), MobileError> {
        let owner = self.machine_id(&machine)?;
        let queue = self.send_queue(owner, session)?;
        let state = queue.state.lock().await;
        if let Some(promoted) = self.promoted_session(owner, session)? {
            drop(state);
            return Box::pin(self.discard_pending(machine, promoted, key)).await;
        }
        if key.starts_with("unreadable:") {
            for path in self.pending_paths(owner, session)? {
                if unreadable_pending_key(&path) == key && read_pending(&path).is_err() {
                    fs::remove_file(path)?;
                    break;
                }
            }
            return Ok(());
        }
        let Some((path, pending)) = self.pending_by_key(owner, session, &key)? else {
            return Ok(());
        };
        let active = state.upgrade().filter(|attempt| attempt.key == key);
        if active
            .as_ref()
            .is_some_and(|active| *active.phase.borrow() == DeliveryPhase::Sending)
        {
            return Err(MobileError::MessageSending);
        }
        if self
            .voice_attachment_move_path(owner, session)
            .try_exists()?
        {
            self.with_draft_buffer(&machine, session, false, |_| Ok(()))?;
        }
        if let Some(active) = active {
            active.phase.send_replace(DeliveryPhase::Dismissed);
        }
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        if pending.voice {
            self.finish_voice_delivery(
                &machine,
                pending.voice_source.unwrap_or(session),
                pending.id,
            )?;
        }
        drop(state);
        if pending.failed
            && let Some(tab) = self.project_outbox_tab(owner, session)?
            && let Some((_, next)) = self.pending_send(owner, session)?
            && next.queued()
        {
            self.retry_local_project(owner, session, tab, &sessions::submission_key(next.id))
                .await?;
        }
        Ok(())
    }

    pub async fn stage_message(
        &self,
        machine: String,
        session: i64,
        draft: Draft,
        steer: bool,
    ) -> Result<String, MobileError> {
        let owner = self.machine_id(&machine)?;
        let queue = self.send_queue(owner, session)?;
        let _state = queue.state.lock().await;
        let session = self.promoted_session(owner, session)?.unwrap_or(session);
        let target = self.send_queue(owner, session)?;
        let _target = if Arc::ptr_eq(&queue, &target) {
            None
        } else {
            Some(target.state.lock().await)
        };
        let id = sessions::submission_id()?;
        let key = sessions::submission_key(id);
        let path = self.next_pending_path(owner, session, &key)?;
        self.with_draft(&machine, session, |drafts| {
            let attachment = drafts.current_upload();
            if (draft.text.trim().is_empty() && attachment.is_none())
                || draft.text.len() > sessions::MAX_PROMPT_BYTES
            {
                return Err(MobileError::message("Enter a message of up to 32 KB."));
            }
            let pending = PendingSend {
                id,
                text: draft.text.clone(),
                steer,
                attachment: attachment.clone(),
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
            drafts.capture_current(ComposerSnapshot::default());
            drafts.set_upload(None);
            if let Err(error) = futures_lite::future::block_on(drafts.flush())
                && fs::remove_file(&path).is_ok()
            {
                drafts.capture_current(draft.into());
                drafts.set_upload(attachment);
                return Err(MobileError::message(error));
            }
            Ok(key)
        })
    }

    pub async fn request_retry(
        &self,
        machine: String,
        session: i64,
        key: String,
    ) -> Result<(), MobileError> {
        let owner = self.machine_id(&machine)?;
        if let Some(tab) = self.project_outbox_tab(owner, session)?
            && self.retry_local_project(owner, session, tab, &key).await?
        {
            return Ok(());
        }
        let queue = self.send_queue(owner, session)?;
        let state = queue.state.lock().await;
        if let Some(promoted) = self.promoted_session(owner, session)? {
            drop(state);
            return Box::pin(self.request_retry(machine, promoted, key)).await;
        }
        let Some((path, mut pending)) = self.pending_by_key(owner, session, &key)? else {
            return Ok(());
        };
        if !pending.queued() && state.upgrade().is_none_or(|attempt| attempt.key != key) {
            pending.retry_requested = true;
            drafts::write(&path, &pending)?;
        }
        Ok(())
    }

    pub fn waiting_messages(&self) -> Result<Vec<WaitingMessage>, MobileError> {
        // Staging publishes the outbox entry and clears the draft under the store lock.
        // Don't read an entry that staging can still roll back.
        let store = self.store()?;
        let mut waiting = Vec::new();
        for peer in &store.peers {
            let Some(owner) = peer.device_id() else {
                continue;
            };
            let root = self
                .directory
                .join("compose-outbox")
                .join(owner.to_string());
            let entries = match fs::read_dir(root) {
                Ok(entries) => entries,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error.into()),
            };
            let mut sessions = BTreeSet::new();
            for entry in entries {
                let entry = entry?;
                let path = entry.path();
                if let Some(session) = path
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .and_then(|name| name.parse::<i64>().ok())
                {
                    sessions.insert(session);
                }
            }
            for session in sessions {
                if self.promoted_session(owner, session)?.is_some()
                    || self.project_outbox_tab(owner, session)?.is_some()
                {
                    continue;
                }
                for path in self.pending_paths(owner, session)? {
                    let Some(send) = read_pending(&path).ok().flatten() else {
                        continue;
                    };
                    if send.queued() {
                        waiting.push(WaitingMessage {
                            machine: peer.peer_id.clone(),
                            session,
                            key: sessions::submission_key(send.id),
                        });
                    }
                    if session < 0 {
                        break;
                    }
                }
            }
        }
        Ok(waiting)
    }

    pub async fn resume_waiting_message(
        &self,
        message: WaitingMessage,
    ) -> Result<Option<SendResult>, MobileError> {
        let WaitingMessage {
            machine,
            session,
            key,
        } = message;
        let owner = self.machine_id(&machine)?;
        let queue = self.send_queue(owner, session)?;
        let _owner = queue.delivery.lock().await;
        let (mut pending, attempt) = {
            let mut state = queue.state.lock().await;
            if self.promoted_session(owner, session)?.is_some() {
                return Ok(None);
            }
            let Some((path, pending)) = self.pending_by_key(owner, session, &key)? else {
                return Ok(None);
            };
            if !pending.queued() {
                return Ok(None);
            }
            if self
                .voice_attachment_move_path(owner, session)
                .try_exists()?
            {
                self.with_draft_buffer(&machine, session, false, |_| Ok(()))?;
            }
            for earlier in self.pending_paths(owner, session)? {
                if earlier == path {
                    break;
                }
                if read_pending(&earlier)
                    .ok()
                    .flatten()
                    .is_some_and(|send| session < 0 || send.queued())
                {
                    return Ok(Some(SendResult::WaitingForConnection));
                }
            }
            let attempt = Arc::new(DeliveryAttempt {
                key,
                path,
                phase: tokio::sync::watch::Sender::new(DeliveryPhase::Preparing),
                prior_uncertain: !pending.waiting_for_connection && !pending.failed,
            });
            *state = Arc::downgrade(&attempt);
            (pending, attempt)
        };
        let mut phase = attempt.phase.subscribe();
        let prepared = tokio::select! {
            biased;
            _ = phase.wait_for(|phase| *phase == DeliveryPhase::Dismissed) => return Ok(None),
            prepared = self.prepare_delivery(&machine, session, &mut pending) => prepared,
        };
        let client = {
            let _state = queue.state.lock().await;
            if *attempt.phase.borrow() == DeliveryPhase::Dismissed {
                return Ok(None);
            }
            let client = match prepared {
                Ok(client) => client,
                Err(MobileError::DesktopUnavailable) => {
                    return Ok(Some(SendResult::WaitingForConnection));
                }
                Err(error) => {
                    return pending
                        .unconfirmed(&attempt.path, error.to_string(), !attempt.prior_uncertain)
                        .map(Some);
                }
            };
            // Only work that could not have reached the desktop may resume automatically.
            pending.waiting_for_connection = false;
            pending.retry_requested = false;
            pending.failed = false;
            pending.failure_reason = None;
            drafts::write(&attempt.path, &pending)?;
            attempt.phase.send_replace(DeliveryPhase::Sending);
            client
        };
        self.deliver_prepared(client, &machine, session, &attempt, pending, &queue)
            .await
            .map(Some)
    }

    pub async fn stop(&self, machine: String, session: i64) -> Result<(), MobileError> {
        let client = self.connected(&machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        match self.rpc(client, Request::Stop { session }).await? {
            Response::StopRequested => Ok(()),
            other => Err(MobileError::from_response(other)),
        }
    }
}

impl MobileClient {
    fn project_catalog_path(&self, owner: DeviceId) -> PathBuf {
        self.directory
            .join(format!("compose-projects-{owner}.json"))
    }

    fn legacy_draft_marker(&self, draft: MachineSessionId) -> PathBuf {
        self.directory
            .join("compose-legacy-drafts")
            .join(draft.machine.to_string())
            .join(format!("{}.json", draft.local))
    }

    fn clear_legacy_draft(&self, draft: MachineSessionId) -> Result<(), MobileError> {
        if draft.local < 0 {
            match fs::remove_file(self.legacy_draft_marker(draft)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(())
    }

    fn mark_legacy_draft(&self, draft: MachineSessionId) -> Result<(), MobileError> {
        let marker = self.legacy_draft_marker(draft);
        fs::create_dir_all(marker.parent().ok_or_else(state_error)?)?;
        drafts::write(&marker, &true)?;
        Ok(())
    }

    async fn legacy_draft(
        &self,
        client: Arc<Client>,
        source: i64,
    ) -> Result<RemoteSession, MobileError> {
        let response = self
            .rpc(
                client,
                Request::Catalog {
                    query: String::new(),
                    offset: 0,
                },
            )
            .await?;
        let Response::Catalog { sessions, .. } = response else {
            return Err(MobileError::from_response(response));
        };
        let Some(mut chat) = sessions.into_iter().find(|chat| chat.id.local == source) else {
            return Err(MobileError::message("This session is no longer available."));
        };
        chat.id = chat.id.with_local(-source);
        chat.title = "New chat".into();
        chat.preview.clear();
        chat.running = false;
        chat.draft = true;
        chat.status = None;
        self.mark_legacy_draft(chat.id)?;
        Ok(chat)
    }

    fn history_markdown(&self, text: &str) -> Option<String> {
        const MAX_ENTRY_BYTES: usize = 16 * 1024;
        const MAX_ENTRIES: usize = 128;
        if let Ok(cache) = self.markdown.lock()
            && let Some(html) = cache.get(text)
        {
            return html.clone();
        }
        let html = farcaster_conversation::markdown_structure::markdown_html(text);
        if text.len() + html.as_ref().map_or(0, String::len) <= MAX_ENTRY_BYTES
            && let Ok(mut cache) = self.markdown.lock()
        {
            if cache.len() >= MAX_ENTRIES {
                cache.clear();
            }
            cache.insert(text.to_string(), html.clone());
        }
        html
    }

    fn store(&self) -> Result<std::sync::MutexGuard<'_, Store>, MobileError> {
        self.store.lock().map_err(|_| state_error())
    }

    fn send_queue(&self, owner: DeviceId, session: i64) -> Result<Arc<SendQueue>, MobileError> {
        Ok(self
            .sends
            .lock()
            .map_err(|_| state_error())?
            .entry((owner, session))
            .or_default()
            .clone())
    }

    fn machine_id(&self, id: &str) -> Result<DeviceId, MobileError> {
        self.store()?
            .peer(id)
            .and_then(ConfirmedPeer::device_id)
            .ok_or_else(|| MobileError::message("This desktop is no longer paired."))
    }

    fn save_peers(&self, peers: &[ConfirmedPeer]) -> Result<(), MobileError> {
        Ok(drafts::write(
            &self.directory.join("compose-machines.json"),
            peers,
        )?)
    }

    async fn connected(&self, id: &str) -> Result<Arc<Client>, MobileError> {
        let owner = self.machine_id(id)?;
        let requested = Instant::now();
        let mut dial = self.connection_gate(owner).await?;
        if let Some(client) = self.clients.lock().await.get(&owner) {
            return Ok(client.clone());
        }
        // History, the drawer and the outbox can all start together. Share a
        // failed attempt with its waiters, but let a new request retry at once.
        if dial.unavailable_at.is_some_and(|at| at >= requested) {
            return Err(MobileError::DesktopUnavailable);
        }
        let result = self.dial_peer(id, Dial::Automatic).await;
        if matches!(result, Err(MobileError::DesktopUnavailable)) {
            dial.unavailable_at = Some(Instant::now());
        }
        result
    }

    async fn connection_gate(
        &self,
        owner: DeviceId,
    ) -> Result<tokio::sync::OwnedMutexGuard<DialState>, MobileError> {
        let gate = self
            .dials
            .lock()
            .map_err(|_| state_error())?
            .entry(owner)
            .or_default()
            .clone();
        Ok(gate.lock_owned().await)
    }

    async fn dial_peer(&self, id: &str, dial: Dial) -> Result<Arc<Client>, MobileError> {
        let mut changes = self.network.subscribe();
        let network = changes.borrow_and_update().clone();
        let generation = network.as_ref().map(|network| network.generation);
        let client = tokio::select! {
            _ = changes.changed() => return Err(network_changed()),
            result = self.connect_peer(id, network, &dial) => result?,
        };
        self.replace_client(client.clone(), generation, &dial)
            .await?;
        Ok(client)
    }

    async fn connect_peer(
        &self,
        id: &str,
        network: Option<LanNetwork>,
        dial: &Dial,
    ) -> Result<Arc<Client>, MobileError> {
        let (peer, use_relay) = {
            let store = self.store()?;
            let peer = store.peer(id).cloned().ok_or_else(state_error)?;
            let use_relay = store.appearance.relay_url.is_some()
                && matches!(dial, Dial::Automatic | Dial::Reconnect(None));
            (peer, use_relay)
        };
        let manual = match dial {
            Dial::Reconnect(Some(address)) => {
                Some(peer.manual_route(address).ok_or_else(|| {
                    MobileError::message("Enter the desktop’s local IPv4 address.")
                })?)
            }
            _ => None,
        };
        let key = self.directory.join("pairing.key");
        let direct = async {
            farcaster_pairing::run(async move {
                let identity = load_or_create_identity(&key)?;
                if let Some(route) = manual {
                    return Client::connect_direct(identity, &route).await;
                }
                let subnets: Option<Vec<_>> = network.map(|network| {
                    network
                        .routes
                        .into_iter()
                        .filter_map(|route| {
                            Ipv4Subnet::new(route.address.into(), route.prefix_length)
                        })
                        .collect()
                });
                peer.connect_on(identity, subnets.as_deref()).await
            })
            .await
            .map_err(MobileError::from)
        };
        let relay = async {
            let Some(relay) = self.configured_relay().await? else {
                return Ok(None);
            };
            let owner = self.machine_id(id)?;
            farcaster_pairing::run(async move { relay.connect(owner).await })
                .await
                .map(Some)
                .map_err(MobileError::from)
        };
        let client = Arc::new(if use_relay {
            with_relay_fallback(direct, relay).await?
        } else {
            direct.await?
        });
        if !matches!(dial, Dial::Automatic) {
            match remote::request(client.clone(), Request::Projects).await? {
                Response::Projects { .. } => {}
                Response::Rejected(message) if message == "Invalid request." => {}
                response => return Err(MobileError::from_response(response)),
            }
        }
        Ok(client)
    }

    async fn replace_client(
        &self,
        client: Arc<Client>,
        generation: Option<u64>,
        dial: &Dial,
    ) -> Result<(), MobileError> {
        let mut clients = self.clients.lock().await;
        if let Dial::PreferDirect(relay) = dial
            && !clients
                .get(&client.machine())
                .is_some_and(|cached| Arc::ptr_eq(cached, relay))
        {
            return Err(network_changed());
        }
        if self
            .network
            .borrow()
            .as_ref()
            .map(|network| network.generation)
            != generation
        {
            client.retire();
            return Err(network_changed());
        }
        let mut store = self.store()?;
        if let Some(relay) = client.relay_url()
            && store.appearance.relay_url.as_deref() != Some(relay.as_str())
        {
            client.retire();
            return Err(network_changed());
        }
        let mut peers = store.peers.clone();
        let peer = peers
            .iter_mut()
            .find(|peer| peer.device_id() == Some(client.machine()))
            .ok_or_else(state_error)?;
        if client
            .lan_address()
            .is_some_and(|address| peer.add_address(*address.ip()))
        {
            self.save_peers(&peers)?;
            store.peers = peers;
        }
        // In-flight requests own the previous client and can finish on it.
        clients.insert(client.machine(), client);
        self.routes_changed.notify_waiters();
        Ok(())
    }

    async fn configured_relay(&self) -> Result<Option<RelaySession>, MobileError> {
        let mut endpoint = self.relay.lock().await;
        if let Some(endpoint) = &*endpoint {
            return Ok(Some(endpoint.clone()));
        }
        let configured = self.store()?.appearance.relay_url.clone();
        let Some(url) = parse_relay_url(configured.as_deref().unwrap_or_default())? else {
            return Ok(None);
        };
        let key = self.directory.join("pairing.key");
        let opened = farcaster_pairing::run(async move {
            RelaySession::bind(load_or_create_identity(&key)?, url, false).await
        })
        .await?;
        *endpoint = Some(opened.clone());
        Ok(Some(opened))
    }

    fn retire_clients(
        &self,
        clients: &mut HashMap<DeviceId, Arc<Client>>,
        matches: impl Fn(&Arc<Client>) -> bool,
    ) {
        let count = clients.len();
        for (_, client) in clients.extract_if(|_, client| matches(client)) {
            client.retire();
        }
        if clients.len() != count {
            self.routes_changed.notify_waiters();
        }
    }

    async fn forget_connection(&self, client: &Arc<Client>) {
        let mut clients = self.clients.lock().await;
        self.retire_clients(&mut clients, |cached| Arc::ptr_eq(cached, client));
    }

    async fn rpc(&self, client: Arc<Client>, request: Request) -> Result<Response, Error> {
        let response = remote::request(client.clone(), request).await;
        if matches!(response, Err(Error::Connection | Error::Timeout)) {
            self.forget_connection(&client).await;
        }
        response
    }

    fn with_draft<T>(
        &self,
        id: &str,
        session: i64,
        f: impl FnOnce(&mut Drafts) -> Result<T, MobileError>,
    ) -> Result<T, MobileError> {
        self.with_draft_buffer(id, session, true, f)
    }

    fn with_draft_buffer<T>(
        &self,
        id: &str,
        session: i64,
        follow_promotion: bool,
        f: impl FnOnce(&mut Drafts) -> Result<T, MobileError>,
    ) -> Result<T, MobileError> {
        let mut store = self.store()?;
        let peer = store.peer(id).cloned().ok_or_else(state_error)?;
        let owner = peer.device_id().ok_or_else(state_error)?;
        let session = if follow_promotion {
            self.promoted_session(owner, session)?.unwrap_or(session)
        } else {
            session
        };
        let Store {
            drafts: by_machine,
            legacy,
            ..
        } = &mut *store;
        let drafts = by_machine.entry(owner).or_insert_with(|| {
            let marker = self
                .directory
                .join("compose-draft-imports")
                .join(owner.to_string());
            let mut old = if marker.is_file() {
                None
            } else {
                legacy
                    .legacy_draft
                    .clone()
                    .filter(|draft| draft.peer_id.as_deref() == Some(id))
                    .or_else(|| {
                        let peer = legacy
                            .authenticated_peer
                            .as_ref()
                            .filter(|peer| peer.peer_id == id)?;
                        let session = match legacy.remote_session_id.as_ref()? {
                            SavedSession::Qualified(key) if key.machine == owner => key.local,
                            SavedSession::Local(id) => *id,
                            _ => return None,
                        };
                        Some(LegacyDraft {
                            peer_id: Some(peer.peer_id.clone()),
                            session,
                            text: legacy.draft.clone(),
                            upload: legacy.draft_attachment.clone(),
                        })
                        .filter(|draft| !draft.text.is_empty() || draft.upload.is_some())
                    })
            };
            let importing = old.is_some();
            let drafts = drafts::open(
                Some(&self.directory.join("replay.json")),
                Some(&peer),
                Some(MachineSessionId::new(owner, session)),
                &mut old,
            );
            if importing
                && old.is_none()
                && let Some(folder) = marker.parent()
                && let Err(error) =
                    fs::create_dir_all(folder).and_then(|()| drafts::write(&marker, &true))
            {
                log::warn!("Could not record mobile draft migration: {error}");
            }
            drafts
        });
        if drafts.current_buffer() != session.to_string() {
            drafts.switch_to(session.to_string(), drafts.current());
        }
        self.recover_voice_attachment_move(owner, session, drafts)?;
        f(drafts)
    }

    fn pending_path(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("compose-outbox")
            .join(owner.to_string())
            .join(format!("{session}.json"))
    }

    fn pending_folder(&self, owner: DeviceId, session: i64) -> PathBuf {
        features::legacy_pending_folder(&self.directory.join("compose-outbox"), owner, session)
    }

    fn next_pending_path(
        &self,
        owner: DeviceId,
        session: i64,
        key: &str,
    ) -> Result<PathBuf, MobileError> {
        let last = self
            .pending_paths(owner, session)?
            .iter()
            .filter_map(|path| {
                let (stamp, _) = path
                    .file_stem()?
                    .to_str()?
                    .strip_prefix("q-")?
                    .split_once('-')?;
                stamp.parse::<u128>().ok()
            })
            .max()
            .unwrap_or_default();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let stamp = now.max(last.saturating_add(1));
        Ok(self
            .pending_folder(owner, session)
            .join(format!("q-{stamp:039}-{key}.json")))
    }

    fn pending_send(
        &self,
        owner: DeviceId,
        session: i64,
    ) -> Result<Option<(PathBuf, PendingSend)>, MobileError> {
        for path in self.pending_paths(owner, session)? {
            if let Some(send) = read_pending(&path).ok().flatten() {
                return Ok(Some((path, send)));
            }
        }
        Ok(None)
    }

    fn pending_by_key(
        &self,
        owner: DeviceId,
        session: i64,
        key: &str,
    ) -> Result<Option<(PathBuf, PendingSend)>, MobileError> {
        for path in self.pending_paths(owner, session)? {
            if staged_key(&path).is_none_or(|entry| entry == key)
                && let Some(pending) = read_pending(&path).ok().flatten()
                && sessions::submission_key(pending.id) == key
            {
                return Ok(Some((path, pending)));
            }
        }
        Ok(None)
    }

    fn pending_messages_for(
        &self,
        owner: DeviceId,
        session: i64,
    ) -> Result<Vec<PendingMessage>, MobileError> {
        let mut messages = Vec::new();
        for path in self.pending_paths(owner, session)? {
            match read_pending(&path) {
                Ok(Some(send)) => {
                    let project_queued = send.failed
                        && self
                            .queued_project_submission(owner, session)
                            .ok()
                            .flatten()
                            == Some(send.id);
                    messages.push(PendingMessage {
                        key: sessions::submission_key(send.id),
                        waiting_for_connection: project_queued || send.queued(),
                        voice: send.voice,
                        failed: send.failed && !project_queued,
                        can_retry: true,
                        failure_reason: send.failure_reason.filter(|_| !project_queued),
                        attachment: send
                            .composer_attachment
                            .as_ref()
                            .or(send.attachment.as_ref())
                            .map(features::upload_label),
                        text: if send.voice
                            && send.text.is_empty()
                            && (send.attachment.is_none() || send.composer_attachment.is_some())
                        {
                            "Voice message".into()
                        } else {
                            send.text
                        },
                    });
                }
                Ok(None) => {}
                Err(_) => messages.push(PendingMessage {
                    key: unreadable_pending_key(&path),
                    text: "Unreadable message".into(),
                    attachment: None,
                    waiting_for_connection: false,
                    voice: false,
                    failed: true,
                    can_retry: false,
                    failure_reason: Some("Farcaster could not read this saved message.".into()),
                }),
            }
        }
        Ok(messages)
    }

    fn pending_paths(&self, owner: DeviceId, session: i64) -> Result<Vec<PathBuf>, MobileError> {
        let mut pending = vec![self.pending_path(owner, session)];
        let entries = match fs::read_dir(self.pending_folder(owner, session)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(pending),
            Err(error) => return Err(error.into()),
        };
        let mut files = entries
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<Vec<_>, _>>()?;
        files.sort_by(|left, right| {
            let queued = |path: &Path| staged_key(path).is_some();
            (queued(left), left).cmp(&(queued(right), right))
        });
        pending.extend(
            files
                .into_iter()
                .filter(|path| path.extension().is_some_and(|ext| ext == "json")),
        );
        Ok(pending)
    }

    async fn prepare_delivery(
        &self,
        machine: &str,
        local: i64,
        pending: &mut PendingSend,
    ) -> Result<Arc<Client>, MobileError> {
        let client = self.connected(machine).await?;
        if pending.voice && pending.text.is_empty() && pending.attachment.is_none() {
            self.transcribe_pending_voice(client.clone(), machine, local, pending)
                .await?;
        }
        if pending.attachment.is_some() && pending.composer_attachment.is_some() {
            match self.rpc(client.clone(), Request::CheckAttachments).await {
                Ok(Response::AttachmentsSupported) => {}
                Ok(Response::Rejected(reason)) if reason == "Invalid request." => {
                    return Err(MobileError::message(
                        "Update Farcaster on the desktop to send the recording and attachment together.",
                    ));
                }
                Err(Error::Connection | Error::Timeout) => {
                    return Err(MobileError::DesktopUnavailable);
                }
                response => return Err(MobileError::from_response(response?)),
            }
        }
        Ok(client)
    }

    async fn deliver_prepared(
        &self,
        client: Arc<Client>,
        machine: &str,
        local: i64,
        attempt: &DeliveryAttempt,
        mut pending: PendingSend,
        queue: &SendQueue,
    ) -> Result<SendResult, MobileError> {
        let session = MachineSessionId::new(client.machine(), local);
        let id = pending.id;
        let text = &pending.text;
        let mode = if pending.steer {
            Delivery::Steer
        } else {
            Delivery::Queue
        };
        let target = if local < 0 && self.legacy_draft_marker(session).exists() {
            session.with_local(local.saturating_abs())
        } else {
            session
        };
        let request = match (
            pending.attachment.clone(),
            pending.composer_attachment.clone(),
        ) {
            (Some(voice), Some(selected)) => Request::AttachmentsPrompt {
                session: target,
                id,
                mode,
                text: text.clone(),
                new_chat: local < 0,
                attachments: [voice, selected],
            },
            (Some(Upload::Image(image)), None) | (None, Some(Upload::Image(image))) => {
                Request::ImagePrompt {
                    session: target,
                    id,
                    mode,
                    text: text.clone(),
                    new_chat: local < 0,
                    image,
                }
            }
            (Some(Upload::File(file)), None) | (None, Some(Upload::File(file))) => {
                Request::FilePrompt {
                    session: target,
                    id,
                    mode,
                    text: text.clone(),
                    new_chat: local < 0,
                    file,
                }
            }
            (None, None) if local < 0 => Request::StartChat {
                from: target,
                id,
                text: text.clone(),
            },
            (None, None) => Request::Prompt {
                session,
                id,
                mode,
                text: text.clone(),
            },
        };
        let started = Arc::new(AtomicBool::new(false));
        let response = farcaster_pairing::run({
            let (client, started) = (client.clone(), started.clone());
            async move { client.request_tracked(request, &started).await }
        })
        .await;
        let disconnected = matches!(response, Err(Error::Connection | Error::Timeout));
        if disconnected {
            self.forget_connection(&client).await;
        }
        let already_submitted = matches!(&response, Ok(Response::Rejected(reason)) if reason == "This message has already been submitted.")
            && local > 0
            && transcript_contains(&client, session, id).await;
        let _state = queue.state.lock().await;
        let path = &attempt.path;
        if disconnected && !started.load(Ordering::Acquire) {
            pending.waiting_for_connection = !attempt.prior_uncertain;
            pending.retry_requested = attempt.prior_uncertain;
            pending.failed = false;
            drafts::write(path, &pending)?;
            return Ok(SendResult::WaitingForConnection);
        }
        let promoted = match response {
            Ok(Response::Submitted) => None,
            Ok(Response::ChatStarted { session }) => Some(session),
            Ok(Response::Rejected(_)) if already_submitted => None,
            Ok(Response::ApprovalRequired(reason)) => {
                return pending.unconfirmed(path, reason, false);
            }
            Ok(Response::Rejected(reason)) if delivery_unknown(&reason) => {
                return pending.unconfirmed(path, reason, false);
            }
            Ok(Response::Rejected(reason)) => {
                return pending.unconfirmed(path, reason, !attempt.prior_uncertain);
            }
            _ => {
                return pending.unconfirmed(path, "Delivery could not be confirmed.".into(), false);
            }
        };
        let promoted_id = promoted.as_ref().map(|session| session.id.local);
        let target = promoted_id
            .filter(|&id| id != local)
            .map(|id| self.send_queue(client.machine(), id))
            .transpose()?;
        let _target = match &target {
            Some(target) => Some(target.state.lock().await),
            None => None,
        };
        let cleared = self.settle_send(machine, local, path, &pending, promoted_id)?;
        Ok(match promoted {
            Some(session) => SendResult::Started {
                chat: session.into(),
            },
            None => SendResult::Submitted {
                cleared_draft: cleared.then_some(pending.text),
            },
        })
    }

    fn settle_send(
        &self,
        machine: &str,
        local: i64,
        path: &Path,
        pending: &PendingSend,
        promoted: Option<i64>,
    ) -> Result<bool, MobileError> {
        let promotion = promoted
            .map(|id| self.machine_id(machine).map(|owner| (owner, id)))
            .transpose()?;
        let cleared = self.with_draft_buffer(machine, local, false, |drafts| {
            let cleared = !pending.voice
                && !pending.detached_draft
                && drafts.current().text == pending.text
                && drafts.current_upload() == pending.attachment;
            if cleared {
                drafts.capture_current(ComposerSnapshot::default());
                drafts.set_upload(None);
            }
            if let Some(id) = promoted {
                drafts.promote(&local.to_string(), id.to_string());
            }
            futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)?;
            if let Some((owner, id)) = promotion {
                self.move_pending(owner, local, id, Some(path))?;
            }
            Ok(cleared)
        })?;
        if let Some(id) = promoted {
            self.select_promoted(machine, local, id)?;
        }
        if pending.voice {
            self.finish_voice_delivery(machine, pending.voice_source.unwrap_or(local), pending.id)?;
        }
        fs::remove_file(path)?;
        Ok(cleared)
    }

    fn promotion_path(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("compose-promoted-drafts")
            .join(owner.to_string())
            .join(format!("{session}.json"))
    }

    fn promoted_session(&self, owner: DeviceId, session: i64) -> Result<Option<i64>, MobileError> {
        let mut current = session;
        // A local project queue first becomes a desktop draft, then a started chat.
        for _ in 0..3 {
            if current >= 0 {
                break;
            }
            let Some(target) = read_json(&self.promotion_path(owner, current))? else {
                break;
            };
            if target == session || target == current {
                return Err(state_error());
            }
            current = target;
        }
        Ok((current != session).then_some(current))
    }

    fn move_pending(
        &self,
        owner: DeviceId,
        from: i64,
        to: i64,
        accepted: Option<&Path>,
    ) -> Result<(), MobileError> {
        if from == to || to == 0 {
            return Ok(());
        }
        for path in self.pending_paths(owner, from)? {
            if accepted == Some(path.as_path()) {
                continue;
            }
            let mut pending = match read_pending(&path) {
                Ok(Some(pending)) => pending,
                Ok(None) => continue,
                Err(_) => {
                    let key = sessions::submission_key(sessions::submission_id()?);
                    let destination = self.next_pending_path(owner, to, &key)?;
                    fs::create_dir_all(destination.parent().ok_or_else(state_error)?)?;
                    if let Err(error) = fs::rename(&path, destination) {
                        log::warn!("Could not move an unreadable outbox entry: {error}");
                    }
                    continue;
                }
            };
            let key = sessions::submission_key(pending.id);
            if pending.voice && pending.voice_source.is_none() {
                pending.voice_source = Some(from);
                drafts::write(&path, &pending)?;
            }
            if self.pending_by_key(owner, to, &key)?.is_some() {
                fs::remove_file(path)?;
            } else {
                let destination = self.next_pending_path(owner, to, &key)?;
                fs::create_dir_all(destination.parent().ok_or_else(state_error)?)?;
                fs::rename(path, destination)?;
            }
        }
        let marker = self.promotion_path(owner, from);
        fs::create_dir_all(marker.parent().ok_or_else(state_error)?)?;
        drafts::write(&self.promoted_voice_path(owner, to), &from)?;
        Ok(drafts::write(&marker, &to)?)
    }

    fn promoted_voice_path(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("compose-promoted-drafts")
            .join(owner.to_string())
            .join(format!("voice-{session}.json"))
    }
}

fn read_pending(path: &Path) -> Result<Option<PendingSend>, io::Error> {
    let result = read_json(path);
    if let Err(error) = &result {
        log::warn!(
            "Could not read saved outbox entry at {}: {error}",
            path.display()
        );
    }
    result
}

fn unreadable_pending_key(path: &Path) -> String {
    format!(
        "unreadable:{}",
        path.file_name().unwrap_or_default().to_string_lossy()
    )
}

fn staged_key(path: &Path) -> Option<&str> {
    let stem = path.file_stem()?.to_str()?.strip_prefix("q-")?;
    let (_, key) = stem.split_once('-')?;
    Some(key)
}

async fn transcript_contains(
    client: &Arc<Client>,
    session: MachineSessionId,
    id: [u8; 16],
) -> bool {
    let submission = sessions::submission_key(id);
    match remote::read(client, session, None, None).await {
        Ok(TranscriptRead::Page(_, page)) => page.rows.iter().any(|row| {
            row.kind == TranscriptKind::User && row.submission_id.as_deref() == Some(&submission)
        }),
        _ => false,
    }
}

fn delivery_unknown(reason: &str) -> bool {
    matches!(
        reason,
        sessions::DESKTOP_REQUEST_TIMEOUT
            | "This message has already been submitted."
            | "Delivery is unknown. Check the transcript before sending again."
    )
}

fn state_error() -> MobileError {
    MobileError::message("Could not access chat state.")
}

fn network_changed() -> MobileError {
    MobileError::DesktopUnavailable
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<Option<T>, io::Error> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn machine(peer: &ConfirmedPeer) -> Machine {
    Machine {
        id: peer.peer_id.clone(),
        label: peer.label(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "client_tests.rs"]
mod tests;
