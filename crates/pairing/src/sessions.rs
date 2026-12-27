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

use base64::{Engine as _, engine::general_purpose::STANDARD};
pub use farcaster_agent_protocol::{QuestionRequest, QuestionResponse};
use farcaster_conversation::RunStatus;
use iroh::{
    EndpointAddr,
    endpoint::{Connection, IncomingAddr, RecvStream, SendStream},
};
use serde::{Deserialize, Serialize};
use tokio::{sync::Semaphore, time::timeout};
use tokio_util::sync::CancellationToken;

use crate::{
    DeviceId, DeviceKey, Error, IO_TIMEOUT, Peer, RelayUrl, bind_endpoint, bind_session_endpoint,
    is_lan,
};

mod transcript;
pub use farcaster_conversation::display::{
    ATTACHED_IMAGE_LABEL, ActivityTool, ActivityToolStatus, Row, RowKind,
};
pub use transcript::{Transcript, TranscriptCache};

pub const PAIRING_PORT: u16 = 7433;
pub const SESSION_PORT: u16 = 7434;
pub const CATALOG_PAGE_SIZE: usize = 100;
pub const TRANSCRIPT_PAGE_SIZE: usize = 80;
pub const MAX_PROMPT_BYTES: usize = 32 * 1024;
const MAX_REQUEST_BYTES: usize = 256 * 1024;
pub const MAX_IMAGE_BYTES: usize = 768 * 1024;
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
const MAX_IMAGE_DATA_BYTES: usize = MAX_IMAGE_BYTES.div_ceil(3) * 4;
const MAX_FILE_DATA_BYTES: usize = MAX_FILE_BYTES.div_ceil(3) * 4;
pub const MAX_AUDIO_BYTES: usize = 32 * 16_000 * 2;
pub const VOICE_PART_BYTES: usize = 30 * 16_000 * 2;
pub const PCM_WAV_HEADER_BYTES: usize = 44;
pub const PCM_BYTES_PER_MILLISECOND: usize = 32;
const MAX_AUDIO_DATA_BYTES: usize = MAX_AUDIO_BYTES.div_ceil(3) * 4;
const MAX_WIRE_REQUEST_BYTES: usize = MAX_FILE_DATA_BYTES + MAX_REQUEST_BYTES;
const MAX_ATTACHMENTS_REQUEST_BYTES: usize = MAX_FILE_DATA_BYTES * 2 + MAX_REQUEST_BYTES;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub(super) const ALPN: &[u8] = b"farcaster/sessions/2";
const HISTORY_STALL: Duration = Duration::from_secs(2);
pub const DESKTOP_REQUEST_TIMEOUT: &str = "The desktop did not finish the request in time.";
const HANDLER_TIMEOUT: Duration = Duration::from_secs(20);
const DICTATION_TIMEOUT: Duration = Duration::from_secs(45);

/// A session in a machine's database, including its negative draft IDs.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct MachineSessionId {
    #[serde(rename = "peer")]
    pub machine: DeviceId,
    #[serde(rename = "session")]
    pub local: i64,
}

impl MachineSessionId {
    pub fn new(machine: DeviceId, local: i64) -> Self {
        Self { machine, local }
    }

    pub fn with_local(self, local: i64) -> Self {
        Self { local, ..self }
    }
}

