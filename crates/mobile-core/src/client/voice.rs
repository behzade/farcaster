use std::io::{Read, Seek, SeekFrom};

use super::*;
use minicbor::bytes::ByteArray;

#[derive(Clone, Encode, Decode)]
struct SavedVoice {
    #[cbor(n(0), with = "minicbor::bytes")]
    id: [u8; 16],
    #[n(1)]
    steer: bool,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct VoiceCapture {
    pub path: String,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Record))]
pub struct StagedVoice {
    pub key: String,
    pub moved_attachment: bool,
}

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum VoicePart {
    Recording,
    Uploaded,
}

#[cfg_attr(feature = "bindings", uniffi::export)]
impl MobileClient {
    pub async fn has_unqueued_voice(
        &self,
        machine: String,
        session: i64,
    ) -> Result<bool, MobileError> {
        self.with_send_target(&machine, session, |owner, target| {
            Ok(self.unqueued_voice(owner, session, target)?.is_some())
        })
        .await
    }

    pub async fn begin_voice(
        &self,
        machine: String,
        session: i64,
        steer: bool,
    ) -> Result<VoiceCapture, MobileError> {
        self.with_send_target(&machine, session, |owner, target| {
            if self.unqueued_voice(owner, session, target)?.is_some() {
                return Err(MobileError::message(
                    "Send or discard the saved recording first.",
                ));
            }
            let folder = self.voice_session_directory(owner, target);
            let id = sessions::submission_id()?;
            let path = capture_directory(&folder, id);
            let capture = begin(&path, id, steer)?;
            if let Err(error) = storage::write(&folder.join("current.cbor"), &ByteArray::from(id)) {
                let _ = clear(&path);
                return Err(error.into());
            }
            Ok(capture)
        })
        .await
    }

    pub async fn discard_voice(&self, machine: String, session: i64) -> Result<(), MobileError> {
        self.with_send_target(&machine, session, |owner, target| {
            if let Some((source, voice)) = self.unqueued_voice(owner, session, target)? {
                clear(&capture_directory(
                    &self.voice_session_directory(owner, source),
                    voice.id,
                ))?;
            }
            Ok(())
        })
        .await
    }

