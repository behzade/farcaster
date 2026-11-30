use std::{
    collections::{HashMap, VecDeque},
    fs,
    io::{self, Write},
    net::SocketAddrV4,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use farcaster_conversation::{ConversationState, TranscriptKind};
use farcaster_pairing::{
    DeviceId, Error, Peer,
    sessions::{
        self as link, CATALOG_PAGE_SIZE, Delivery, MAX_PROMPT_BYTES, Request, Response, Session,
        TRANSCRIPT_PAGE_SIZE, Transcript,
    },
};
use gpui::{Context, Task};
use netdev::interface::types::InterfaceType;

use crate::{
    app::{FarcasterApp, persistence, project::trust},
    projects::StartupTrust,
    protocol::{PromptImage, PromptMode},
    runtime::{HarnessAccessMode, RuntimeCommand, RuntimeSnapshot, TaskSettings},
    sessions::SessionSummary,
    storage::{SessionRepository as _, TranscriptSession, TranscriptStamp},
};

type Reply = async_channel::Sender<Response>;
type Envelope = (DeviceId, Request, Reply);
type SavedDisplay = Arc<Mutex<Option<(TranscriptStamp, Arc<ConversationState>)>>>;

enum Attachment {
    Image(PromptImage),
    File(link::FileUpload),
}

#[derive(Default)]
pub(super) struct MobileSessions {
    listener: Option<Task<()>>,
    dispatcher: Option<Task<()>>,
    saved_display: SavedDisplay,
    pending: HashMap<String, (Reply, Option<Session>)>,
    recent: VecDeque<String>,
}

impl FarcasterApp {
    pub(super) fn restore_mobile_sessions(&mut self, cx: &mut Context<Self>) {
        if !saved_peers().is_empty() {
            self.start_mobile_sessions(cx);
        }
    }

    pub(in crate::app) fn start_mobile_sessions(&mut self, cx: &mut Context<Self>) {
        if self.mobile_sessions.listener.is_some() {
            return;
        }
        let (requests, incoming) = async_channel::bounded::<Envelope>(32);
        self.mobile_sessions.dispatcher = Some(cx.spawn(async move |weak, cx| {
            while let Ok((device, request, reply)) = incoming.recv().await {
                if !directory().is_ok_and(|directory| paired(&directory, device)) {
                    let _ = reply.try_send(reject("This device is no longer paired."));
                    continue;
                }
                let Ok(work) =
                    weak.update(cx, |app, _| app.prepare_mobile_request(device, request))
                else {
                    break;
                };
                cx.background_executor()
                    .spawn(async move {
                        let _ = reply.send(work.finish().await).await;
                    })
                    .detach();
            }
        }));
        self.mobile_sessions.listener = Some(cx.spawn(async move |weak, cx| {
            let result = farcaster_pairing::run(serve(requests)).await;
            if let Err(error) = result {
                zlog::warn!("Farcaster device connection: {error}");
            }
            let _ = weak.update(cx, |app, _| {
                app.mobile_sessions.listener = None;
                app.mobile_sessions.dispatcher = None;
            });
        }));
    }

    fn prepare_mobile_request(&mut self, device: DeviceId, request: Request) -> Work {
        match request {
            Request::Catalog { query, offset } => {
                if query.len() > 1024 {
                    return Work::Ready(reject("Search is too long."));
                }
                let query = query.to_lowercase();
                let mut matches = self
                    .sessions
                    .all
                    .roots()
                    .filter(|session| session.app_session_id > 0 && !session.archived)
                    .filter(|session| {
                        query.split_whitespace().all(|word| {
                            session.search.contains(word)
                                || session.title.to_lowercase().contains(word)
                                || session
                                    .project
                                    .to_string_lossy()
                                    .to_lowercase()
                                    .contains(word)
                        })
                    })
                    .skip(offset)
                    .take(CATALOG_PAGE_SIZE + 1)
                    .map(session_summary)
                    .collect::<Vec<_>>();
                let more = matches.len() > CATALOG_PAGE_SIZE;
                matches.truncate(CATALOG_PAGE_SIZE);
                Work::Ready(Response::Catalog {
                    sessions: matches,
                    more,
                })
            }
            Request::Transcript {
                session,
                before,
                revision,
            } => {
                let Some(session) = self.mobile_session(session).cloned() else {
                    return Work::Ready(reject("This session is no longer available."));
                };
                let (reply, snapshots) = async_channel::bounded(1);
                let _ = self.runtime.send(RuntimeCommand::InspectSession {
                    session: Box::new(session.clone()),
                    reply,
                });
                Work::Transcript {
                    session: Box::new(session),
                    saved_display: self.mobile_sessions.saved_display.clone(),
                    snapshots,
                    before,
                    revision,
                }
            }
            Request::Prompt {
                session,
                id,
                mode,
                text,
            } => self.prepare_mobile_submission(session, id, mode, text, false, None),
            Request::StartChat { from, id, text } => {
                self.prepare_mobile_submission(from, id, Delivery::Queue, text, true, None)
            }
            Request::ImagePrompt {
                session,
                id,
                mode,
                text,
                new_chat,
                image,
            } => {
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
                let image = PromptImage::new(image.into_data(), "image/jpeg".into());
                self.prepare_mobile_submission(
                    session,
                    id,
                    mode,
                    text,
                    new_chat,
                    Some(Attachment::Image(image)),
                )
            }
            Request::FilePrompt {
                session,
                id,
                mode,
                text,
                new_chat,
                file,
            } => self.prepare_mobile_submission(
                session,
                id,
                mode,
                text,
                new_chat,
                Some(Attachment::File(file)),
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

    fn mobile_session(&self, id: i64) -> Option<&SessionSummary> {
        self.sessions
            .all
            .by_app_id(id)
            .filter(|session| id > 0 && !session.archived && self.sessions.all.is_root_row(session))
    }

    fn prepare_mobile_submission(
        &mut self,
        id: i64,
        nonce: [u8; 16],
        mode: Delivery,
        text: String,
        new_chat: bool,
        attachment: Option<Attachment>,
    ) -> Work {
        if (text.trim().is_empty() && attachment.is_none()) || text.len() > MAX_PROMPT_BYTES {
            return Work::Ready(reject("Enter a message of up to 32 KB."));
        }
        let Some(session) = self.mobile_session(id).cloned() else {
            return Work::Ready(reject("This session is no longer available."));
        };
        if !matches!(
            trust::startup_trust(&session.project),
            Ok(StartupTrust::Ready)
        ) || !matches!(
            crate::agents::project_trust(session.harness, &session.project),
            Ok(StartupTrust::Ready)
        ) {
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
        let (text, images) = match attachment {
            None => (text, Vec::new()),
            Some(Attachment::Image(image)) => (text, vec![image]),
            Some(Attachment::File(file)) => {
                let Some(bytes) = file.bytes() else {
                    return Work::Ready(reject("The phone sent an invalid file."));
                };
                let Ok(text) =
                    super::composer::pastes::append_uploaded_file(&text, file.name(), &bytes)
                else {
                    return Work::Ready(reject("Could not save the file on the paired device."));
                };
                (text, Vec::new())
            }
        };
        let (reply, receipt) = async_channel::bounded(1);
        let (command, started) = if new_chat {
            let draft = super::session::draft_store::new(
                session.project.clone(),
                Some(session.harness),
                None,
            );
            let Ok(app_id) = self
                .sessions
                .writer
                .save_draft_before_handoff(draft.clone())
            else {
                return Work::Ready(reject("The paired device could not save the new chat."));
            };
            let mut started = session_summary(&session);
            started.id = app_id.get();
            started.title = crate::sessions::provisional_session_title(&text)
                .unwrap_or_else(|| "New chat".into());
            started.preview = text.chars().take(160).collect();
            started.running = true;
            self.sessions.drafts.insert(0, draft.clone());
            self.adopt_draft_identity(draft.id.clone(), app_id);
            (
                RuntimeCommand::StartTask {
                    submission_id: submission_id.clone(),
                    id: draft.id,
                    settings: TaskSettings {
                        project: session.project,
                        harness: Some(session.harness),
                        model: None,
                        effort: None,
                        access_mode: HarnessAccessMode::Auto,
                    },
                    message: text,
                    images,
                },
                Some(started),
            )
        } else {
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
        self.mobile_sessions.recent.push_back(submission_id);
        if self.mobile_sessions.recent.len() > 2048 {
            self.mobile_sessions.recent.pop_front();
        }
        Work::Prompt(receipt)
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

async fn serve(requests: async_channel::Sender<Envelope>) -> Result<(), Error> {
    let directory = directory()?;
    let identity = farcaster_pairing::load_or_create_identity(&directory.join("device.key"))?;
    let address = SocketAddrV4::new(std::net::Ipv4Addr::UNSPECIFIED, link::SESSION_PORT);
    link::serve(
        identity,
        address,
        |_| {},
        move |device| paired(&directory, device),
        move |device, request| {
            let requests = requests.clone();
            async move {
                let (reply, result) = async_channel::bounded(1);
                if requests.send((device, request, reply)).await.is_err() {
                    return reject("The desktop session window closed.");
                }
                result
                    .recv()
                    .await
                    .unwrap_or_else(|_| reject("The desktop did not finish the request."))
            }
        },
    )
    .await
}

fn paired(directory: &Path, device: DeviceId) -> bool {
    fs::symlink_metadata(directory.join(format!("peer-{device}")))
        .is_ok_and(|metadata| metadata.is_file())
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
    netdev::get_interfaces()
        .into_iter()
        .filter(|interface| interface.is_up() && !interface.is_loopback())
        .flat_map(|interface| {
            let preferred = matches!(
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
        .min_by_key(|(preferred, ip)| (!*preferred, ip.is_link_local()))
        .map(|(_, ip)| SocketAddrV4::new(ip, port))
        .ok_or(Error::InvalidAddress)
}

pub(in crate::app) fn save_peer(directory: &Path, peer: &Peer) -> io::Result<()> {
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
    let Ok(entries) = fs::read_dir(base.join("pairing")) else {
        return Vec::new();
    };
    let mut peers = entries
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
    peers
}

pub(in crate::app) fn forget_peer(device: DeviceId) -> io::Result<()> {
    let target = directory()?.join(format!("peer-{device}"));
    match fs::remove_file(target) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn session_summary(session: &SessionSummary) -> Session {
    Session {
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
    }
}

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

enum Work {
    Ready(Response),
    Transcript {
        session: Box<SessionSummary>,
        saved_display: SavedDisplay,
        snapshots: async_channel::Receiver<Option<Arc<RuntimeSnapshot>>>,
        before: Option<usize>,
        revision: Option<u64>,
    },
    Prompt(async_channel::Receiver<Response>),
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
            Self::Ready(response) => response,
            Self::Prompt(receipt) => receipt.recv().await.unwrap_or_else(|_| {
                reject("Delivery is unknown. Check the transcript before sending again.")
            }),
            Self::VoicePart {
                device,
                id,
                index,
                pcm,
            } => {
                match directory().and_then(|base| {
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
                before,
                revision,
            } => {
                let resident = snapshots.recv().await.ok().flatten();
                match transcript(
                    &session,
                    &saved_display,
                    resident.as_deref(),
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
        first: start,
        total,
        rows: prefix
            .into_iter()
            .flat_map(|saved| saved.items.iter_range(prefix_range.clone()))
            .chain(conversation.items.iter_range(live_range))
            .cloned()
            .collect(),
        running: resident.map_or(session.is_running, |snapshot| snapshot.conversation.running),
        steering: queue.steering.clone(),
        queued: queue.follow_up.clone(),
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
    page.into_response(revision)
        .map_err(|error| error.to_string())
}

fn saved_transcript(
    cache: &SavedDisplay,
    locator: TranscriptSession<'_>,
) -> Result<Arc<ConversationState>, String> {
    let repository = persistence::shared()?;
    let Some(stamp) = repository.transcript_stamp(locator)? else {
        return Ok(Arc::default());
    };
    if let Ok(cache) = cache.lock()
        && let Some((cached, conversation)) = cache.as_ref()
        && *cached == stamp
    {
        return Ok(conversation.clone());
    }
    let Some(page) = repository.load_transcript_display(locator, true)? else {
        return Ok(Arc::default());
    };
    let conversation = Arc::new(page.content);
    if let Ok(mut cache) = cache.lock() {
        *cache = Some((page.stamp, conversation.clone()));
    }
    Ok(conversation)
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