// Numbers on the wire belong exclusively to the authenticated serving machine.
// Client callers use the qualified types in both directions.
pub type Request = SessionRequest<i64, ProjectId>;
pub type RemoteRequest = SessionRequest<MachineSessionId, MachineProjectId>;
pub type Response = SessionResponse<i64, ProjectId>;
pub type RemoteResponse = SessionResponse<MachineSessionId, MachineProjectId>;
pub type Session = SessionRecord<i64>;
pub type RemoteSession = SessionRecord<MachineSessionId>;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProjectId(pub [u8; 16]);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub struct MachineProjectId {
    pub machine: DeviceId,
    pub local: ProjectId,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ProjectRecord<P> {
    pub id: P,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locations: Option<ProjectLocations>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_ms: Option<u64>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ProjectLocations {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_ids: Vec<ProjectId>,
    pub uid: ProjectId,
    pub new_directory: bool,
    pub mode_revision: i64,
    pub directories: Vec<(ProjectId, String)>,
}

pub type Project = ProjectRecord<ProjectId>;
pub type RemoteProject = ProjectRecord<MachineProjectId>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckoutCatalog {
    pub machine_name: String,
    pub projects: Vec<ProjectCheckouts>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectCheckouts {
    pub uid: ProjectId,
    pub name: String,
    pub default_path: String,
    pub paths: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProjectGitStatus {
    pub observed_at: u64,
    pub checkouts: Vec<CheckoutGitStatus>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckoutGitStatus {
    pub path: String,
    pub branch: Option<String>,
    pub comparison: Option<CheckoutComparison>,
    pub tracks_upstream: bool,
    pub dirty: bool,
    pub operation_in_progress: bool,
    pub checked_at: Option<u64>,
    pub fetch_failed: bool,
    pub worktree_of: Option<String>,
    #[serde(default)]
    pub linked_worktree: bool,
    pub managed_worktree: bool,
    pub unavailable: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CheckoutComparison {
    pub reference: String,
    pub commit: String,
    pub ahead: u64,
    pub behind: u64,
}

pub const CHECKOUT_PAGE_SIZE: usize = 80;

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum CheckoutQuery {
    Files { offset: usize },
    Diff { key: [u8; 32] },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct CheckoutFile {
    pub key: [u8; 32],
    pub path: String,
    pub status: String,
}

#[derive(Serialize, Deserialize)]
pub struct CheckoutPage {
    pub branch: String,
    pub file_count: usize,
    pub files: Vec<CheckoutFile>,
    pub offset: usize,
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessChoice {
    pub backend: String,
    pub profile: Option<String>,
    pub label: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub enum ChatSetup {
    Harnesses,
    SetMode {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_project: Option<ProjectId>,
        new_directory: bool,
        revision: i64,
    },
    Launch {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_project: Option<ProjectId>,
        mode_revision: i64,
        new_directory: bool,
        key: [u8; 16],
        directory: Option<ProjectId>,
        backend: String,
        profile: Option<String>,
        provider: String,
        model: String,
        effort: Option<String>,
    },
    Models {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        directory: Option<ProjectId>,
        backend: String,
        profile: Option<String>,
        refresh: bool,
    },
    Create {
        backend: String,
        profile: Option<String>,
        provider: String,
        model: String,
        effort: Option<String>,
    },
}

#[derive(Serialize, Deserialize)]
pub struct AlertWatch {
    pub revision: Option<u64>,
    #[serde(default)]
    wait_secs: u16,
}

impl AlertWatch {
    const MAX_SECS: u16 = 120;

    // Older phones omit the wait and expect a reply after 15 seconds.
    // Older desktops ignore the field and still answer on that schedule.
    pub fn wait(&self) -> Duration {
        Duration::from_secs(self.wait_secs.clamp(15, Self::MAX_SECS).into())
    }
}

#[derive(Serialize, Deserialize)]
pub enum SessionRequest<I, P> {
    RelayOffer,
    Alerts(AlertWatch),
    Identify {
        name: String,
    },
    NewDraft {
        from: Option<I>,
    },
    Projects,
    ProjectCheckouts,
    ProjectGitStatus {
        project: ProjectId,
    },
    SetupChat {
        project: P,
        setup: ChatSetup,
    },
    NewProjectDraft {
        project: P,
    },
    Checkout {
        session: I,
        query: CheckoutQuery,
    },
    SessionInfo {
        session: I,
    },
    Archive {
        session: I,
    },
    Restore {
        session: I,
    },
    SetPinned {
        session: I,
        pinned: bool,
    },
    MoveSession {
        session: I,
        target: I,
        after: bool,
        grouped: bool,
    },
    SetControls {
        session: I,
        provider: String,
        model: String,
        effort: Option<String>,
    },
    Catalog {
        query: String,
        offset: usize,
        /// Older clients cannot distinguish archived chats from active ones.
        #[serde(default)]
        sidebar: bool,
    },
    Transcript {
        session: I,
        before: Option<usize>,
        revision: Option<u64>,
    },
    AnswerQuestions {
        session: I,
        response: QuestionResponse,
    },
    Stop {
        session: I,
    },
    Prompt {
        session: I,
        id: [u8; 16],
        mode: Delivery,
        text: String,
    },
    StartChat {
        from: I,
        id: [u8; 16],
        text: String,
    },
    ImagePrompt {
        session: I,
        id: [u8; 16],
        mode: Delivery,
        text: String,
        new_chat: bool,
        image: ImageAttachment,
    },
    FilePrompt {
        session: I,
        id: [u8; 16],
        mode: Delivery,
        text: String,
        new_chat: bool,
        file: FileUpload,
    },
    CheckAttachments,
    AttachmentsPrompt {
        session: I,
        id: [u8; 16],
        mode: Delivery,
        text: String,
        new_chat: bool,
        attachments: [Upload; 2],
    },
    SaveVoicePart {
        id: [u8; 16],
        index: u64,
        pcm: String,
    },
    TranscribeVoicePart {
        id: [u8; 16],
        index: u64,
    },
    Dictate {
        pcm: String,
    },
    ComposerDraft {
        session: I,
        change: Option<DraftEdit>,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct DraftEdit {
    pub revision: String,
    pub text: String,
}

impl<I, P> SessionRequest<I, P> {
    pub fn alerts(revision: Option<u64>) -> Self {
        Self::Alerts(AlertWatch {
            revision,
            wait_secs: AlertWatch::MAX_SECS,
        })
    }

    /// Drafts keep their previews. Convert to the wire representation only at send time.
    pub fn prompt(
        session: I,
        id: [u8; 16],
        mode: Delivery,
        text: String,
        new_chat: bool,
        uploads: [Option<Upload>; 2],
    ) -> Self {
        match uploads.map(|upload| upload.map(Upload::into_prompt)) {
            [Some(first), Some(second)] => Self::AttachmentsPrompt {
                session,
                id,
                mode,
                text,
                new_chat,
                attachments: [first, second],
            },
            [Some(Upload::Image(image)), None] | [None, Some(Upload::Image(image))] => {
                Self::ImagePrompt {
                    session,
                    id,
                    mode,
                    text,
                    new_chat,
                    image,
                }
            }
            [Some(Upload::File(file)), None] | [None, Some(Upload::File(file))] => {
                Self::FilePrompt {
                    session,
                    id,
                    mode,
                    text,
                    new_chat,
                    file,
                }
            }
            [None, None] if new_chat => Self::StartChat {
                from: session,
                id,
                text,
            },
            [None, None] => Self::Prompt {
                session,
                id,
                mode,
                text,
            },
        }
    }

    fn wire_limit(&self) -> usize {
        match self {
            Self::ImagePrompt { .. } => MAX_IMAGE_DATA_BYTES + MAX_REQUEST_BYTES,
            Self::FilePrompt { .. } => MAX_WIRE_REQUEST_BYTES,
            Self::AttachmentsPrompt { .. } => MAX_ATTACHMENTS_REQUEST_BYTES,
            Self::SaveVoicePart { .. } => VOICE_PART_BYTES.div_ceil(3) * 4 + 256,
            Self::Dictate { .. } => MAX_AUDIO_DATA_BYTES + 128,
            _ => MAX_REQUEST_BYTES,
        }
    }

    pub fn voice_part(id: [u8; 16], index: u64, audio: &[u8]) -> Result<Self, Error> {
        if audio.is_empty() || audio.len() > VOICE_PART_BYTES || !audio.len().is_multiple_of(2) {
            return Err(Error::Protocol);
        }
        Ok(Self::SaveVoicePart {
            id,
            index,
            pcm: STANDARD.encode(audio),
        })
    }

    fn transcribes(&self) -> bool {
        matches!(self, Self::TranscribeVoicePart { .. })
            || matches!(self, Self::Dictate { pcm } if !pcm.is_empty())
    }

    fn handler_timeout(&self) -> Duration {
        match self {
            Self::Alerts(watch) => watch.wait() + IO_TIMEOUT,
            _ if self.transcribes() => DICTATION_TIMEOUT,
            _ => HANDLER_TIMEOUT,
        }
    }

    /// Probe the paired host with the same request tag without sending any audio.
    pub fn dictation_probe() -> Self {
        Self::Dictate { pcm: String::new() }
    }

    pub fn dictation(audio: &[u8]) -> Result<Self, Error> {
        if audio.is_empty() || audio.len() > MAX_AUDIO_BYTES || !audio.len().is_multiple_of(2) {
            return Err(Error::Protocol);
        }
        Ok(Self::Dictate {
            pcm: STANDARD.encode(audio),
        })
    }
}

impl RemoteRequest {
    fn for_machine(self, machine: DeviceId) -> Result<Request, Error> {
        let local = |key: MachineSessionId| {
            if key.machine == machine {
                Ok(key.local)
            } else {
                Err(Error::Protocol)
            }
        };
        Ok(match self {
            Self::RelayOffer => Request::RelayOffer,
            Self::Alerts(watch) => Request::Alerts(watch),
            Self::Identify { name } => Request::Identify { name },
            Self::Catalog {
                query,
                offset,
                sidebar,
            } => Request::Catalog {
                query,
                offset,
                sidebar,
            },
            Self::NewDraft { from } => Request::NewDraft {
                from: from.map(local).transpose()?,
            },
            Self::Projects => Request::Projects,
            Self::ProjectCheckouts => Request::ProjectCheckouts,
            Self::ProjectGitStatus { project } => Request::ProjectGitStatus { project },
            Self::NewProjectDraft { project } if project.machine == machine => {
                Request::NewProjectDraft {
                    project: project.local,
                }
            }
            Self::SetupChat { project, setup } if project.machine == machine => {
                Request::SetupChat {
                    project: project.local,
                    setup,
                }
            }
            Self::SetupChat { .. } | Self::NewProjectDraft { .. } => return Err(Error::Protocol),
            Self::Checkout { session, query } => Request::Checkout {
                session: local(session)?,
                query,
            },
            Self::SessionInfo { session } => Request::SessionInfo {
                session: local(session)?,
            },
            Self::ComposerDraft { session, change } => Request::ComposerDraft {
                session: local(session)?,
                change,
            },
            Self::Archive { session } => Request::Archive {
                session: local(session)?,
            },
            Self::Restore { session } => Request::Restore {
                session: local(session)?,
            },
            Self::SetPinned { session, pinned } => Request::SetPinned {
                session: local(session)?,
                pinned,
            },
            Self::MoveSession {
                session,
                target,
                after,
                grouped,
            } => Request::MoveSession {
                session: local(session)?,
                target: local(target)?,
                after,
                grouped,
            },
            Self::SetControls {
                session,
                provider,
                model,
                effort,
            } => Request::SetControls {
                session: local(session)?,
                provider,
                model,
                effort,
            },
            Self::Transcript {
                session,
                before,
                revision,
            } => Request::Transcript {
                session: local(session)?,
                before,
                revision,
            },
            Self::AnswerQuestions { session, response } => Request::AnswerQuestions {
                session: local(session)?,
                response,
            },
            Self::Stop { session } => Request::Stop {
                session: local(session)?,
            },
            Self::Prompt {
                session,
                id,
                mode,
                text,
            } => Request::Prompt {
                session: local(session)?,
                id,
                mode,
                text,
            },
            Self::StartChat { from, id, text } => Request::StartChat {
                from: local(from)?,
                id,
                text,
            },
            Self::ImagePrompt {
                session,
                id,
                mode,
                text,
                new_chat,
                image,
            } => Request::ImagePrompt {
                session: local(session)?,
                id,
                mode,
                text,
                new_chat,
                image,
            },
            Self::FilePrompt {
                session,
                id,
                mode,
                text,
                new_chat,
                file,
            } => Request::FilePrompt {
                session: local(session)?,
                id,
                mode,
                text,
                new_chat,
                file,
            },
            Self::CheckAttachments => Request::CheckAttachments,
            Self::AttachmentsPrompt {
                session,
                id,
                mode,
                text,
                new_chat,
                attachments,
            } => Request::AttachmentsPrompt {
                session: local(session)?,
                id,
                mode,
                text,
                new_chat,
                attachments,
            },
            Self::SaveVoicePart { id, index, pcm } => Request::SaveVoicePart { id, index, pcm },
            Self::TranscribeVoicePart { id, index } => Request::TranscribeVoicePart { id, index },
            Self::Dictate { pcm } => Request::Dictate { pcm },
        })
    }
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Upload {
    Image(ImageAttachment),
    File(FileUpload),
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct FileUpload {
    name: Arc<str>,
    data: Arc<str>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    inline: bool,
}

impl FileUpload {
    pub fn new(name: &str, bytes: &[u8]) -> Option<Self> {
        (bytes.len() <= MAX_FILE_BYTES).then(|| Self {
            name: name.chars().take(128).collect::<String>().into(),
            data: STANDARD.encode(bytes).into(),
            inline: false,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn bytes(&self) -> Option<Vec<u8>> {
        if self.data.len() > MAX_FILE_DATA_BYTES {
            return None;
        }
        STANDARD
            .decode(self.data.as_bytes())
            .ok()
            .filter(|bytes| bytes.len() <= MAX_FILE_BYTES)
    }
}

/// Keep the original string representation for saved JPEGs. An explicit
/// inline choice travels with the upload through the draft and the outbox.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ImageAttachment {
    Jpeg(Arc<str>),
    Inline { jpeg: Arc<str> },
}

impl ImageAttachment {
    pub fn jpeg(bytes: &[u8]) -> Option<Self> {
        valid_jpeg(bytes).then(|| Self::Jpeg(STANDARD.encode(bytes).into()))
    }

    pub fn bytes(&self) -> Option<Vec<u8>> {
        let data = match self {
            Self::Jpeg(data) | Self::Inline { jpeg: data } => data,
        };
        if data.len() > MAX_IMAGE_DATA_BYTES {
            return None;
        }
        STANDARD
            .decode(data.as_bytes())
            .ok()
            .filter(|bytes| valid_jpeg(bytes))
    }
}

impl Upload {
    /// Keep a JPEG in the phone's draft for previews. Send references over the
    /// file channel so an older desktop cannot silently inline the picture.
    fn into_prompt(self) -> Self {
        match self {
            Self::Image(ImageAttachment::Jpeg(data)) => Self::File(FileUpload {
                name: "image.jpeg".into(),
                data,
                inline: false,
            }),
            other => other,
        }
    }

    pub fn inline(&self) -> bool {
        match self {
            Self::Image(image) => matches!(image, ImageAttachment::Inline { .. }),
            Self::File(file) => file.inline,
        }
    }

    pub fn can_inline(&self) -> bool {
        match self {
            Self::Image(_) => true,
            Self::File(file) => file
                .bytes()
                .is_some_and(|bytes| !bytes.contains(&0) && std::str::from_utf8(&bytes).is_ok()),
        }
    }

    pub fn toggle_inline(&mut self) -> bool {
        match self {
            Self::Image(image) => {
                *image = match image {
                    ImageAttachment::Jpeg(data) => ImageAttachment::Inline { jpeg: data.clone() },
                    ImageAttachment::Inline { jpeg } => ImageAttachment::Jpeg(jpeg.clone()),
                };
            }
            Self::File(_) if !self.can_inline() => return false,
            Self::File(file) => file.inline = !file.inline,
        }
        true
    }
}

fn valid_jpeg(bytes: &[u8]) -> bool {
    (4..=MAX_IMAGE_BYTES).contains(&bytes.len())
        && bytes.starts_with(&[0xff, 0xd8])
        && bytes.ends_with(&[0xff, 0xd9])
}

pub fn decode_dictation(pcm: &str) -> Option<Vec<u8>> {
    if pcm.len() > MAX_AUDIO_DATA_BYTES {
        return None;
    }
    STANDARD.decode(pcm).ok().filter(|audio| {
        !audio.is_empty() && audio.len() <= MAX_AUDIO_BYTES && audio.len().is_multiple_of(2)
    })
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

#[derive(Clone, Copy, Serialize, Deserialize)]
pub enum Delivery {
    Steer,
    Queue,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct SidebarItem {
    /// Ordinal in this machine's saved order, before splitting into sections.
    pub position: u32,
    pub pin: Option<u32>,
    pub working: Option<u32>,
    pub archived: bool,
    /// The desktop has submitted the draft but has no transcript ID yet.
    #[serde(default)]
    pub awaiting_session: bool,
    pub folder: Option<SidebarFolder>,
    pub project_position: Option<u32>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SidebarFolder {
    pub position: u32,
    pub name: String,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct SidebarCounts {
    pub pinned: u32,
    pub active: u32,
    pub working: u32,
    pub archived: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SessionRecord<I> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar: Option<SidebarItem>,
    #[serde(default)]
    pub draft: bool,
    pub id: I,
    pub title: String,
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_uid: Option<ProjectId>,
    pub backend: String,
    pub preview: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<RunStatus>,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_ms: Option<u64>,
}

impl Session {
    pub fn submission_target(&self) -> i64 {
        if self.draft {
            self.id
        } else {
            self.id.saturating_abs()
        }
    }

    fn on_machine(self, machine: DeviceId) -> RemoteSession {
        let Self {
            sidebar,
            id,
            draft,
            title,
            project,
            project_uid,
            backend,
            preview,
            status,
            running,
            updated_ms,
        } = self;
        RemoteSession {
            id: MachineSessionId::new(machine, id),
            sidebar,
            draft,
            title,
            project,
            project_uid,
            backend,
            preview,
            status,
            running,
            updated_ms,
        }
    }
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

    /// Legacy local drafts use the positive ID of their source chat.
    pub fn submission_target(&self) -> MachineSessionId {
        if self.draft {
            self.id
        } else {
            self.id.with_local(self.id.local.saturating_abs())
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Controls {
    pub models: Vec<ModelChoice>,
    pub selected: Option<(String, String)>,
    pub effort: Option<String>,
    #[serde(default)]
    pub can_stop: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub composer_drafts: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct ModelChoice {
    pub provider: String,
    pub id: String,
    pub name: String,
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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum AlertKind {
    Question,
    Input,
    Completed,
    Failed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SessionAlert<I> {
    pub id: u64,
    pub session: I,
    pub kind: AlertKind,
    pub title: String,
}

#[derive(Serialize, Deserialize)]
pub enum SessionResponse<I, P> {
    RelayOffer(Option<String>),
    Alerts {
        revision: u64,
        items: Vec<SessionAlert<I>>,
    },
    Harnesses {
        choices: Vec<HarnessChoice>,
        preferred: Option<usize>,
    },
    ChatModels(Controls),
    CheckoutFiles(CheckoutPage),
    CheckoutDiff {
        patch: String,
        truncated: bool,
    },
    Identified,
    SessionInfo {
        session: SessionRecord<I>,
        controls: Controls,
    },
    Projects {
        projects: Vec<ProjectRecord<P>>,
    },
    ProjectCheckouts(CheckoutCatalog),
    ProjectGitStatus(ProjectGitStatus),

    Catalog {
        sessions: Vec<SessionRecord<I>>,
        more: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counts: Option<SidebarCounts>,
        #[serde(default)]
        machine_name: String,
    },
    Transcript {
        revision: u64,
        page: Transcript,
    },
    Current,
    AttachmentsSupported,
    Submitted,
    Archived,
    SidebarUpdated,
    StopRequested,
    ChatStarted {
        session: SessionRecord<I>,
    },
    VoicePartSaved,
    VoicePartMissing,
    DictationReady,
    Dictated {
        text: String,
    },
    ApprovalRequired(String),
    Rejected(String),
    ComposerDraft(DraftEdit),
}

impl Response {
    fn on_machine(self, machine: DeviceId) -> RemoteResponse {
        match self {
            Self::RelayOffer(url) => RemoteResponse::RelayOffer(url),
            Self::Alerts { revision, items } => RemoteResponse::Alerts {
                revision,
                items: items
                    .into_iter()
                    .map(|item| SessionAlert {
                        session: MachineSessionId::new(machine, item.session),
                        id: item.id,
                        kind: item.kind,
                        title: item.title,
                    })
                    .collect(),
            },
            Self::Harnesses { choices, preferred } => {
                RemoteResponse::Harnesses { choices, preferred }
            }
            Self::ChatModels(controls) => RemoteResponse::ChatModels(controls),
            Self::SessionInfo { session, controls } => RemoteResponse::SessionInfo {
                session: session.on_machine(machine),
                controls,
            },
            Self::Projects { projects } => RemoteResponse::Projects {
                projects: projects
                    .into_iter()
                    .map(|project| ProjectRecord {
                        id: MachineProjectId {
                            machine,
                            local: project.id,
                        },
                        label: project.label,
                        locations: project.locations,
                        updated_ms: project.updated_ms,
                    })
                    .collect(),
            },
            Self::ProjectCheckouts(catalog) => RemoteResponse::ProjectCheckouts(catalog),
            Self::ProjectGitStatus(status) => RemoteResponse::ProjectGitStatus(status),
            Self::Catalog {
                sessions,
                more,
                counts,
                machine_name,
            } => RemoteResponse::Catalog {
                sessions: sessions
                    .into_iter()
                    .map(|s| s.on_machine(machine))
                    .collect(),
                more,
                counts,
                machine_name,
            },
            Self::ChatStarted { session } => RemoteResponse::ChatStarted {
                session: session.on_machine(machine),
            },
            Self::CheckoutFiles(page) => RemoteResponse::CheckoutFiles(page),
            Self::CheckoutDiff { patch, truncated } => {
                RemoteResponse::CheckoutDiff { patch, truncated }
            }
            Self::ComposerDraft(draft) => RemoteResponse::ComposerDraft(draft),
            Self::Identified => RemoteResponse::Identified,
            Self::Transcript { revision, page } => RemoteResponse::Transcript { revision, page },
            Self::Current => RemoteResponse::Current,
            Self::AttachmentsSupported => RemoteResponse::AttachmentsSupported,
            Self::Submitted => RemoteResponse::Submitted,
            Self::Archived => RemoteResponse::Archived,
            Self::SidebarUpdated => RemoteResponse::SidebarUpdated,
            Self::StopRequested => RemoteResponse::StopRequested,
            Self::VoicePartSaved => RemoteResponse::VoicePartSaved,
            Self::VoicePartMissing => RemoteResponse::VoicePartMissing,
            Self::DictationReady => RemoteResponse::DictationReady,
            Self::Dictated { text } => RemoteResponse::Dictated { text },
            Self::ApprovalRequired(e) => RemoteResponse::ApprovalRequired(e),
            Self::Rejected(e) => RemoteResponse::Rejected(e),
        }
    }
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

type ConnectionSlot = tokio::sync::Mutex<Option<Connection>>;

pub struct Client {
    endpoint: iroh::Endpoint,
    machine: DeviceId,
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
        let connection = timeout(IO_TIMEOUT, endpoint.connect(target.clone(), ALPN))
            .await
            .map_err(|_| Error::Connection)?
            .map_err(|_| Error::Connection)?;
        Ok(Self {
            endpoint,
            machine: connection.remote_id(),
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

    async fn reconnect(&self) -> Result<Connection, Error> {
        timeout(IO_TIMEOUT, self.endpoint.connect(self.target.clone(), ALPN))
            .await
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Connection)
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
        decode_response(&response).map(|r| r.on_machine(self.machine()))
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
            let response = self.exchange(streams, bytes, started).await?;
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
        request: RemoteRequest,
        started: &AtomicBool,
    ) -> Result<RemoteResponse, Error> {
        if self.retired.is_cancelled() {
            return Err(Error::Connection);
        }
        let request = request.for_machine(self.machine())?;
        // The desktop handles streams in order. Long reads get their own connections.
        // Stop and overlapping requests bypass a busy or locally cancelled send.
        let (lane, _ordinary) = match request {
            Request::Transcript { .. } => (Some(&self.transcript_connection), None),
            Request::Alerts(_) => (Some(&self.alert_connection), None),
            Request::Stop { .. } => (None, None),
            _ => match self.ordinary_request.try_lock() {
                Ok(guard) => (Some(&self.connection), Some(guard)),
                Err(_) => (None, None),
            },
        };
        let deadline = request.handler_timeout() + IO_TIMEOUT;
        timeout(deadline, async {
            let bytes = serde_json::to_vec(&request).map_err(|_| Error::Protocol)?;
            if bytes.len() > request.wire_limit() {
                return Err(Error::Protocol);
            }
            let first = async {
                let streams = self.request_stream(lane).await?;
                self.exchange(streams, &bytes, started).await
            };
            match request {
                Request::Transcript { before: None, .. } => {
                    self.retired
                        .run_until_cancelled(self.latest_history(first, &bytes, started))
                        .await
                }
                Request::Alerts(_) => self.retired.run_until_cancelled(first).await,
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
    serve_endpoint(&endpoint, None, authorize, handle).await
}

async fn serve_endpoint<F, Reply, Authorize>(
    endpoint: &iroh::Endpoint,
    relay: Option<&RelayUrl>,
    authorize: Authorize,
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
        connections.spawn(async move {
            let _permit = permit;
            if let Ok(Ok(connection)) = timeout(IO_TIMEOUT, incoming).await {
                serve_connection(connection, authorize, handle).await;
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
        handle: F,
    ) -> Result<(), Error>
    where
        F: Fn(DeviceId, Request) -> Reply + Clone + Send + 'static,
        Reply: Future<Output = Response> + Send,
        Authorize: Fn(DeviceId) -> bool + Clone + Send + 'static,
    {
        serve_endpoint(&self.transport.endpoint, Some(&self.url), authorize, handle).await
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
pub async fn with_relay_fallback<E>(
    direct: impl Future<Output = Result<Client, E>>,
    relay: impl Future<Output = Result<Option<Client>, E>>,
) -> Result<Client, E> {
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
            Err(error) => relay.await?.ok_or(error),
        },
        result = async {
            let _ = head_start.await;
            (&mut relay).await
        } => match result {
            Ok(Some(client)) => Ok(client),
            Ok(None) => direct.await,
            Err(error) => direct.await.or(Err(error)),
        },
    }
}

#[cfg(test)]
#[path = "sessions_tests.rs"]
mod tests;

async fn serve_connection<F, Reply, Authorize>(
    connection: Connection,
    authorize: Authorize,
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
        let request = match serde_json::from_slice::<Request>(&bytes) {
            Ok(request) if bytes.len() <= request.wire_limit() => request,
            _ => {
                send_response(send, Response::Rejected("Invalid request.".into())).await;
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
        let timed_out = match &request {
            Request::Prompt { .. }
            | Request::StartChat { .. }
            | Request::ImagePrompt { .. }
            | Request::FilePrompt { .. }
            | Request::AttachmentsPrompt { .. } => {
                "Delivery is unknown. Check the transcript before sending again."
            }
            _ => DESKTOP_REQUEST_TIMEOUT,
        };
        // A cancelled watch must not hold the next one behind its full timeout.
        // Keep processing submissions even if the caller goes away.
        let response = tokio::select! {
            _ = send.stopped(), if matches!(request, Request::Alerts(_)) => continue,
            result = timeout(request.handler_timeout(), handle(device, request)) => {
                result.unwrap_or_else(|_| Response::Rejected(timed_out.into()))
            }
        };
        if !authorize(device) {
            break;
        }
        send_response(send, response).await;
    }
    connection.close(0u32.into(), b"");
}

// A zero byte can't start JSON. Only compress large history and catalog pages,
// and enforce the same limit on both the received and expanded frames.
fn decode_response(bytes: &[u8]) -> Result<Response, Error> {
    let expanded;
    let json = if let Some(frame) = bytes.strip_prefix(&[0]) {
        expanded = miniz_oxide::inflate::decompress_to_vec_with_limit(frame, MAX_RESPONSE_BYTES)
            .map_err(|_| Error::Protocol)?;
        expanded.as_slice()
    } else {
        bytes
    };
    serde_json::from_slice(json).map_err(|_| Error::Protocol)
}

fn encode_response(response: &Response) -> Vec<u8> {
    let bytes = match serde_json::to_vec(response) {
        Ok(bytes) if bytes.len() <= MAX_RESPONSE_BYTES => bytes,
        _ => br#"{"Rejected":"The paired device could not return this data."}"#.to_vec(),
    };
    if bytes.len() >= 4096
        && matches!(
            response,
            Response::Transcript { .. } | Response::Catalog { .. }
        )
    {
        let mut frame = miniz_oxide::deflate::compress_to_vec(&bytes, 1);
        if frame.len() + 1 < bytes.len() {
            frame.insert(0, 0);
            return frame;
        }
    }
    bytes
}

async fn send_response(mut send: iroh::endpoint::SendStream, response: Response) {
    let bytes = encode_response(&response);
    if matches!(
        timeout(IO_TIMEOUT, send.write_all(&bytes)).await,
        Ok(Ok(()))
    ) {
        let _ = send.finish();
    }
}
