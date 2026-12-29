mod cache;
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
    RunStatus,
    activity::{ActivityPart, activity_header_for_parts},
    transcript_loading::TranscriptRead,
};
use farcaster_pairing::storage;
use farcaster_pairing::{
    DeviceId, Error, Invite, PairingEndpoint, PendingConfirmation, load_or_create_identity,
    sessions::{
        self, Client, Delivery, Ipv4Subnet, MachineProjectId, MachineSessionId, Rejection,
        RelaySession, RemoteRequest as Request, RemoteResponse as Response, RemoteSession,
        parse_relay_url, with_relay_fallback,
    },
};
use farcaster_sessions::ComposerSnapshot;
use minicbor::{Decode, Encode};

use crate::{
    ConfirmedPeer, Upload,
    drafts::{self, Drafts},
    remote::{self, RemoteFailure},
};

#[derive(Debug, thiserror::Error)]
#[cfg_attr(feature = "bindings", derive(uniffi::Error))]
pub enum MobileError {
    #[error("{reason}")]
    Failed { reason: String },
    #[error("{reason}")]
    UpdateRequired { reason: String },
    #[error("This session is no longer available.")]
    SessionMissing,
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
            Response::Rejected(Rejection::SessionMissing) => Self::SessionMissing,
            Response::Rejected(reason) => Self::message(reason.to_string()),
            Response::ApprovalRequired(reason) => Self::message(reason),
            _ => Self::message("Unexpected response from the paired desktop."),
        }
    }
}

