//! Session requests between already-paired devices. The serving app decides
//! which device IDs can read or send to each session.

use std::{
    future::Future,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub use farcaster_agent_protocol::{QuestionRequest, QuestionResponse};
use farcaster_conversation::RunStatus;
use iroh::{
    EndpointAddr,
    endpoint::{Connection, IncomingAddr, RecvStream, SendStream},
};
use minicbor::{Decode, Encode};
use tokio::{sync::Semaphore, time::timeout};
use tokio_util::sync::CancellationToken;

use crate::{
    DeviceId, DeviceKey, Error, IO_TIMEOUT, Peer, RelayUrl, bind_endpoint, bind_session_endpoint,
    is_lan,
};

mod conditional;
mod transcript;
mod upload;
mod wire;
pub use farcaster_conversation::display::{
    ATTACHED_IMAGE_LABEL, ActivityTool, ActivityToolStatus, Row, RowKind,
};
pub use transcript::{Transcript, TranscriptCache, TranscriptDelta, TranscriptQuery, shared_rows};
pub use upload::{FileUpload, ImageAttachment, Upload};
#[cfg(test)]
use wire::decode_response;
use wire::encode_response;
pub(crate) use wire::{ALPN, LEGACY_ALPN};
pub use wire::{Rejection, Update};

pub const PAIRING_PORT: u16 = 7433;
pub const SESSION_PORT: u16 = 7434;
pub const CATALOG_PAGE_SIZE: usize = 100;
pub const TRANSCRIPT_PAGE_SIZE: usize = 80;
pub const MAX_PROMPT_BYTES: usize = 32 * 1024;
const MAX_REQUEST_BYTES: usize = 256 * 1024;
pub const MAX_IMAGE_BYTES: usize = 768 * 1024;
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
pub const VOICE_PART_BYTES: usize = 30 * 16_000 * 2;
pub const PCM_WAV_HEADER_BYTES: usize = 44;
pub const PCM_BYTES_PER_MILLISECOND: usize = 32;
const MAX_ATTACHMENTS_REQUEST_BYTES: usize = MAX_FILE_BYTES * 2 + MAX_REQUEST_BYTES;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
const HISTORY_STALL: Duration = Duration::from_secs(2);
const HANDLER_TIMEOUT: Duration = Duration::from_secs(20);
const DICTATION_TIMEOUT: Duration = Duration::from_secs(45);

/// A database key is only meaningful on the machine that issued it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct MachineKey<T> {
    pub machine: DeviceId,
    pub local: T,
}

impl<T> MachineKey<T> {
    pub fn new(machine: DeviceId, local: T) -> Self {
        Self { machine, local }
    }

    pub fn with_local(self, local: T) -> Self {
        Self { local, ..self }
    }
}

pub type MachineSessionId = MachineKey<i64>;
pub type MachineProjectId = MachineKey<ProjectId>;

// Numbers on the wire belong exclusively to the authenticated serving machine.
// Client callers use the qualified types in both directions.
pub type Request = SessionRequest<i64, ProjectId>;
pub type RemoteRequest = SessionRequest<MachineSessionId, MachineProjectId>;
pub type Response = SessionResponse<i64, ProjectId>;
pub type RemoteResponse = SessionResponse<MachineSessionId, MachineProjectId>;
pub type Session = SessionRecord<i64>;
pub type RemoteSession = SessionRecord<MachineSessionId>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Encode, Decode)]
#[cbor(transparent)]
pub struct ProjectId(#[cbor(n(0), with = "minicbor::bytes")] pub [u8; 16]);

#[derive(Clone, Encode, Decode)]
pub struct ProjectRecord<P> {
    #[n(0)]
    pub id: P,
    #[n(1)]
    pub label: String,
    #[n(2)]
    pub locations: ProjectLocations,
    #[n(3)]
    pub updated_ms: Option<u64>,
}

#[derive(Clone, Encode, Decode)]
pub struct ProjectLocations {
    #[n(0)]
    pub previous_ids: Vec<ProjectId>,
    #[n(1)]
    pub uid: ProjectId,
    #[n(2)]
    pub new_directory: bool,
    #[n(3)]
    pub mode_revision: i64,
    #[n(4)]
    pub directories: Vec<(ProjectId, String)>,
}

pub type Project = ProjectRecord<ProjectId>;
pub type RemoteProject = ProjectRecord<MachineProjectId>;

#[derive(Clone, Debug, Encode, Decode)]
pub struct CheckoutCatalog {
    #[n(0)]
    pub machine_name: String,
    #[n(1)]
    pub projects: Vec<ProjectCheckouts>,
}

#[derive(Clone, Debug, Encode, Decode)]
pub struct ProjectCheckouts {
    #[n(0)]
    pub uid: ProjectId,
    #[n(1)]
    pub name: String,
    #[n(2)]
    pub default_path: String,
    #[n(3)]
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, Encode, Decode)]
pub struct ProjectGitStatus {
    #[n(0)]
    pub observed_at: u64,
    #[n(1)]
    pub checkouts: Vec<CheckoutGitStatus>,
}

#[derive(Clone, Debug, Encode, Decode)]
pub struct CheckoutGitStatus {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub branch: Option<String>,
    #[n(2)]
    pub comparison: Option<CheckoutComparison>,
    #[n(3)]
    pub tracks_upstream: bool,
    #[n(4)]
    pub dirty: bool,
    #[n(5)]
    pub operation_in_progress: bool,
    #[n(6)]
    pub checked_at: Option<u64>,
    #[n(7)]
    pub fetch_failed: bool,
    #[n(8)]
    pub worktree_of: Option<String>,
    #[n(9)]
    pub linked_worktree: bool,
    #[n(10)]
    pub managed_worktree: bool,
    #[n(11)]
    pub unavailable: Option<String>,
}

#[derive(Clone, Debug, Encode, Decode)]
pub struct CheckoutComparison {
    #[n(0)]
    pub reference: String,
    #[n(1)]
    pub commit: String,
    #[n(2)]
    pub ahead: u64,
    #[n(3)]
    pub behind: u64,
}