    pub async fn project_voice_saved(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<bool, MobileError> {
        let _guard = self.launch.lock().await;
        let project = features::project_id(project)?;
        let folder = self.project_path(&machine, project, "recording")?;
        Ok(folder.join("recording.cbor").is_file())
    }

    pub async fn begin_project_voice(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<VoiceCapture, MobileError> {
        let _guard = self.launch.lock().await;
        let project = features::project_id(project)?;
        begin(
            &self.project_path(&machine, project, "recording")?,
            sessions::submission_id()?,
            false,
        )
    }

    pub async fn upload_voice_part(
        &self,
        machine: String,
        session: i64,
        index: u64,
    ) -> Result<VoicePart, MobileError> {
        let session = self.voice_session_directory(self.machine_id(&machine)?, session);
        let Some((folder, _)) = current_capture(&session)? else {
            return Err(MobileError::message("No voice recording is saved."));
        };
        self.upload_captured_voice(&machine, &folder, index).await
    }

    pub async fn upload_project_voice_part(
        &self,
        machine: String,
        draft_machine: String,
        project: Vec<u8>,
        index: u64,
    ) -> Result<VoicePart, MobileError> {
        let folder =
            self.project_path(&draft_machine, features::project_id(project)?, "recording")?;
        self.upload_captured_voice(&machine, &folder, index).await
    }

    pub async fn discard_project_voice(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<(), MobileError> {
        let _guard = self.launch.lock().await;
        self.clear_project_voice(&machine, features::project_id(project)?)
    }

    pub async fn dictate_project(
        &self,
        machine: String,
        draft_machine: String,
        project: Vec<u8>,
        draft: Draft,
    ) -> Result<Option<Draft>, MobileError> {
        let buffer = features::project_id(&project)?;
        let path = self.project_path(&draft_machine, buffer, "recording")?;
        let metadata = path.join("recording.cbor");
        let (recording, original, mut pcm) = {
            let _guard = self.launch.lock().await;
            let Some(saved) = storage::read::<SavedVoice>(&metadata)? else {
                return Ok(None);
            };
            (
                saved,
                self.project_draft(draft_machine.clone(), project.clone())?,
                fs::File::open(path.join("capture.pcm"))?,
            )
        };
        let length = pcm.metadata()?.len() & !1;
        let client = self.connected(&machine).await?;
        let transcript = if self.hex_ready(&client).await? {
            Some(
                self.transcribe_pcm(client, recording.id, &mut pcm, length)
                    .await?,
            )
        } else {
            None
        };
        let _guard = self.launch.lock().await;
        if !storage::read::<SavedVoice>(&metadata)?.is_some_and(|saved| saved.id == recording.id)
            || self.project_draft(draft_machine.clone(), project.clone())? != original
        {
            return Ok(None);
        }
        let next = if let Some(transcript) = transcript {
            let next = insert_dictation(draft, &transcript);
            self.save_project_draft(draft_machine, project, next.clone())?;
            Some(next)
        } else {
            if self.read_project_upload(&draft_machine, buffer)?.is_some() {
                return Err(MobileError::message(
                    "Remove the current attachment before attaching the saved recording.",
                ));
            }
            self.change_project_attachment(
                draft_machine,
                project,
                AttachmentChange::Replace {
                    name: "Voice message.wav".into(),
                    data: recording_wav(&mut pcm, length)?,
                    image: false,
                },
            )?;
            None
        };
        clear(&path)?;
        Ok(next)
    }

    pub async fn stage_voice(
        &self,
        machine: String,
        session: i64,
    ) -> Result<StagedVoice, MobileError> {
        self.with_send_target(&machine, session, |owner, target| {
            let Some((source, voice)) = self.unqueued_voice(owner, session, target)? else {
                return Err(MobileError::message("No voice recording is saved."));
            };
            let SavedVoice { id, steer } = voice;
            let key = sessions::submission_key(id);
            let pending_path = self.next_pending_path(owner, target, &key)?;
            let mut pending = PendingSend {
                id,
                text: String::new(),
                steer,
                attachment: None,
                composer_attachment: None,
                voice_source: Some(source),
                state: PendingState::Queued,
            };
            self.with_draft(&machine, target, |drafts| {
                let attachment = drafts.current_upload();
                pending.composer_attachment = attachment.clone();
                fs::create_dir_all(pending_path.parent().ok_or_else(state_error)?)?;
                let move_path = self.voice_attachment_move_path(owner, target);
                if attachment.is_some() {
                    let file = pending_path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .ok_or_else(state_error)?;
                    // Record the handoff before publishing the entry. Recovery can
                    // check the entry to see whether it owns the selected upload.
                    storage::write(&move_path, file)?;
                }
                storage::write(&pending_path, &pending)?;
                if let Some(attachment) = &attachment
                    && let Err(error) =
                        finish_voice_attachment_move(drafts, &move_path, Some(attachment))
                {
                    log::warn!("Could not finish moving the voice attachment: {error}");
                }
                Ok(StagedVoice {
                    key,
                    moved_attachment: pending.composer_attachment.is_some(),
                })
            })
        })
        .await
    }
}

impl MobileClient {
    pub(super) fn voice_attachment_move_path(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.pending_folder(owner, session).join("voice-attachment")
    }

    pub(super) fn recover_voice_attachment_move(
        &self,
        owner: DeviceId,
        session: i64,
        drafts: &mut Drafts,
    ) -> Result<(), MobileError> {
        let move_path = self.voice_attachment_move_path(owner, session);
        let Some(file) = storage::read::<String>(&move_path)? else {
            return Ok(());
        };
        let pending = self
            .pending_paths(owner, session)?
            .into_iter()
            .find(|path| path.file_name().and_then(|name| name.to_str()) == Some(file.as_str()))
            .map_or(Ok(None), |path| read_pending(&path));
        let pending = match pending {
            Ok(pending) => pending,
            // Preserve any draft copy when the outbox cannot prove it owns
            // the upload. The unreadable entry remains available to dismiss.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof
                ) =>
            {
                None
            }
            Err(error) => return Err(error.into()),
        };
        finish_voice_attachment_move(
            drafts,
            &move_path,
            pending
                .as_ref()
                .and_then(|pending| pending.composer_attachment.as_ref()),
        )
    }

    async fn transcribe_pcm(
        &self,
        client: Arc<Client>,
        id: [u8; 16],
        pcm: &mut fs::File,
        length: u64,
    ) -> Result<String, MobileError> {
        let _turn = self.transcription_turn(client.machine()).await?;
        crate::recordings::transcribe_parts_with(
            id,
            length,
            |index| crate::recordings::read_pcm_at(pcm, index * sessions::VOICE_PART_BYTES as u64),
            |request| {
                let client = client.clone();
                async move { self.rpc(client, request).await.map_err(MobileError::from) }
            },
        )
        .await
    }

    async fn upload_captured_voice(
        &self,
        machine: &str,
        folder: &Path,
        index: u64,
    ) -> Result<VoicePart, MobileError> {
        let capture = storage::read::<SavedVoice>(&folder.join("recording.cbor"))?
            .ok_or_else(|| MobileError::message("No voice recording is saved."))?;
        let mut pcm = fs::File::open(folder.join("capture.pcm"))?;
        let part_bytes = sessions::VOICE_PART_BYTES as u64;
        let end = index
            .checked_add(1)
            .and_then(|count| count.checked_mul(part_bytes))
            .ok_or_else(|| MobileError::message("Invalid voice part."))?;
        if pcm.metadata()?.len() < end {
            return Ok(VoicePart::Recording);
        }
        pcm.seek(SeekFrom::Start(end - part_bytes))?;
        let mut bytes = vec![0; sessions::VOICE_PART_BYTES];
        pcm.read_exact(&mut bytes)?;
        let client = self.connected(machine).await?;
        match self
            .rpc(client, Request::voice_part(capture.id, index, &bytes)?)
            .await?
        {
            Response::VoicePartSaved => Ok(VoicePart::Uploaded),
            other => Err(MobileError::from_response(other)),
        }
    }

    pub(super) fn finish_voice_delivery(
        &self,
        machine: &str,
        session: i64,
        id: [u8; 16],
    ) -> Result<(), MobileError> {
        let owner = self.machine_id(machine)?;
        let folder = self.voice_session_directory(owner, session);
        clear(&capture_directory(&folder, id))
    }

    pub(super) async fn transcribe_pending_voice(
        &self,
        client: Arc<Client>,
        machine: &str,
        session: i64,
        pending: &mut PendingSend,
    ) -> Result<(), MobileError> {
        let owner = self.machine_id(machine)?;
        let folder = self.voice_session_directory(owner, session);
        let path = capture_directory(&folder, pending.id);
        // Keep this handle while waiting for the desktop. Dismissal can unlink
        // the file without interrupting the next recording.
        let mut pcm = fs::File::open(path.join("capture.pcm"))?;
        let length = pcm.metadata()?.len() & !1;
        if !self.hex_ready(&client).await? {
            return attach_voice(pending, &recording_wav(&mut pcm, length)?);
        }
        let transcript = self
            .transcribe_pcm(client, pending.id, &mut pcm, length)
            .await?;
        set_transcript(pending, transcript)
    }

    async fn hex_ready(&self, client: &Arc<Client>) -> Result<bool, MobileError> {
        match self.rpc(client.clone(), Request::CheckDictation).await? {
            Response::DictationAvailable(available) => Ok(available),
            other => Err(MobileError::from_response(other)),
        }
    }

    async fn transcription_turn(
        &self,
        owner: DeviceId,
    ) -> Result<tokio::sync::OwnedMutexGuard<()>, MobileError> {
        let turn = self
            .transcriptions
            .lock()
            .map_err(|_| state_error())?
            .entry(owner)
            .or_default()
            .clone();
        Ok(turn.lock_owned().await)
    }

    pub(super) fn clear_project_voice(
        &self,
        machine: &str,
        project: sessions::ProjectId,
    ) -> Result<(), MobileError> {
        clear(&self.project_path(machine, project, "recording")?)
    }

    fn unqueued_voice(
        &self,
        owner: DeviceId,
        session: i64,
        target: i64,
    ) -> Result<Option<(i64, SavedVoice)>, MobileError> {
        if let Some(voice) = self.unqueued_voice_in(owner, session)? {
            return Ok(Some((session, voice)));
        }
        if target != session
            && let Some(voice) = self.unqueued_voice_in(owner, target)?
        {
            return Ok(Some((target, voice)));
        }
        let mut current = target;
        for _ in 0..2 {
            let Some(previous) = storage::read(&self.promoted_voice_path(owner, current))? else {
                break;
            };
            if previous == current || previous == session {
                break;
            }
            if let Some(voice) = self.unqueued_voice_in(owner, previous)? {
                return Ok(Some((previous, voice)));
            }
            current = previous;
        }
        Ok(None)
    }

    fn unqueued_voice_in(
        &self,
        owner: DeviceId,
        session: i64,
    ) -> Result<Option<SavedVoice>, MobileError> {
        let folder = self.voice_session_directory(owner, session);
        if let Some((path, recording)) = current_capture(&folder)?
            && path.join("capture.pcm").is_file()
            && !self.voice_is_queued(owner, session, recording.id)?
        {
            return Ok(Some(recording));
        }
        Ok(None)
    }

    fn voice_is_queued(
        &self,
        owner: DeviceId,
        source: i64,
        id: [u8; 16],
    ) -> Result<bool, MobileError> {
        let key = sessions::submission_key(id);
        if self.pending_by_key(owner, source, &key)?.is_some() {
            return Ok(true);
        }
        // A restored desktop draft can move the queue item while its audio stays here.
        let promoted = self.promoted_session(owner, source)?;
        Ok(source < 0
            && self
                .pending_by_key(
                    owner,
                    promoted.unwrap_or_else(|| source.saturating_abs()),
                    &key,
                )?
                .is_some_and(|(_, pending)| pending.voice_source == Some(source)))
    }

    pub(super) fn voice_session_directory(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("recordings")
            .join(owner.to_string())
            .join(session.to_string())
    }
}

fn capture_directory(folder: &Path, id: [u8; 16]) -> PathBuf {
    folder.join("captures").join(sessions::submission_key(id))
}

fn current_capture(folder: &Path) -> Result<Option<(PathBuf, SavedVoice)>, MobileError> {
    let Some(id) = storage::read::<ByteArray<16>>(&folder.join("current.cbor"))? else {
        return Ok(None);
    };
    let path = capture_directory(folder, *id);
    Ok(storage::read::<SavedVoice>(&path.join("recording.cbor"))?
        .filter(|recording| recording.id == *id)
        .map(|recording| (path, recording)))
}

fn insert_dictation(draft: Draft, text: &str) -> Draft {
    let mut composer = ComposerSnapshot::from(draft);
    let cursor = composer.selection.start + text.len();
    composer.text.replace_range(composer.selection, text);
    ComposerSnapshot::new(composer.text, cursor, cursor..cursor).into()
}

fn check_wave_size(length: u64) -> Result<(), MobileError> {
    if length > (sessions::MAX_FILE_BYTES - sessions::PCM_WAV_HEADER_BYTES) as u64 {
        return Err(MobileError::message(
            "The recording exceeds the 4 MB attachment limit. It is still saved for retry when Hex is available.",
        ));
    }
    if length == 0 || !length.is_multiple_of(2) {
        return Err(MobileError::message(
            "The saved voice recording is incomplete.",
        ));
    }
    Ok(())
}

fn finish_voice_attachment_move(
    drafts: &mut Drafts,
    move_path: &Path,
    attachment: Option<&Upload>,
) -> Result<(), MobileError> {
    if let Some(attachment) = attachment {
        if drafts.current_upload().as_ref() == Some(attachment) {
            drafts.set_upload(None);
        }
        futures_lite::future::block_on(drafts.flush()).map_err(MobileError::message)?;
    }
    Ok(fs::remove_file(move_path)?)
}

fn recording_wav(source: &mut fs::File, length: u64) -> Result<Vec<u8>, MobileError> {
    check_wave_size(length)?;
    let mut pcm = vec![0; length as usize];
    source.read_exact(&mut pcm)?;
    Ok(sessions::pcm_wav(&pcm))
}

fn attach_voice(pending: &mut PendingSend, wav: &[u8]) -> Result<(), MobileError> {
    let file = sessions::FileUpload::new("Voice message.wav", wav)
        .ok_or_else(|| MobileError::message("The recording exceeds the 4 MB attachment limit."))?;
    pending.attachment = Some(Upload::File(file));
    Ok(())
}

fn set_transcript(pending: &mut PendingSend, transcript: String) -> Result<(), MobileError> {
    if transcript.len() > sessions::MAX_PROMPT_BYTES {
        pending.attachment = Some(Upload::File(
            sessions::FileUpload::new("Voice transcript.txt", transcript.as_bytes())
                .ok_or_else(|| MobileError::message("Voice transcript exceeds 4 MB."))?,
        ));
    } else {
        pending.text = transcript;
    }
    Ok(())
}

fn begin(path: &Path, id: [u8; 16], steer: bool) -> Result<VoiceCapture, MobileError> {
    let metadata = path.join("recording.cbor");
    if metadata.is_file() {
        return Err(MobileError::message(
            "Send or discard the saved recording first.",
        ));
    }
    fs::create_dir_all(path)?;
    let capture = path.join("capture.pcm");
    fs::File::create(&capture)?;
    storage::write(&metadata, &SavedVoice { id, steer })?;
    Ok(VoiceCapture {
        path: capture.to_string_lossy().into_owned(),
    })
}

pub(super) fn clear(folder: &Path) -> Result<(), MobileError> {
    match fs::remove_dir_all(folder) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}