impl From<Error> for MobileError {
    fn from(error: Error) -> Self {
        match error {
            Error::Connection | Error::Timeout => Self::DesktopUnavailable,
            Error::Incompatible(update) => Self::UpdateRequired {
                reason: update.to_string(),
            },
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
#[derive(Encode, Decode)]
pub struct Chat {
    #[n(0)]
    pub id: i64,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub project: String,
    #[n(3)]
    pub backend: String,
    #[n(4)]
    pub drawer: crate::catalog::DrawerSession,
    #[n(5)]
    pub preview: String,
    #[n(6)]
    pub draft: bool,
    #[n(7)]
    pub running: bool,
    #[n(8)]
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
#[derive(Default, Encode, Decode)]
pub struct CatalogPage {
    #[n(0)]
    pub chats: Vec<Chat>,
    #[n(1)]
    pub next_offset: Option<u32>,
    #[n(2)]
    pub counts: Option<crate::catalog::DrawerCounts>,
}

#[derive(Clone, Encode, Decode)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Project {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub id: Vec<u8>,
    #[n(1)]
    pub name: String,
    #[n(2)]
    pub locations: ProjectLocations,
    #[n(3)]
    pub updated_ms: Option<u64>,
}

pub use farcaster_pairing::sessions::{ActivityTool, ActivityToolStatus, AlertKind, Row, RowKind};

#[cfg(feature = "bindings")]
#[uniffi::remote(Enum)]
enum AlertKind {
    Question,
    Input,
    Completed,
    Failed,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct ChatAlert {
    pub id: u64,
    pub session: i64,
    pub kind: AlertKind,
    pub title: String,
    pub preview: Option<String>,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum AlertUpdate {
    Current,
    Changed {
        revision: u64,
        items: Vec<ChatAlert>,
    },
}

#[cfg(feature = "bindings")]
mod transcript_binding {
    use super::{ActivityTool, ActivityToolStatus, Row, RowKind};
    use farcaster_conversation::activity::{ActivityPart, ToolCategory};

    #[uniffi::remote(Enum)]
    enum RowKind {
        User,
        Assistant,
        Thinking,
        Tool,
        Error,
        Notice,
    }

    #[uniffi::remote(Record)]
    struct Row {
        index: u64,
        kind: RowKind,
        label: String,
        text: String,
        attachments: Vec<String>,
        output: String,
        streaming: bool,
        html: Option<String>,
        activity: Option<ActivityPart>,
        tool: Option<ActivityTool>,
        submission_id: Option<String>,
    }

    #[uniffi::remote(Enum)]
    enum ActivityToolStatus {
        AwaitingApproval,
        Rejected,
        Running,
        Succeeded,
        Failed,
    }

    #[uniffi::remote(Record)]
    struct ActivityTool {
        status: Option<ActivityToolStatus>,
        command: Option<String>,
        targets: Vec<String>,
        review_detail: Option<String>,
        additions: Option<u64>,
        deletions: Option<u64>,
    }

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
    pub revision: Option<u64>,
    pub first: u64,
    pub total: u64,
    pub rows: Vec<Row>,
    pub running: bool,
    pub status: Option<String>,
    pub questions: Option<Questions>,
    pub context_percent: Option<u8>,
    pub queued: u32,
    pub steering: u32,
}

fn history_status(page: &sessions::Transcript) -> Option<RunStatus> {
    match page.status {
        None | Some(RunStatus::Draft | RunStatus::Done | RunStatus::Invalid) => {
            page.running.then_some(RunStatus::Working)
        }
        status => status,
    }
}

impl HistoryPage {
    fn from_live(revision: u64, page: sessions::Transcript) -> Self {
        Self {
            revision: Some(revision),
            first: page.first as u64,
            total: page.total as u64,
            running: page.running,
            status: history_status(&page).map(|status| status.label().to_owned()),
            questions: page.question.map(Questions::from),
            context_percent: page.context_percent,
            queued: page.queued,
            steering: page.steering,
            rows: page.rows.into_iter().map(Arc::unwrap_or_clone).collect(),
        }
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum HistoryUpdate {
    Unchanged,
    Missing,
    Page { page: HistoryPage },
}

#[derive(Clone, Default, PartialEq, Eq, Encode, Decode)]
#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct Draft {
    #[n(0)]
    pub text: String,
    #[n(1)]
    pub selection_start: u32,
    #[n(2)]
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

#[derive(Encode, Decode)]
struct PendingSend {
    #[cbor(n(0), with = "minicbor::bytes")]
    id: [u8; 16],
    #[n(1)]
    text: String,
    #[n(2)]
    steer: bool,
    #[n(3)]
    attachment: Option<Upload>,
    #[n(4)]
    composer_attachment: Option<Upload>,
    #[n(5)]
    voice_source: Option<i64>,
    #[n(6)]
    state: PendingState,
}

// A crash in Sending may follow a successful submission. Only an explicit
// retry can queue that message again, and it keeps the original ID.
#[derive(Encode, Decode)]
enum PendingState {
    #[n(0)]
    Queued,
    #[n(1)]
    Sending,
    #[n(2)]
    Unconfirmed {
        #[n(0)]
        reason: String,
        #[n(1)]
        retry: bool,
    },
    #[n(3)]
    Failed {
        #[n(0)]
        reason: String,
        #[n(1)]
        retry: bool,
    },
}

impl PendingSend {
    fn message(
        id: [u8; 16],
        text: String,
        steer: bool,
        attachment: Option<Upload>,
    ) -> Result<Self, MobileError> {
        if (text.trim().is_empty() && attachment.is_none())
            || text.len() > sessions::MAX_PROMPT_BYTES
        {
            return Err(MobileError::message("Enter a message of up to 32 KB."));
        }
        Ok(Self {
            id,
            text,
            steer,
            attachment,
            composer_attachment: None,
            voice_source: None,
            state: PendingState::Queued,
        })
    }

    fn queued(&self) -> bool {
        matches!(
            self.state,
            PendingState::Queued
                | PendingState::Unconfirmed { retry: true, .. }
                | PendingState::Failed { retry: true, .. }
        )
    }

    fn failed(&self) -> bool {
        matches!(self.state, PendingState::Failed { .. })
    }

    fn uncertain(&self) -> bool {
        matches!(
            self.state,
            PendingState::Sending | PendingState::Unconfirmed { .. }
        )
    }

    fn unconfirmed(
        &mut self,
        path: &Path,
        reason: String,
        failed: bool,
    ) -> Result<SendResult, MobileError> {
        self.state = if failed {
            PendingState::Failed {
                reason: reason.clone(),
                retry: false,
            }
        } else {
            PendingState::Unconfirmed {
                reason: reason.clone(),
                retry: false,
            }
        };
        storage::write(path, self)?;
        Ok(SendResult::Unconfirmed { reason })
    }
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
#[allow(
    clippy::large_enum_variant,
    reason = "UniFFI exposes the chat as a record on Started"
)]
pub enum SendResult {
    Submitted,
    Started { chat: Chat },
    WaitingForConnection,
    Unconfirmed { reason: String },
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

struct Store {
    peers: Vec<ConfirmedPeer>,
    drafts: HashMap<DeviceId, Drafts>,
    appearance: Appearance,
}

impl Store {
    fn peer(&self, id: &str) -> Option<&ConfirmedPeer> {
        let id = id.parse::<DeviceId>().ok()?;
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
    cache: cache::Cache,
    store: Mutex<Store>,
    clients: tokio::sync::Mutex<HashMap<DeviceId, Arc<Client>>>,
    routes_changed: tokio::sync::Notify,
    relay: tokio::sync::Mutex<Option<RelaySession>>,
    network: tokio::sync::watch::Sender<Option<LanNetwork>>,
    dials: Mutex<HashMap<DeviceId, Arc<tokio::sync::Mutex<DialState>>>>,
    transcriptions: Mutex<HashMap<DeviceId, Arc<tokio::sync::Mutex<()>>>>,
    sends: Mutex<HashMap<(DeviceId, i64), Arc<SendQueue>>>,
    launch: tokio::sync::Mutex<()>,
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
        let cache = directory.join("cache");
        Self::open_with_cache(directory, &cache)
    }

    fn open_with_cache(directory: PathBuf, cache: &Path) -> Result<Self, MobileError> {
        let machines_path = directory.join("compose-machines.cbor");
        let saved = storage::read::<Vec<ConfirmedPeer>>(&machines_path)?;
        let import = saved.is_none();
        let peers = match saved {
            Some(peers) => peers,
            None => crate::previous::machines(&directory)?,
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
        if import {
            storage::write_synced(&machines_path, &valid)?;
        }
        let settings_path = directory.join("compose-settings.cbor");
        let mut appearance = match storage::read(&settings_path)? {
            Some(appearance) => appearance,
            None => {
                let appearance = crate::previous::appearance(&directory, &valid)?;
                storage::write(&settings_path, &appearance)?;
                appearance
            }
        };
        if let Some(saved) = &appearance.relay_url
            && let Ok(url) = parse_relay_url(saved)
        {
            appearance.relay_url = url.map(|url| url.to_string());
        }
        Ok(Self {
            directory,
            cache: cache::Cache::new(cache),
            store: Mutex::new(Store {
                peers: valid,
                drafts: HashMap::new(),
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
        })
    }
}

#[cfg(feature = "bindings")]
#[uniffi::export]
fn open_client(directory: String, cache: String) -> Result<Arc<MobileClient>, MobileError> {
    MobileClient::open_with_cache(directory.into(), Path::new(&cache)).map(Arc::new)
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
        let confirmed =
            if let Some(saved) = peers.iter_mut().find(|saved| saved.peer_id == peer.id()) {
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

    pub fn cached_catalog(&self, machine: String) -> Result<Option<CatalogPage>, MobileError> {
        let owner = self.machine_id(&machine)?;
        let selected = {
            let store = self.store()?;
            let saved = &store.appearance;
            saved
                .session
                .filter(|_| saved.machine.as_ref() == Some(&machine))
        };
        Ok(self.cache.catalog(owner, selected))
    }

    pub async fn session_alerts(
        &self,
        machine: String,
        revision: Option<u64>,
    ) -> Result<AlertUpdate, MobileError> {
        let client = self.connected(&machine).await?;
        match self.rpc(client, Request::alerts(revision)).await? {
            Response::Alerts { revision, items } => Ok(AlertUpdate::Changed {
                revision,
                items: items
                    .into_iter()
                    .map(|item| ChatAlert {
                        id: item.id,
                        session: item.session.local,
                        kind: item.kind,
                        title: item.title,
                        preview: item.preview,
                    })
                    .collect(),
            }),
            Response::Current => Ok(AlertUpdate::Current),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn catalog(
        &self,
        machine: String,
        query: String,
        offset: u32,
    ) -> Result<CatalogPage, MobileError> {
        let generation = self.cache.generation();
        let client = self.identified(&machine).await?;
        let owner = client.machine();
        let initial = query.is_empty() && offset == 0;
        match self
            .rpc(client, Request::catalog(query, offset as usize))
            .await?
        {
            Response::Catalog {
                sessions,
                counts,
                machine_name,
            } => {
                if !machine_name.is_empty() {
                    let mut store = self.store()?;
                    let mut peers = store.peers.clone();
                    if let Some(peer) = peers.iter_mut().find(|peer| peer.peer_id == owner)
                        && peer.name != machine_name
                    {
                        peer.name = machine_name;
                        self.save_peers(&peers)?;
                        store.peers = peers;
                    }
                }
                let page = CatalogPage {
                    next_offset: counts.next_offset(offset),
                    chats: sessions.into_iter().map(Chat::from).collect(),
                    counts: Some(counts.into()),
                };
                if initial {
                    self.cache.save_catalog(owner, generation, &page);
                }
                Ok(page)
            }
            other => Err(MobileError::from_response(other)),
        }
    }

    pub async fn projects(&self, machine: String) -> Result<Vec<Project>, MobileError> {
        let owner = self.machine_id(&machine)?;
        let generation = self.cache.generation();
        let client = self.connected(&machine).await?;
        let projects: Vec<Project> = match self.rpc(client, Request::Projects).await? {
            Response::Projects { projects } => Ok(projects
                .into_iter()
                .map(|project| Project {
                    id: project.id.local.0.to_vec(),
                    name: project.label,
                    locations: project.locations.into(),
                    updated_ms: project.updated_ms,
                })
                .collect()),
            other => Err(MobileError::from_response(other)),
        }?;
        self.cache.save_projects(owner, generation, &projects);
        Ok(projects)
    }

    pub fn cached_projects(&self, machine: String) -> Result<Vec<Project>, MobileError> {
        let owner = self.machine_id(&machine)?;
        Ok(self.cache.projects(owner))
    }

    pub fn cached_history(
        &self,
        machine: String,
        session: i64,
    ) -> Result<Option<HistoryPage>, MobileError> {
        let session = MachineSessionId::new(self.machine_id(&machine)?, session);
        Ok(self.cache.history(session))
    }

    pub async fn history(
        &self,
        machine: String,
        session: i64,
        before: Option<u64>,
        revision: Option<u64>,
    ) -> Result<HistoryUpdate, MobileError> {
        let generation = self.cache.generation();
        let client = self.connected(&machine).await?;
        let session = MachineSessionId::new(client.machine(), session);
        let previous = self
            .cache
            .resident(session, revision.filter(|_| before.is_none()));
        match remote::read(
            &client,
            session,
            before.map(|start| start as usize),
            revision.filter(|_| previous.is_some()),
            previous.as_deref().and_then(cache::Tail::last),
        )
        .await
        {
            Ok(TranscriptRead::Resident(_)) => Ok(HistoryUpdate::Unchanged),
            Ok(TranscriptRead::Missing) => {
                self.cache.invalidate(session.machine, Some(session.local));
                Ok(HistoryUpdate::Missing)
            }
            Ok(TranscriptRead::Page(revision, mut page)) => {
                // Only this sender's receipts can settle its local outbox.
                let scope = client.submission_scope(session.local);
                for row in &mut page.rows {
                    if row.kind == RowKind::User
                        && let Some(key) = row.submission_id.as_deref()
                        && key.starts_with("mobile-")
                        && let Some(local) = key.strip_suffix(&scope)
                    {
                        Arc::make_mut(row).submission_id = Some(local.to_owned());
                    }
                }
                if before.is_none() {
                    self.cache
                        .update(session, generation, previous.as_deref(), revision, &page)?;
                }
                Ok(HistoryUpdate::Page {
                    page: HistoryPage::from_live(revision, page),
                })
            }
            Err(RemoteFailure::Connection(error)) => {
                if error.connection_failed() {
                    self.forget_connection(&client).await;
                }
                Err(error.into())
            }
            Err(RemoteFailure::Rejected(reason)) => Err(MobileError::message(reason.to_string())),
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
            .rpc(
                client,
                match change {
                    Some(change) => Request::WriteDraft { session, change },
                    None => Request::ReadDraft {
                        session,
                        revision: None,
                    },
                },
            )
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
    ) -> Result<Option<Vec<PendingMessage>>, MobileError> {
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
                self.settle_send(&machine, session, &path, &pending, None)?;
                confirmed = true;
            }
        }
        if !confirmed {
            return Ok(None);
        }
        Ok(Some(self.pending_messages_for(owner, session)?))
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
        let blocked = self.project_issue(owner, session)?.is_some()
            && self.pending_paths(owner, session)?.first() == Some(&path);
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        if let Some(source) = pending.voice_source {
            self.finish_voice_delivery(&machine, source, pending.id)?;
        }
        drop(state);
        if blocked && let Some((_, next)) = self.pending_send(owner, session)? {
            self.retry_local_project(owner, session, &sessions::submission_key(next.id))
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
        self.with_send_target(&machine, session, |owner, session| {
            let id = sessions::submission_id()?;
            let key = sessions::submission_key(id);
            let path = self.next_pending_path(owner, session, &key)?;
            self.with_draft(&machine, session, |drafts| {
                let attachment = drafts.current_upload();
                let pending =
                    PendingSend::message(id, draft.text.clone(), steer, attachment.clone())?;
                fs::create_dir_all(path.parent().ok_or_else(state_error)?)?;
                storage::write(&path, &pending)?;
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
        })
        .await
    }

    pub async fn request_retry(
        &self,
        machine: String,
        session: i64,
        key: String,
    ) -> Result<(), MobileError> {
        let owner = self.machine_id(&machine)?;
        if self.retry_local_project(owner, session, &key).await? {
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
            match &mut pending.state {
                PendingState::Queued => return Ok(()),
                PendingState::Sending => {
                    pending.state = PendingState::Unconfirmed {
                        reason: "Delivery could not be confirmed.".into(),
                        retry: true,
                    }
                }
                PendingState::Unconfirmed { retry, .. } | PendingState::Failed { retry, .. } => {
                    *retry = true
                }
            }
            storage::write(&path, &pending)?;
        }
        Ok(())
    }

    pub fn waiting_messages(&self) -> Result<Vec<WaitingMessage>, MobileError> {
        // Staging publishes the outbox entry and clears the draft under the store lock.
        // Don't read an entry that staging can still roll back.
        let store = self.store()?;
        let mut waiting = Vec::new();
        for peer in &store.peers {
            let owner = peer.peer_id;
            let root = self.directory.join("outbox").join(owner.to_string());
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
                if features::is_project_session(session)
                    || self.promoted_session(owner, session)?.is_some()
                {
                    continue;
                }
                for path in self.pending_paths(owner, session)? {
                    let Some(send) = read_pending(&path).ok().flatten() else {
                        continue;
                    };
                    if send.queued() {
                        waiting.push(WaitingMessage {
                            machine: peer.peer_id.to_string(),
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
        if features::is_project_session(session) {
            return Ok(None);
        }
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
            });
            *state = Arc::downgrade(&attempt);
            (pending, attempt)
        };
        let mut phase = attempt.phase.subscribe();
        let prepared = tokio::select! {
            biased;
            _ = phase.wait_for(|phase| *phase == DeliveryPhase::Dismissed) => return Ok(None),
            prepared = self.prepare_delivery(&machine, &mut pending) => prepared,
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
                        .unconfirmed(&attempt.path, error.to_string(), !pending.uncertain())
                        .map(Some);
                }
            };
            // Only work that could not have reached the desktop may resume automatically.
            // Keep the queued state in memory so a failed pre-send connection
            // can restore the full retry reason. A restart sees only Sending.
            let queued = std::mem::replace(&mut pending.state, PendingState::Sending);
            storage::write(&attempt.path, &pending)?;
            pending.state = queued;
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

    // A project send can move to a desktop draft, then to a started chat.
    // Hold the source lock while resolving the destination and editing its outbox.
    async fn with_send_target<T>(
        &self,
        machine: &str,
        session: i64,
        edit: impl FnOnce(DeviceId, i64) -> Result<T, MobileError>,
    ) -> Result<T, MobileError> {
        let owner = self.machine_id(machine)?;
        let queue = self.send_queue(owner, session)?;
        let _source = queue.state.lock().await;
        let Some(target) = self.promoted_session(owner, session)? else {
            return edit(owner, session);
        };
        let queue = self.send_queue(owner, target)?;
        let _target = queue.state.lock().await;
        edit(owner, target)
    }

    fn machine_id(&self, id: &str) -> Result<DeviceId, MobileError> {
        self.store()?
            .peer(id)
            .map(|peer| peer.peer_id)
            .ok_or_else(|| MobileError::message("This desktop is no longer paired."))
    }

    fn save_peers(&self, peers: &[ConfirmedPeer]) -> Result<(), MobileError> {
        Ok(storage::write_synced(
            &self.directory.join("compose-machines.cbor"),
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
        // Keep the large connection future out of every request that may need to dial.
        let client = tokio::select! {
            _ = changes.changed() => return Err(network_changed()),
            result = Box::pin(self.connect_peer(id, network, &dial)) => result?,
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
        let owner = self.machine_id(id)?;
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
        };
        let relay = async {
            let Some(relay) = self.configured_relay().await? else {
                return Ok(None);
            };
            farcaster_pairing::run(async move { relay.connect(owner).await })
                .await
                .map(Some)
        };
        let client = Arc::new(if use_relay {
            with_relay_fallback(direct, relay).await?
        } else {
            direct.await?
        });
        if !matches!(dial, Dial::Automatic) {
            match remote::request(client.clone(), Request::Projects).await? {
                Response::Projects { .. } => {}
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
            .find(|peer| peer.peer_id == client.machine())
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

    async fn configured_relay(&self) -> Result<Option<RelaySession>, Error> {
        let mut endpoint = self.relay.lock().await;
        if let Some(endpoint) = &*endpoint {
            return Ok(Some(endpoint.clone()));
        }
        let configured = self
            .store()
            .map_err(|e| Error::Runtime(e.to_string()))?
            .appearance
            .relay_url
            .clone();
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
        if response.as_ref().is_err_and(Error::connection_failed) {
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
        let owner = store
            .peer(id)
            .map(|peer| peer.peer_id)
            .ok_or_else(state_error)?;
        let session = if follow_promotion {
            self.promoted_session(owner, session)?.unwrap_or(session)
        } else {
            session
        };
        let drafts = store.drafts.entry(owner).or_insert_with(|| {
            drafts::open(
                Some(&self.directory),
                Some(owner),
                Some(MachineSessionId::new(owner, session)),
            )
        });
        if drafts.current_buffer() != session.to_string() {
            drafts.switch_to(session.to_string(), drafts.current());
        }
        self.recover_voice_attachment_move(owner, session, drafts)?;
        f(drafts)
    }

    fn pending_folder(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("outbox")
            .join(owner.to_string())
            .join(session.to_string())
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
            .join(format!("q-{stamp:039}-{key}.cbor")))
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
        let mut issue = self.project_issue(owner, session)?;
        for path in self.pending_paths(owner, session)? {
            match read_pending(&path) {
                Ok(Some(send)) => {
                    let setup = issue.take();
                    messages.push(PendingMessage {
                        key: sessions::submission_key(send.id),
                        waiting_for_connection: setup.is_none() && send.queued(),
                        voice: send.voice_source.is_some(),
                        failed: setup.is_some() || send.failed(),
                        can_retry: true,
                        failure_reason: setup.or(match send.state {
                            PendingState::Failed { reason, .. }
                            | PendingState::Unconfirmed { reason, .. } => Some(reason),
                            _ => None,
                        }),
                        attachment: send
                            .composer_attachment
                            .as_ref()
                            .or(send.attachment.as_ref())
                            .map(features::upload_label),
                        text: if send.voice_source.is_some()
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
        let entries = match fs::read_dir(self.pending_folder(owner, session)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut pending = Vec::new();
        for entry in entries {
            let path = entry?.path();
            if path.extension().is_some_and(|ext| ext == "cbor") {
                pending.push(path);
            }
        }
        pending.sort_unstable();
        Ok(pending)
    }

    async fn prepare_delivery(
        &self,
        machine: &str,
        pending: &mut PendingSend,
    ) -> Result<Arc<Client>, MobileError> {
        let client = self.connected(machine).await?;
        if let Some(source) = pending.voice_source
            && pending.text.is_empty()
            && pending.attachment.is_none()
        {
            self.transcribe_pending_voice(client.clone(), machine, source, pending)
                .await?;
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
        let mode = if pending.steer {
            Delivery::Steer
        } else {
            Delivery::Queue
        };
        let request = Request::Submit {
            target: remote::submission_target(session),
            id,
            mode,
            text: pending.text.clone(),
            attachments: pending
                .attachment
                .iter()
                .chain(&pending.composer_attachment)
                .cloned()
                .collect(),
        };
        let started = Arc::new(AtomicBool::new(false));
        let response = farcaster_pairing::run({
            let (client, started) = (client.clone(), started.clone());
            async move { client.request_tracked(request, &started).await }
        })
        .await;
        if response.as_ref().is_err_and(Error::connection_failed) {
            self.forget_connection(&client).await;
        }
        if let Err(Error::Incompatible(update)) = &response {
            let _state = queue.state.lock().await;
            // The desktop either refused the handshake or explicitly rejected
            // this operation. An unreadable reply can follow an accepted send.
            let refused = update.on_server() || !started.load(Ordering::Acquire);
            return pending.unconfirmed(
                &attempt.path,
                update.to_string(),
                refused && !pending.uncertain(),
            );
        }
        let disconnected = matches!(response, Err(Error::Connection | Error::Timeout));
        let already_submitted = matches!(
            &response,
            Ok(Response::Rejected(Rejection::AlreadySubmitted))
        ) && local > 0
            && transcript_contains(&client, session, id).await;
        let _state = queue.state.lock().await;
        let path = &attempt.path;
        if disconnected && !started.load(Ordering::Acquire) {
            storage::write(path, &pending)?;
            return Ok(SendResult::WaitingForConnection);
        }
        let promoted = match response {
            Ok(Response::Submitted) if local > 0 => None,
            Ok(Response::ChatStarted { session })
                if local < 0 && !session.draft && local.checked_neg() == Some(session.id.local) =>
            {
                Some(session)
            }
            Ok(Response::Rejected(_)) if already_submitted => None,
            Ok(Response::ApprovalRequired(reason)) => {
                return pending.unconfirmed(path, reason, false);
            }
            Ok(Response::Rejected(reason)) if reason.delivery_uncertain() => {
                return pending.unconfirmed(path, reason.to_string(), false);
            }
            Ok(Response::Rejected(reason)) => {
                return pending.unconfirmed(path, reason.to_string(), !pending.uncertain());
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
        self.settle_send(machine, local, path, &pending, promoted_id)?;
        Ok(match promoted {
            Some(session) => SendResult::Started {
                chat: session.into(),
            },
            None => SendResult::Submitted,
        })
    }

    fn settle_send(
        &self,
        machine: &str,
        local: i64,
        path: &Path,
        pending: &PendingSend,
        promoted: Option<i64>,
    ) -> Result<(), MobileError> {
        if let Some(id) = promoted {
            let owner = self.machine_id(machine)?;
            self.with_draft_buffer(machine, local, false, |drafts| {
                drafts.promote(&local.to_string(), id.to_string());
                futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)?;
                self.move_pending(owner, local, id, Some(path))
            })?;
            self.select_promoted(machine, local, id)?;
        }
        if let Some(source) = pending.voice_source {
            self.finish_voice_delivery(machine, source, pending.id)?;
        }
        fs::remove_file(path)?;
        Ok(())
    }

    fn promotion_path(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("promoted-drafts")
            .join(owner.to_string())
            .join(format!("{session}.cbor"))
    }

    fn promoted_session(&self, owner: DeviceId, session: i64) -> Result<Option<i64>, MobileError> {
        let mut current = session;
        // A local project queue first becomes a desktop draft, then a started chat.
        for _ in 0..3 {
            if current >= 0 {
                break;
            }
            let Some(target) = storage::read(&self.promotion_path(owner, current))? else {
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
            let pending = match read_pending(&path) {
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
        storage::write(&self.promoted_voice_path(owner, to), &from)?;
        Ok(storage::write(&marker, &to)?)
    }

    fn promoted_voice_path(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("promoted-drafts")
            .join(owner.to_string())
            .join(format!("voice-{session}.cbor"))
    }
}

fn read_pending(path: &Path) -> Result<Option<PendingSend>, io::Error> {
    let result = storage::read(path);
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
    match remote::read(client, session, None, None, None).await {
        Ok(TranscriptRead::Page(_, page)) => page.rows.iter().any(|row| {
            row.kind == RowKind::User && row.submission_id.as_deref() == Some(&submission)
        }),
        _ => false,
    }
}

fn state_error() -> MobileError {
    MobileError::message("Could not access chat state.")
}

fn network_changed() -> MobileError {
    MobileError::DesktopUnavailable
}

fn machine(peer: &ConfirmedPeer) -> Machine {
    Machine {
        id: peer.peer_id.to_string(),
        label: peer.label(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "client_tests.rs"]
mod tests;