pub const CHECKOUT_PAGE_SIZE: usize = 80;

#[derive(Clone, Copy, Encode, Decode)]
pub enum CheckoutQuery {
    #[n(0)]
    Files {
        #[n(0)]
        offset: usize,
    },
    #[n(2)]
    Count,
    #[n(1)]
    Diff {
        #[cbor(n(0), with = "minicbor::bytes")]
        key: [u8; 32],
    },
}

#[derive(Clone, Encode, Decode)]
pub struct CheckoutFile {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub key: [u8; 32],
    #[n(1)]
    pub path: String,
    #[n(2)]
    pub status: String,
}

#[derive(Encode, Decode)]
pub struct CheckoutPage {
    #[n(0)]
    pub branch: String,
    #[n(1)]
    pub file_count: usize,
    #[n(2)]
    pub files: Vec<CheckoutFile>,
    #[n(3)]
    pub offset: usize,
    #[n(4)]
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub struct HarnessChoice {
    #[n(0)]
    pub backend: String,
    #[n(1)]
    pub profile: Option<String>,
    #[n(2)]
    pub label: String,
}

#[derive(Clone, Encode, Decode)]
pub enum ChatSetup {
    #[n(0)]
    Harnesses,
    #[n(1)]
    SetMode {
        #[n(0)]
        expected_project: ProjectId,
        #[n(1)]
        new_directory: bool,
        #[n(2)]
        revision: i64,
    },
    #[n(2)]
    Launch {
        #[n(0)]
        expected_project: ProjectId,
        #[n(1)]
        settings: LaunchSettings,
    },
    #[n(3)]
    Models {
        #[n(0)]
        directory: Option<ProjectId>,
        #[n(1)]
        backend: String,
        #[n(2)]
        profile: Option<String>,
        #[n(3)]
        refresh: bool,
    },
    #[n(4)]
    Skills {
        #[n(0)]
        directory: Option<ProjectId>,
        #[n(1)]
        backend: String,
        #[n(2)]
        profile: Option<String>,
    },
}

#[derive(Clone, Encode, Decode)]
pub struct LaunchSettings {
    #[n(0)]
    pub mode_revision: i64,
    #[n(1)]
    pub new_directory: bool,
    #[cbor(n(2), with = "minicbor::bytes")]
    pub key: [u8; 16],
    #[n(3)]
    pub directory: Option<ProjectId>,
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

#[derive(Encode, Decode)]
pub struct AlertWatch {
    #[n(0)]
    pub revision: Option<u64>,

    #[n(1)]
    wait_secs: u16,
}

impl AlertWatch {
    const MAX_SECS: u16 = 120;

    pub fn wait(&self) -> Duration {
        Duration::from_secs(self.wait_secs.clamp(15, Self::MAX_SECS).into())
    }
}

#[derive(Encode, Decode)]
pub enum SessionRequest<I, P> {
    #[n(0)]
    RelayOffer,
    #[n(1)]
    Alerts(#[n(0)] AlertWatch),
    #[n(2)]
    Identify {
        #[n(0)]
        name: String,
    },
    #[n(4)]
    Projects,
    #[n(5)]
    ProjectCheckouts,
    #[n(6)]
    ProjectGitStatus {
        #[n(0)]
        project: ProjectId,
    },
    #[n(7)]
    SetupChat {
        #[n(0)]
        project: P,
        #[n(1)]
        setup: ChatSetup,
    },
    #[n(9)]
    Checkout {
        #[n(0)]
        session: I,
        #[n(1)]
        query: CheckoutQuery,
    },
    #[n(10)]
    SessionInfo {
        #[n(0)]
        session: I,
    },
    #[n(11)]
    Archive {
        #[n(0)]
        session: I,
    },
    #[n(12)]
    Restore {
        #[n(0)]
        session: I,
    },
    #[n(13)]
    SetPinned {
        #[n(0)]
        session: I,
        #[n(1)]
        pinned: bool,
    },
    #[n(14)]
    MoveSession {
        #[n(0)]
        session: I,
        #[n(1)]
        target: I,
        #[n(2)]
        after: bool,
        #[n(3)]
        grouped: bool,
    },
    #[n(15)]
    SetControls {
        #[n(0)]
        session: I,
        #[n(1)]
        provider: String,
        #[n(2)]
        model: String,
        #[n(3)]
        effort: Option<String>,
    },
    #[n(16)]
    Catalog {
        #[n(0)]
        query: String,
        #[n(1)]
        offset: usize,
        #[n(2)]
        revision: Option<u64>,
    },
    #[n(17)]
    Transcript {
        #[n(0)]
        session: I,
        #[n(1)]
        query: TranscriptQuery,
    },
    #[n(18)]
    AnswerQuestions {
        #[n(0)]
        session: I,
        #[n(1)]
        response: QuestionResponse,
    },
    #[n(19)]
    Stop {
        #[n(0)]
        session: I,
    },
    #[n(20)]
    Submit {
        #[n(0)]
        target: SubmitTarget<I>,
        #[cbor(n(1), with = "minicbor::bytes")]
        id: [u8; 16],
        #[n(2)]
        mode: Delivery,
        #[n(3)]
        text: String,
        #[cbor(n(4), decode_with = "upload::decode_attachments")]
        attachments: Vec<Upload>,
    },
    #[n(21)]
    SaveVoicePart {
        #[cbor(n(0), with = "minicbor::bytes")]
        id: [u8; 16],
        #[n(1)]
        index: u64,
        #[cbor(
            n(2),
            encode_with = "minicbor::bytes::encode",
            decode_with = "upload::decode_voice"
        )]
        pcm: Vec<u8>,
    },
    #[n(22)]
    TranscribeVoicePart {
        #[cbor(n(0), with = "minicbor::bytes")]
        id: [u8; 16],
        #[n(1)]
        index: u64,
    },
    #[n(23)]
    CheckDictation,
    #[n(24)]
    ReadDraft {
        #[n(0)]
        session: I,
        #[n(1)]
        revision: Option<u64>,
    },
    #[n(25)]
    WriteDraft {
        #[n(0)]
        session: I,
        #[n(1)]
        change: DraftEdit,
    },
    #[n(26)]
    Skills {
        #[n(0)]
        session: I,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum SubmitTarget<I> {
    #[n(0)]
    Session(#[n(0)] I),
    #[n(1)]
    Draft(#[n(0)] I),
}

#[derive(Clone, Encode, Decode)]
pub struct DraftEdit {
    #[n(0)]
    pub revision: String,
    #[n(1)]
    pub text: String,
}

impl<I, P> SessionRequest<I, P> {
    pub fn catalog(query: String, offset: usize) -> Self {
        Self::Catalog {
            query,
            offset,
            revision: None,
        }
    }

    pub fn alerts(revision: Option<u64>) -> Self {
        Self::Alerts(AlertWatch {
            revision,
            wait_secs: AlertWatch::MAX_SECS,
        })
    }

    fn wire_limit(&self) -> usize {
        match self {
            Self::Submit { attachments, .. } => {
                MAX_REQUEST_BYTES + MAX_FILE_BYTES * attachments.len().min(2)
            }
            Self::SaveVoicePart { .. } => VOICE_PART_BYTES + 128,
            _ => MAX_REQUEST_BYTES,
        }
    }

    pub fn voice_part(id: [u8; 16], index: u64, audio: &[u8]) -> Result<Self, Error> {
        if !valid_voice_part(audio) {
            return Err(Error::Protocol);
        }
        Ok(Self::SaveVoicePart {
            id,
            index,
            pcm: audio.to_vec(),
        })
    }

    fn transcribes(&self) -> bool {
        matches!(self, Self::TranscribeVoicePart { .. })
    }

    fn handler_timeout(&self) -> Duration {
        match self {
            Self::Alerts(watch) => watch.wait() + IO_TIMEOUT,
            _ if self.transcribes() => DICTATION_TIMEOUT,
            _ => HANDLER_TIMEOUT,
        }
    }

    fn requested_revision(&self) -> Option<u64> {
        match self {
            Self::Catalog { revision, .. } | Self::ReadDraft { revision, .. } => *revision,
            _ => None,
        }
    }

    fn validate(&self, len: usize, local: impl Fn(&I) -> i64) -> Result<(), Rejection> {
        if len > self.wire_limit() {
            return Err(Rejection::TooLarge);
        }
        let valid = match self {
            Self::Submit {
                target,
                attachments,
                text,
                ..
            } => {
                let valid_target = match target {
                    SubmitTarget::Session(id) => local(id) > 0,
                    SubmitTarget::Draft(id) => (i64::MIN + 1..0).contains(&local(id)),
                };
                valid_target && text.len() <= MAX_PROMPT_BYTES && attachments.len() <= 2
            }
            Self::SaveVoicePart { pcm, .. } => valid_voice_part(pcm),
            _ => true,
        };
        valid.then_some(()).ok_or(Rejection::InvalidRequest)
    }
}

fn valid_voice_part(pcm: &[u8]) -> bool {
    !pcm.is_empty() && pcm.len() <= VOICE_PART_BYTES && pcm.len().is_multiple_of(2)
}

pub fn pcm_wav(audio: &[u8]) -> Vec<u8> {
    // The phone captures 16 kHz mono signed 16-bit little-endian samples.
    let size = audio.len() as u32;
    let mut wav = Vec::with_capacity(PCM_WAV_HEADER_BYTES + audio.len());
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + size).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // one channel
    wav.extend_from_slice(&16000u32.to_le_bytes());
    wav.extend_from_slice(&32000u32.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes()); // bytes per sample frame
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&size.to_le_bytes());
    wav.extend_from_slice(audio);
    wav
}

#[derive(Clone, Copy, Encode, Decode)]
pub enum Delivery {
    #[n(0)]
    Steer,
    #[n(1)]
    Queue,
}

#[derive(Clone, Default, Encode, Decode)]
pub struct SidebarItem {
    /// Ordinal in this machine's saved order, before splitting into sections.
    #[n(0)]
    pub position: u32,
    #[n(1)]
    pub pin: Option<u32>,
    #[n(2)]
    pub working: Option<u32>,
    #[n(3)]
    pub archived: bool,
    /// The desktop has submitted the draft but has no transcript ID yet.
    #[n(4)]
    pub awaiting_session: bool,
    #[n(5)]
    pub folder: Option<SidebarFolder>,
    #[n(6)]
    pub project_position: Option<u32>,
}

#[derive(Clone, Encode, Decode)]
pub struct SidebarFolder {
    #[n(0)]
    pub position: u32,
    #[n(1)]
    pub name: String,
}

#[derive(Clone, Copy, Default, Encode, Decode)]
pub struct SidebarCounts {
    #[n(0)]
    pub pinned: u32,
    #[n(1)]
    pub active: u32,
    #[n(2)]
    pub working: u32,
    #[n(3)]
    pub archived: u32,
}

impl SidebarCounts {
    /// Each section covers the same index range, even if they differ in length.
    pub fn next_offset(self, offset: u32) -> Option<u32> {
        let next = offset.checked_add(CATALOG_PAGE_SIZE as u32)?;
        [self.pinned, self.active, self.working, self.archived]
            .into_iter()
            .any(|count| count > next)
            .then_some(next)
    }
}

#[derive(Clone, Encode, Decode)]
pub struct SessionRecord<I> {
    #[n(0)]
    pub sidebar: Option<SidebarItem>,
    #[n(1)]
    pub draft: bool,
    #[n(2)]
    pub id: I,
    #[n(3)]
    pub title: String,
    #[n(4)]
    pub project: String,
    #[n(5)]
    pub project_uid: Option<ProjectId>,
    #[n(6)]
    pub backend: String,
    #[n(7)]
    pub preview: String,
    #[n(8)]
    pub status: Option<RunStatus>,
    #[n(9)]
    pub running: bool,
    #[n(10)]
    pub updated_ms: Option<u64>,
}

impl RemoteSession {
    pub fn archived(&self) -> bool {
        self.sidebar.as_ref().is_some_and(|item| item.archived)
    }

    pub fn awaiting_session(&self) -> bool {
        self.sidebar
            .as_ref()
            .is_some_and(|item| item.awaiting_session)
    }

    pub fn can_edit(&self) -> bool {
        !self.archived() && !self.awaiting_session()
    }
}

#[derive(Clone, Default, Encode, Decode)]
pub struct Controls {
    #[n(0)]
    pub models: Vec<ModelChoice>,
    #[n(1)]
    pub selected: Option<(String, String)>,
    #[n(2)]
    pub effort: Option<String>,

    #[n(3)]
    pub can_stop: bool,

    #[n(4)]
    pub composer_drafts: bool,

    /// Available without starting a backend. Otherwise query Skills on demand.
    #[n(5)]
    pub skills: Option<Vec<SkillChoice>>,
}

#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct SkillChoice {
    /// Omit the dollar alias for skills that must start the message as a slash command.
    #[n(0)]
    pub alias: Option<String>,
    #[n(1)]
    pub command: String,
    #[n(2)]
    pub description: Option<String>,
}

#[derive(Clone, Encode, Decode)]
pub struct ModelChoice {
    #[n(0)]
    pub provider: String,
    #[n(1)]
    pub id: String,
    #[n(2)]
    pub name: String,
    #[n(3)]
    pub efforts: Vec<Option<String>>,
}

impl Controls {
    pub fn allows(&self, provider: &str, model: &str, effort: &Option<String>) -> bool {
        self.models.iter().any(|m| {
            m.provider == provider
                && m.id == model
                && (m.efforts.contains(effort) || (m.efforts.is_empty() && effort.is_none()))
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode)]
pub enum AlertKind {
    #[n(0)]
    Question,
    #[n(1)]
    Input,
    #[n(2)]
    Completed,
    #[n(3)]
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode)]
pub struct SessionAlert<I> {
    #[n(0)]
    pub id: u64,
    #[n(1)]
    pub session: I,
    #[n(2)]
    pub kind: AlertKind,
    #[n(3)]
    pub title: String,
    #[n(4)]
    pub preview: Option<String>,
}

#[derive(Encode, Decode)]
pub enum SessionResponse<I, P> {
    #[n(0)]
    RelayOffer(#[n(0)] Option<String>),
    #[n(1)]
    Alerts {
        #[n(0)]
        revision: u64,
        #[n(1)]
        items: Vec<SessionAlert<I>>,
    },
    #[n(2)]
    Harnesses {
        #[n(0)]
        choices: Vec<HarnessChoice>,
        #[n(1)]
        preferred: Option<usize>,
    },
    #[n(3)]
    ChatModels(#[n(0)] Controls),
    #[n(4)]
    CheckoutCount(#[n(0)] usize),
    #[n(5)]
    CheckoutFiles(#[n(0)] CheckoutPage),
    #[n(6)]
    CheckoutDiff {
        #[n(0)]
        patch: String,
        #[n(1)]
        truncated: bool,
    },
    #[n(7)]
    Identified,
    #[n(8)]
    SessionInfo {
        #[n(0)]
        session: SessionRecord<I>,
        #[n(1)]
        controls: Controls,
    },
    #[n(9)]
    Projects {
        #[n(0)]
        projects: Vec<ProjectRecord<P>>,
    },
    #[n(10)]
    ProjectCheckouts(#[n(0)] CheckoutCatalog),
    #[n(11)]
    ProjectGitStatus(#[n(0)] ProjectGitStatus),

    #[n(12)]
    Catalog {
        #[n(0)]
        sessions: Vec<SessionRecord<I>>,
        #[n(1)]
        counts: SidebarCounts,
        #[n(2)]
        machine_name: String,
    },
    #[n(13)]
    Transcript {
        #[n(0)]
        revision: u64,
        #[n(1)]
        page: Transcript,
    },
    #[n(14)]
    TranscriptDelta(#[n(0)] TranscriptDelta),
    #[n(15)]
    Current,
    #[n(16)]
    Submitted,
    #[n(17)]
    Archived,
    #[n(18)]
    SidebarUpdated,
    #[n(19)]
    StopRequested,
    #[n(20)]
    ChatStarted {
        #[n(0)]
        session: SessionRecord<I>,
    },
    #[n(21)]
    VoicePartSaved,
    #[n(22)]
    VoicePartMissing,
    #[n(23)]
    DictationAvailable(#[n(0)] bool),
    #[n(24)]
    Dictated {
        #[n(0)]
        text: String,
    },
    #[n(25)]
    ApprovalRequired(#[n(0)] String),
    #[n(26)]
    Rejected(#[n(0)] Rejection),
    #[n(27)]
    ComposerDraft(#[n(0)] DraftEdit),
    #[n(28)]
    Skills(#[n(0)] Vec<SkillChoice>),
}

pub fn submission_id() -> Result<[u8; 16], Error> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| Error::Entropy)?;
    Ok(id)
}

pub fn submission_key(id: [u8; 16]) -> String {
    let hex = format!("{:032x}", u128::from_be_bytes(id));
    format!(
        "mobile-{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    )
}

/// Keep two phones' nonces distinct without publishing their device IDs in history.
/// Drafts and their promoted chats share the same positive app session ID.
pub fn submission_scope(device: DeviceId, session: i64) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(device.as_bytes());
    hash.update(&session.unsigned_abs().to_le_bytes());
    format!(":{}", hash.finalize().to_hex())
}

type ConnectionSlot = tokio::sync::Mutex<Option<Connection>>;

pub struct Client {
    endpoint: iroh::Endpoint,
    machine: DeviceId,
    reads: conditional::Cache,
    initial: ConnectionSlot,
    connection: ConnectionSlot,
    ordinary_request: tokio::sync::Mutex<()>,
    transcript_connection: ConnectionSlot,
    alert_connection: ConnectionSlot,
    target: EndpointAddr,
    retired: CancellationToken,
}

#[derive(Clone, Copy)]
pub struct Ipv4Subnet {
    network: u32,
    mask: u32,
}

impl Ipv4Subnet {
    pub fn new(address: Ipv4Addr, prefix: u8) -> Option<Self> {
        if !(1..=32).contains(&prefix) {
            return None;
        }
        let mask = u32::MAX << (32 - prefix);
        Some(Self {
            network: u32::from(address) & mask,
            mask,
        })
    }

    fn contains(self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & self.mask == self.network
    }
}

fn on_network(ip: Ipv4Addr, network: Option<&[Ipv4Subnet]>) -> bool {
    network.is_none_or(|subnets| subnets.iter().any(|subnet| subnet.contains(ip)))
}

impl Client {
    pub async fn connect(identity: DeviceKey, peer: &Peer) -> Result<Self, Error> {
        Self::connect_routes(identity, std::slice::from_ref(peer), &[], None).await
    }

    /// Dial only the supplied route, authenticating the paired device key.
    pub async fn connect_direct(identity: DeviceKey, peer: &Peer) -> Result<Self, Error> {
        let address = peer.address();
        let target = EndpointAddr::new(peer.id()).with_ip_addr(address.into());
        let endpoint =
            bind_endpoint(identity, SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0), None).await?;
        Self::connect_target(endpoint, target).await
    }

    async fn connect_target(endpoint: iroh::Endpoint, target: EndpointAddr) -> Result<Self, Error> {
        let connection = wire::connect(&endpoint, &target).await?;
        Ok(Self {
            endpoint,
            machine: connection.remote_id(),
            reads: conditional::Cache::default(),
            initial: ConnectionSlot::new(Some(connection)),
            connection: ConnectionSlot::default(),
            ordinary_request: tokio::sync::Mutex::new(()),
            transcript_connection: ConnectionSlot::default(),
            alert_connection: ConnectionSlot::default(),
            target,
            retired: CancellationToken::new(),
        })
    }

    /// Race eligible LAN addresses before broadcasting.
    pub async fn connect_routes(
        identity: DeviceKey,
        routes: &[Peer],
        disabled: &[Ipv4Addr],
        network: Option<&[Ipv4Subnet]>,
    ) -> Result<Self, Error> {
        let machine = routes.first().ok_or(Error::InvalidAddress)?.id();
        if routes.iter().any(|peer| peer.id() != machine) {
            return Err(Error::InvalidAddress);
        }
        let eligible = routes.iter().filter(|peer| {
            let ip = *peer.address().ip();
            !disabled.contains(&ip) && on_network(ip, network)
        });
        let mut dials = tokio::task::JoinSet::new();
        for peer in eligible {
            let peer = peer.clone();
            let identity = identity.clone();
            dials.spawn(async move { Self::connect_direct(identity, &peer).await });
        }
        let mut failure = Error::Connection;
        while let Some(dial) = dials.join_next().await {
            match dial {
                Ok(Ok(client)) => return Ok(client),
                Ok(Err(error @ Error::Incompatible(_))) => return Err(error),
                Ok(Err(error)) => failure = error,
                Err(error) => failure = Error::Runtime(error.to_string()),
            }
        }
        if routes
            .iter()
            .any(|peer| peer.address().port() == SESSION_PORT)
        {
            Self::discover(identity, machine, disabled, network).await
        } else {
            Err(failure)
        }
    }

    pub async fn discover(
        identity: DeviceKey,
        machine: DeviceId,
        disabled: &[Ipv4Addr],
        network: Option<&[Ipv4Subnet]>,
    ) -> Result<Self, Error> {
        if network.is_some_and(<[Ipv4Subnet]>::is_empty) {
            return Err(Error::Connection);
        }
        let address = discover_address(
            machine,
            SocketAddrV4::new(Ipv4Addr::BROADCAST, DISCOVERY_PORT),
            disabled,
            network,
        )
        .await?;
        Self::connect_direct(identity, &Peer::new(machine, address)?).await
    }

    pub fn lan_address(&self) -> Option<SocketAddrV4> {
        self.target.ip_addrs().find_map(|address| match address {
            std::net::SocketAddr::V4(address) => Some(*address),
            std::net::SocketAddr::V6(_) => None,
        })
    }

    pub fn relay_url(&self) -> Option<&RelayUrl> {
        self.target.relay_urls().next()
    }

    pub fn retire(&self) {
        self.retired.cancel();
    }

    pub fn machine(&self) -> DeviceId {
        self.machine
    }

    pub fn submission_scope(&self, session: i64) -> String {
        submission_scope(self.endpoint.id(), session)
    }

    async fn reconnect(&self) -> Result<Connection, Error> {
        wire::connect(&self.endpoint, &self.target).await
    }

    async fn request_stream(
        &self,
        lane: Option<&ConnectionSlot>,
    ) -> Result<(SendStream, RecvStream), Error> {
        let Some(lane) = lane else {
            return self
                .reconnect()
                .await?
                .open_bi()
                .await
                .map_err(|_| Error::Connection);
        };
        // The first request reuses the handshake, even if the phone only watches alerts.
        let previous = {
            let mut current = lane.lock().await;
            if current.is_none() {
                *current = self.initial.lock().await.take();
            }
            current.clone()
        };
        if let Some(connection) = &previous
            && let Ok(stream) = connection.open_bi().await
        {
            return Ok(stream);
        }
        // The peer releases idle connections. Replace the closed connection
        // before writing any request bytes, sharing one reconnect across callers.
        let mut current = lane.lock().await;
        if current.as_ref().map(Connection::stable_id)
            == previous.as_ref().map(Connection::stable_id)
        {
            *current = Some(self.reconnect().await?);
        }
        let connection = current.clone().ok_or(Error::Connection)?;
        drop(current);
        connection.open_bi().await.map_err(|_| Error::Connection)
    }

    async fn exchange(
        &self,
        (mut send, mut receive): (SendStream, RecvStream),
        bytes: &[u8],
        started: &AtomicBool,
        read: Option<conditional::Read>,
    ) -> Result<RemoteResponse, Error> {
        if self.retired.is_cancelled() {
            return Err(Error::Connection);
        }
        started.store(true, Ordering::Release);
        send.write_all(bytes).await.map_err(|_| Error::Connection)?;
        send.finish().map_err(|_| Error::Connection)?;
        let response = receive
            .read_to_end(MAX_RESPONSE_BYTES)
            .await
            .map_err(|_| Error::Connection)?;
        let reply = match read {
            Some(read) => self.reads.decode(self.machine(), read, response)?,
            None => wire::decode_remote(self.machine(), &response)?,
        };
        match reply {
            RemoteResponse::Rejected(Rejection::Unsupported) => {
                Err(Error::Incompatible(Update::ServerForFeature))
            }
            _ => Ok(reply),
        }
    }

    // Count only stream data. Keepalives and acknowledgements can arrive
    // even when a history response has stalled.
    fn history_frames(&self) -> u64 {
        self.transcript_connection
            .try_lock()
            .ok()
            .and_then(|lane| lane.as_ref().map(|c| c.stats().frame_rx.stream))
            .unwrap_or_default()
    }

    async fn latest_history(
        &self,
        first: impl Future<Output = Result<RemoteResponse, Error>>,
        bytes: &[u8],
        started: &AtomicBool,
    ) -> Result<RemoteResponse, Error> {
        tokio::pin!(first);
        let stalled_at = loop {
            let before = self.history_frames();
            if let Ok(result) = timeout(HISTORY_STALL, &mut first).await {
                return result;
            }
            if self.history_frames() == before {
                break before;
            }
        };

        // A half-open connection can accept a write and then go silent.
        // Race one fresh read against it within the original request deadline.
        let retry = async {
            let connection = self.reconnect().await?;
            let streams = connection.open_bi().await.map_err(|_| Error::Connection)?;
            let response = self.exchange(streams, bytes, started, None).await?;
            if let Ok(mut lane) = self.transcript_connection.try_lock() {
                *lane = Some(connection);
            }
            Ok(response)
        };
        tokio::pin!(retry);
        tokio::select! {
            result = &mut first => match result {
                Err(Error::Connection | Error::Timeout) => retry.await,
                other => other,
            },
            result = &mut retry => match result {
                // If the handshake timed out and the original read is still
                // silent, let the caller try another route to the desktop.
                Err(Error::Timeout) if self.history_frames() == stalled_at => Err(Error::Timeout),
                Err(Error::Connection | Error::Timeout) => first.await,
                other => other,
            },
        }
    }

    pub async fn request(&self, request: RemoteRequest) -> Result<RemoteResponse, Error> {
        self.request_tracked(request, &AtomicBool::new(false)).await
    }

    /// Marks the point after which the desktop might receive request bytes.
    pub async fn request_tracked(
        &self,
        mut request: RemoteRequest,
        started: &AtomicBool,
    ) -> Result<RemoteResponse, Error> {
        if self.retired.is_cancelled() {
            return Err(Error::Connection);
        }
        let read = self.reads.prepare(&mut request);
        // The desktop handles streams in order. Long reads get their own connections.
        // Stop and overlapping requests bypass a busy or locally cancelled send.
        let (lane, _ordinary) = match request {
            RemoteRequest::Transcript { .. } => (Some(&self.transcript_connection), None),
            RemoteRequest::Alerts(_) => (Some(&self.alert_connection), None),
            RemoteRequest::Stop { .. } => (None, None),
            _ => match self.ordinary_request.try_lock() {
                Ok(guard) => (Some(&self.connection), Some(guard)),
                Err(_) => (None, None),
            },
        };
        let deadline = request.handler_timeout() + IO_TIMEOUT;
        timeout(deadline, async {
            let bytes = wire::encode_remote(self.machine(), &request)?;
            let first = async {
                let streams = self.request_stream(lane).await?;
                self.exchange(streams, &bytes, started, read).await
            };
            match request {
                RemoteRequest::Transcript { query, .. } if query.before().is_none() => {
                    self.retired
                        .run_until_cancelled(self.latest_history(first, &bytes, started))
                        .await
                }
                RemoteRequest::Alerts(_) => self.retired.run_until_cancelled(first).await,
                _ => return first.await,
            }
            .unwrap_or(Err(Error::Connection))
        })
        .await
        .map_err(|_| Error::Timeout)?
    }
}

// A reply supplies only a route hint. QUIC still authenticates the saved public key.
const DISCOVERY_PORT: u16 = 7435;
const DISCOVERY_TAG: &[u8; 8] = b"FCASTv1?";

async fn discover_address(
    id: DeviceId,
    destination: SocketAddrV4,
    disabled: &[Ipv4Addr],
    network: Option<&[Ipv4Subnet]>,
) -> Result<SocketAddrV4, Error> {
    let socket = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await?;
    socket.set_broadcast(true)?;
    let mut query = [0u8; 48];
    query[..8].copy_from_slice(DISCOVERY_TAG);
    query[8..40].copy_from_slice(id.as_bytes());
    getrandom::fill(&mut query[40..]).map_err(|_| Error::Entropy)?;
    socket.send_to(&query, destination).await?;
    timeout(IO_TIMEOUT, async {
        let mut packet = [0; 49];
        loop {
            let (len, from) = socket.recv_from(&mut packet).await?;
            if let SocketAddr::V4(from) = from
                && from.port() == destination.port()
                && is_lan((*from.ip()).into())
                && !disabled.contains(from.ip())
                && on_network(*from.ip(), network)
                && packet[..len] == query
            {
                return Ok(SocketAddrV4::new(*from.ip(), SESSION_PORT));
            }
        }
    })
    .await
    .map_err(|_| Error::Timeout)?
}

async fn answer_discovery(socket: tokio::net::UdpSocket, id: DeviceId) {
    let mut packet = [0; 49];
    while let Ok((len, from)) = socket.recv_from(&mut packet).await {
        if len == 48
            && is_lan(from.ip())
            && packet.starts_with(DISCOVERY_TAG)
            && &packet[8..40] == id.as_bytes()
        {
            let _ = socket.send_to(&packet[..len], from).await;
        }
    }
}

async fn serve_discovery(address: SocketAddrV4, id: DeviceId) {
    loop {
        if let Ok(socket) = tokio::net::UdpSocket::bind(address).await {
            answer_discovery(socket, id).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

pub async fn serve<F, Reply, Authorize>(
    identity: DeviceKey,
    address: SocketAddrV4,
    ready: impl FnOnce(SocketAddrV4),
    authorize: Authorize,
    notify: impl Fn(DeviceId, Update) + Clone + Send + 'static,
    handle: F,
) -> Result<(), Error>
where
    F: Fn(DeviceId, Request) -> Reply + Clone + Send + 'static,
    Reply: Future<Output = Response> + Send,
    Authorize: Fn(DeviceId) -> bool + Clone + Send + 'static,
{
    if !address.ip().is_unspecified() && !is_lan((*address.ip()).into()) {
        return Err(Error::InvalidAddress);
    }
    let id = identity.public();
    let endpoint = bind_endpoint(identity, address, Some(ALPN)).await?;
    let bound = endpoint
        .bound_sockets()
        .into_iter()
        .find_map(|socket| match socket {
            SocketAddr::V4(socket) if socket.ip() == address.ip() => Some(socket),
            _ => None,
        })
        .ok_or(Error::InvalidAddress)?;
    let _discovery = (bound.port() == SESSION_PORT).then(|| {
        let address = SocketAddrV4::new(*bound.ip(), DISCOVERY_PORT);
        tokio_util::task::AbortOnDropHandle::new(tokio::spawn(serve_discovery(address, id)))
    });
    ready(bound);
    serve_endpoint(&endpoint, None, authorize, notify, handle).await
}

async fn serve_endpoint<F, Reply, Authorize>(
    endpoint: &iroh::Endpoint,
    relay: Option<&RelayUrl>,
    authorize: Authorize,
    notify: impl Fn(DeviceId, Update) + Clone + Send + 'static,
    handle: F,
) -> Result<(), Error>
where
    F: Fn(DeviceId, Request) -> Reply + Clone + Send + 'static,
    Reply: Future<Output = Response> + Send,
    Authorize: Fn(DeviceId) -> bool + Clone + Send + 'static,
{
    let limit = Arc::new(Semaphore::new(16));
    let mut connections = tokio::task::JoinSet::new();
    loop {
        let incoming = tokio::select! {
            incoming = endpoint.accept() => incoming.ok_or(Error::Connection)?,
            _ = connections.join_next(), if !connections.is_empty() => continue,
        };
        let allowed = match incoming.remote_addr() {
            IncomingAddr::Ip(SocketAddr::V4(address)) => {
                relay.is_none() && is_lan((*address.ip()).into())
            }
            // This ID comes from the relay. The authenticated key is checked after TLS.
            IncomingAddr::Relay { url, endpoint_id } => {
                relay == Some(&url) && authorize(endpoint_id)
            }
            _ => false,
        };
        if !allowed {
            incoming.ignore();
            continue;
        }
        if !incoming.remote_addr_validated() {
            let _ = incoming.retry();
            continue;
        }
        let Ok(permit) = limit.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let handle = handle.clone();
        let authorize = authorize.clone();
        let notify = notify.clone();
        connections.spawn(async move {
            let _permit = permit;
            if let Ok(Ok(connection)) = timeout(IO_TIMEOUT, incoming).await {
                serve_connection(connection, authorize, notify, handle).await;
            }
        });
    }
}

/// One endpoint per device and relay. The same endpoint can dial and accept sessions.
#[derive(Clone)]
pub struct RelaySession {
    transport: Arc<RelayTransport>,
    url: RelayUrl,
}

struct RelayTransport {
    endpoint: iroh::Endpoint,
    runtime: tokio::runtime::Handle,
}

impl RelayTransport {
    fn start_close(&self) -> tokio::task::JoinHandle<()> {
        let endpoint = self.endpoint.clone();
        self.runtime.spawn(async move { endpoint.close().await })
    }
}

impl Drop for RelayTransport {
    fn drop(&mut self) {
        if !self.endpoint.is_closed() {
            // Let the endpoint finish closing even if the caller was cancelled.
            drop(self.start_close());
        }
    }
}

impl RelaySession {
    pub async fn bind(identity: DeviceKey, url: RelayUrl, listen: bool) -> Result<Self, Error> {
        let endpoint =
            bind_session_endpoint(identity, None, listen.then_some(ALPN), Some(url.clone()))
                .await?;
        let transport = Arc::new(RelayTransport {
            endpoint,
            runtime: tokio::runtime::Handle::current(),
        });
        Ok(Self { transport, url })
    }

    pub async fn connect(&self, machine: DeviceId) -> Result<Client, Error> {
        let target = EndpointAddr::new(machine).with_relay_url(self.url.clone());
        Client::connect_target(self.transport.endpoint.clone(), target).await
    }

    /// Check the authenticated offer using the candidate relay as the only route.
    pub async fn verify_offer(&self, machine: DeviceId) -> Result<(), Error> {
        let client = self.connect(machine).await?;
        match client.request(RemoteRequest::RelayOffer).await? {
            RemoteResponse::RelayOffer(Some(url))
                if parse_relay_url(&url)?.as_ref() == Some(&self.url) =>
            {
                Ok(())
            }
            _ => Err(Error::Denied),
        }
    }

    pub async fn serve<F, Reply, Authorize>(
        &self,
        authorize: Authorize,
        notify: impl Fn(DeviceId, Update) + Clone + Send + 'static,
        handle: F,
    ) -> Result<(), Error>
    where
        F: Fn(DeviceId, Request) -> Reply + Clone + Send + 'static,
        Reply: Future<Output = Response> + Send,
        Authorize: Fn(DeviceId) -> bool + Clone + Send + 'static,
    {
        serve_endpoint(
            &self.transport.endpoint,
            Some(&self.url),
            authorize,
            notify,
            handle,
        )
        .await
    }

    pub async fn close(&self) {
        // A dropped JoinHandle leaves the close task running.
        let _ = self.transport.start_close().await;
    }
}

pub fn parse_relay_url(input: &str) -> Result<Option<RelayUrl>, Error> {
    if input.trim().is_empty() {
        return Ok(None);
    }
    let mut url = input
        .trim()
        .parse::<url::Url>()
        .map_err(|_| Error::InvalidRelayUrl)?;
    let local_test_relay = cfg!(any(test, feature = "test-support"))
        && url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1");
    if (url.scheme() != "https" && !local_test_relay)
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(Error::InvalidRelayUrl);
    }
    if !url.path().ends_with('/') {
        url.set_path(&format!("{}/", url.path()));
    }
    Ok(Some(RelayUrl::from(url)))
}

/// Prefer a quick LAN connection without making a relay wait for the full
/// discovery timeout. Only race connection setup, never a request.
pub async fn with_relay_fallback(
    direct: impl Future<Output = Result<Client, Error>>,
    relay: impl Future<Output = Result<Option<Client>, Error>>,
) -> Result<Client, Error> {
    // UniFFI can poll this future outside a Tokio runtime.
    let head_start = crate::run(async {
        tokio::time::sleep(Duration::from_millis(350)).await;
        Ok(())
    });
    tokio::pin!(direct, relay);
    tokio::select! {
        biased;
        result = &mut direct => match result {
            Ok(client) => Ok(client),
            Err(error @ Error::Incompatible(_)) => Err(error),
            Err(error) => relay.await?.ok_or(error),
        },
        result = async {
            let _ = head_start.await;
            (&mut relay).await
        } => match result {
            Ok(Some(client)) => Ok(client),
            Ok(None) => direct.await,
            Err(error @ Error::Incompatible(_)) => Err(error),
            Err(error) => match direct.await {
                Err(incompatible @ Error::Incompatible(_)) => Err(incompatible),
                other => other.or(Err(error)),
            },
        },
    }
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;

async fn serve_connection<F, Reply, Authorize>(
    connection: Connection,
    authorize: Authorize,
    notify: impl Fn(DeviceId, Update) + Clone + Send + 'static,
    handle: F,
) where
    F: Fn(DeviceId, Request) -> Reply + Clone + Send + 'static,
    Reply: Future<Output = Response> + Send,
    Authorize: Fn(DeviceId) -> bool + Clone + Send + 'static,
{
    let device = connection.remote_id();
    if !authorize(device) {
        connection.close(1u32.into(), b"");
        return;
    }
    connection.set_max_concurrent_bi_streams(2u32.into());
    let mut voice = tokio::task::JoinSet::new();
    let mut reported = false;
    loop {
        let accepted = tokio::select! {
            accepted = timeout(Duration::from_secs(60), connection.accept_bi()) => accepted,
            _ = voice.join_next(), if !voice.is_empty() => continue,
        };
        let Ok(Ok((send, mut receive))) = accepted else {
            break;
        };
        if !authorize(device) {
            break;
        }
        let Ok(Ok(bytes)) = timeout(
            IO_TIMEOUT,
            receive.read_to_end(MAX_ATTACHMENTS_REQUEST_BYTES),
        )
        .await
        else {
            continue;
        };
        if !authorize(device) {
            break;
        }
        if connection.alpn() == LEGACY_ALPN {
            // Merely opening a connection (route discovery, cancellation)
            // must not prompt either user. Require an authenticated request.
            if !reported && !bytes.is_empty() {
                notify(device, Update::Client);
                reported = true;
            }
            send_frame(send, wire::LEGACY_REJECTION.to_vec()).await;
            continue;
        }
        let request = match wire::decode_request(&bytes) {
            Ok(request) => request,
            Err(reason) => {
                if !reported && reason == Rejection::Unsupported {
                    notify(device, Update::ServerForFeature);
                    reported = true;
                }
                send_response(send, Response::Rejected(reason)).await;
                continue;
            }
        };
        // A voice response can take much longer than a transcript page. Keep
        // following the chat while one clip transcribes on this connection.
        if request.transcribes() {
            if voice.is_empty() {
                let authorize = authorize.clone();
                let handle = handle.clone();
                voice.spawn(async move {
                    let response = timeout(DICTATION_TIMEOUT, handle(device, request))
                        .await
                        .unwrap_or_else(|_| {
                            Response::Rejected("Could not transcribe the recording in time.".into())
                        });
                    if authorize(device) {
                        send_response(send, response).await;
                    }
                });
            } else {
                send_response(
                    send,
                    Response::Rejected("Another voice message is still processing.".into()),
                )
                .await;
            }
            continue;
        }
        let previous = request.requested_revision();
        let timed_out = if matches!(request, Request::Submit { .. }) {
            Rejection::DeliveryUnknown
        } else {
            Rejection::TimedOut
        };
        // A cancelled watch must not hold the next one behind its full timeout.
        // Keep processing submissions even if the caller goes away.
        let response = tokio::select! {
            _ = send.stopped(), if matches!(request, Request::Alerts(_)) => continue,
            result = timeout(request.handler_timeout(), handle(device, request)) => {
                result.unwrap_or(Response::Rejected(timed_out))
            }
        };
        if !authorize(device) {
            break;
        }
        send_frame(send, conditional::encode(&response, previous)).await;
    }
    connection.close(0u32.into(), b"");
}

// Both peers compute these cache tags, including across Rust versions and
// CPU architectures. Transcript revisions themselves stay opaque to readers.
fn fingerprint(hash: blake3::Hash) -> [u8; 8] {
    *hash.as_bytes().first_chunk().expect("BLAKE3 has 32 bytes")
}

async fn send_response(send: iroh::endpoint::SendStream, response: Response) {
    send_frame(send, encode_response(&response)).await;
}

async fn send_frame(mut send: iroh::endpoint::SendStream, bytes: Vec<u8>) {
    if matches!(
        timeout(IO_TIMEOUT, send.write_all(&bytes)).await,
        Ok(Ok(()))
    ) {
        let _ = send.finish();
    }
}
