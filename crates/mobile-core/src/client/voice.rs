use std::io::{Read, Seek, SeekFrom};

use super::*;

#[derive(Clone, Deserialize, Serialize)]
struct SavedVoice {
    id: [u8; 16],
    steer: bool,
    transcript: Option<String>,
    #[serde(default)]
    local_transcript: Option<String>,
    #[serde(default)]
    preview_base: Option<Draft>,
}

#[derive(Deserialize)]
struct LegacyVoice {
    id: [u8; 16],
    #[serde(flatten)]
    session: MachineSessionId,
    #[serde(default)]
    parted: bool,
    #[serde(default)]
    audio_bytes: u64,
    mode: Delivery,
    text: Option<String>,
    delivery: LegacyDelivery,
}

enum UnqueuedVoice {
    Pcm(PathBuf, SavedVoice),
    Legacy(LegacyVoice),
}

#[derive(Deserialize, PartialEq)]
enum LegacyDelivery {
    Unsent,
    Sending,
    Sent,
    Unknown,
    Failed,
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
    Unsupported,
}

#[cfg_attr(feature = "bindings", uniffi::export)]
impl MobileClient {
    pub async fn has_unqueued_voice(
        &self,
        machine: String,
        session: i64,
    ) -> Result<bool, MobileError> {
        let owner = self.machine_id(&machine)?;
        let queue = self.send_queue(owner, session)?;
        let _state = queue.state.lock().await;
        Ok(self.unqueued_voice(owner, session)?.is_some())
    }

    pub async fn begin_voice(
        &self,
        machine: String,
        session: i64,
        steer: bool,
    ) -> Result<VoiceCapture, MobileError> {
        let owner = self.machine_id(&machine)?;
        let queue = self.send_queue(owner, session)?;
        let _state = queue.state.lock().await;
        let target = self.promoted_session(owner, session)?.unwrap_or(session);
        let target_queue = self.send_queue(owner, target)?;
        let _target = if Arc::ptr_eq(&queue, &target_queue) {
            None
        } else {
            Some(target_queue.state.lock().await)
        };
        if self.unqueued_voice(owner, session)?.is_some() {
            return Err(MobileError::message(
                "Send or discard the saved recording first.",
            ));
        }
        let folder = self.voice_session_directory(owner, target);
        let id = sessions::submission_id()?;
        let path = capture_directory(&folder, id);
        let capture = begin(&path, id, steer)?;
        if let Err(error) = drafts::write(&folder.join("current.json"), &id) {
            let _ = clear(&path);
            return Err(error.into());
        }
        Ok(capture)
    }

    pub async fn discard_voice(&self, machine: String, session: i64) -> Result<(), MobileError> {
        let owner = self.machine_id(&machine)?;
        let queue = self.send_queue(owner, session)?;
        let _state = queue.state.lock().await;
        let target = self.promoted_session(owner, session)?.unwrap_or(session);
        let target_queue = self.send_queue(owner, target)?;
        let _target = if Arc::ptr_eq(&queue, &target_queue) {
            None
        } else {
            Some(target_queue.state.lock().await)
        };
        let Some((source, voice)) = self.unqueued_voice(owner, session)? else {
            return Ok(());
        };
        let folder = self.voice_session_directory(owner, source);
        match voice {
            UnqueuedVoice::Pcm(path, _) => remove_capture(&folder, &path),
            UnqueuedVoice::Legacy(recording) => mark_legacy(&folder, recording.id),
        }
    }

    pub async fn project_voice_saved(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<bool, MobileError> {
        let _guard = self.launch.lock().await;
        let project = features::project_id(project)?;
        self.archive_applied_project_preview(&machine, project)?;
        let folder = self.project_path(&machine, project, "recording")?;
        Ok(folder.join("recording.json").is_file()
            || self.legacy_project_audio(&machine, project)?.is_some())
    }

    pub async fn begin_project_voice(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<VoiceCapture, MobileError> {
        let _guard = self.launch.lock().await;
        let project = features::project_id(project)?;
        self.archive_applied_project_preview(&machine, project)?;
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
        self.clear_active_project_voice(&machine, features::project_id(project)?)
    }

    pub async fn dictate_project(
        &self,
        machine: String,
        draft_machine: String,
        project: Vec<u8>,
        draft: Draft,
    ) -> Result<Option<Draft>, MobileError> {
        self.transcribe_project(machine, draft_machine, project, draft, false)
            .await
    }

    pub async fn correct_project_preview(
        &self,
        machine: String,
        draft_machine: String,
        project: Vec<u8>,
        draft: Draft,
    ) -> Result<Option<Draft>, MobileError> {
        self.transcribe_project(machine, draft_machine, project, draft, true)
            .await
    }

    pub async fn stage_voice(
        &self,
        machine: String,
        session: i64,
    ) -> Result<StagedVoice, MobileError> {
        let owner = self.machine_id(&machine)?;
        let queue = self.send_queue(owner, session)?;
        let _state = queue.state.lock().await;
        let target = self.promoted_session(owner, session)?.unwrap_or(session);
        let target_queue = self.send_queue(owner, target)?;
        let _target = if Arc::ptr_eq(&queue, &target_queue) {
            None
        } else {
            Some(target_queue.state.lock().await)
        };
        let Some((source, voice)) = self.unqueued_voice(owner, session)? else {
            return Err(MobileError::message("No voice recording is saved."));
        };
        let (id, steer, transcript, waiting_for_connection) = match voice {
            UnqueuedVoice::Pcm(_, saved) => (saved.id, saved.steer, saved.transcript, true),
            UnqueuedVoice::Legacy(recording) => (
                recording.id,
                matches!(recording.mode, Delivery::Steer),
                recording.text,
                !matches!(
                    recording.delivery,
                    LegacyDelivery::Sending | LegacyDelivery::Unknown
                ),
            ),
        };
        let key = sessions::submission_key(id);
        let pending_path = self.next_pending_path(owner, target, &key)?;
        let mut pending = PendingSend {
            id,
            text: String::new(),
            steer,
            attachment: None,
            composer_attachment: None,
            voice: true,
            voice_source: Some(source),
            detached_draft: false,
            waiting_for_connection,
            retry_requested: !waiting_for_connection,
            failed: false,
            failure_reason: None,
        };
        if let Some(transcript) = transcript {
            set_transcript(&mut pending, transcript)?;
        }
        self.with_draft(&machine, target, |drafts| {
            // A legacy recording may already have reached the desktop under this ID.
            // Retrying it must keep the original message payload.
            let attachment = if waiting_for_connection {
                drafts.current_upload()
            } else {
                None
            };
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
                drafts::write(&move_path, file)?;
            }
            drafts::write(&pending_path, &pending)?;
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
        let Some(file) = read_json::<String>(&move_path)? else {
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

    async fn transcribe_project(
        &self,
        machine: String,
        draft_machine: String,
        buffer: Vec<u8>,
        draft: Draft,
        correction_only: bool,
    ) -> Result<Option<Draft>, MobileError> {
        let project = features::project_id(buffer.clone())?;
        let active = self.project_path(&draft_machine, project, "recording")?;
        let previews = self.project_path(&draft_machine, project, "recording-previews")?;
        let (source, original) = {
            let _guard = self.launch.lock().await;
            let source = if correction_only {
                find_project_preview(&previews, &draft)?.map(ProjectVoice::Pcm)
            } else if let Some(recording) = read_json::<SavedVoice>(&active.join("recording.json"))?
            {
                Some(ProjectVoice::Pcm((active.clone(), recording)))
            } else if let Some(source) = self.legacy_project_audio(&draft_machine, project)? {
                Some(ProjectVoice::Legacy(source))
            } else {
                find_project_preview(&previews, &draft)?.map(ProjectVoice::Pcm)
            };
            (
                source,
                self.project_draft(draft_machine.clone(), buffer.clone())?,
            )
        };
        let Some(source) = source else {
            return Ok(None);
        };
        let (path, id, base, transcript) = match source {
            ProjectVoice::Pcm((path, recording)) => {
                let base = recording
                    .preview_base
                    .clone()
                    .unwrap_or_else(|| draft.clone());
                let local = recording.local_transcript.as_deref();
                if recording.preview_base.is_some() && !can_replace_preview(&base, &draft, local) {
                    return Ok(None);
                }
                let mut pcm = fs::File::open(path.join("capture.pcm"))?;
                let length = pcm.metadata()?.len() & !1;
                let client = self.connected(&machine).await?;
                if !self.hex_ready(&client).await? {
                    if recording.preview_base.is_some() {
                        return Ok(None);
                    }
                    let wav = recording_wav(&mut pcm, length)?;
                    let _guard = self.launch.lock().await;
                    if !read_json::<SavedVoice>(&path.join("recording.json"))?
                        .is_some_and(|saved| saved.id == recording.id)
                        || self.project_draft(draft_machine.clone(), buffer.clone())? != original
                    {
                        return Ok(None);
                    }
                    if self
                        .project_attachment(draft_machine.clone(), buffer.clone())?
                        .is_some()
                    {
                        return Err(MobileError::message(
                            "Remove the current attachment before attaching the saved recording.",
                        ));
                    }
                    self.change_project_attachment(
                        draft_machine,
                        buffer,
                        AttachmentChange::Replace {
                            name: "Voice message.wav".into(),
                            data: wav,
                            image: false,
                        },
                    )?;
                    clear(&path)?;
                    return Ok(None);
                }
                let transcript = self
                    .transcribe_pcm(client, recording.id, &mut pcm, length)
                    .await?;
                (path, recording.id, base, transcript)
            }
            ProjectVoice::Legacy((id, path)) => {
                let client = self.connected(&machine).await?;
                let bytes = crate::recordings::finish_parts(&path)?;
                let transcript = self.transcribe(client, id, &path, bytes).await?;
                let _guard = self.launch.lock().await;
                if self
                    .legacy_project_audio(&draft_machine, project)?
                    .map(|(id, _)| id)
                    != Some(id)
                    || self.project_draft(draft_machine.clone(), buffer.clone())? != original
                {
                    return Ok(None);
                }
                let next = insert_dictation(draft, &transcript);
                self.save_project_draft(draft_machine.clone(), buffer, next.clone())?;
                self.clear_active_project_voice(&draft_machine, project)?;
                return Ok(Some(next));
            }
        };
        let _guard = self.launch.lock().await;
        if !read_json::<SavedVoice>(&path.join("recording.json"))?
            .is_some_and(|recording| recording.id == id)
            || self.project_draft(draft_machine.clone(), buffer.clone())? != original
        {
            return Ok(None);
        }
        let next = insert_dictation(base, &transcript);
        self.save_project_draft(draft_machine, buffer, next.clone())?;
        clear(&path)?;
        Ok((next != draft).then_some(next))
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
        let capture = read_json::<SavedVoice>(&folder.join("recording.json"))?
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
            Response::Rejected(reason) if reason == "Invalid request." => {
                Ok(VoicePart::Unsupported)
            }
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
        if let Some((path, _)) = saved_capture(&folder, id)? {
            remove_capture(&folder, &path)?;
        } else if self
            .legacy_voice(owner, session, &folder, Some(id))?
            .is_some()
        {
            mark_legacy(&folder, id)?;
        }
        Ok(())
    }

    pub(super) async fn transcribe_pending_voice(
        &self,
        client: Arc<Client>,
        machine: &str,
        session: i64,
        pending: &mut PendingSend,
    ) -> Result<(), MobileError> {
        let session = pending.voice_source.unwrap_or(session);
        let owner = self.machine_id(machine)?;
        let folder = self.voice_session_directory(owner, session);
        let hex_ready = self.hex_ready(&client).await?;
        let transcript = if let Some((path, _)) = saved_capture(&folder, pending.id)? {
            // Hold the original file open across remote awaits. Dismiss can unlink
            // it immediately, and a new recording can safely reuse the path.
            let mut pcm = fs::File::open(path.join("capture.pcm"))?;
            if !read_json::<SavedVoice>(&path.join("recording.json"))?
                .is_some_and(|saved| saved.id == pending.id)
            {
                return Err(MobileError::message("No voice recording is saved."));
            }
            let length = pcm.metadata()?.len() & !1;
            if !hex_ready {
                return attach_voice(pending, &recording_wav(&mut pcm, length)?);
            }
            self.transcribe_pcm(client, pending.id, &mut pcm, length)
                .await?
        } else {
            let capture = self
                .legacy_voice(owner, session, &folder, Some(pending.id))?
                .ok_or_else(|| MobileError::message("No voice recording is saved."))?;
            let path = crate::recordings::recording_path(
                &self.directory.join("replay.json"),
                capture.id,
                capture.parted,
            );
            let length = if capture.parted && capture.audio_bytes == 0 {
                crate::recordings::finish_parts(&path)?
            } else {
                capture.audio_bytes
            };
            if !hex_ready {
                let length = if length == 0 && path.is_file() {
                    fs::metadata(&path)?
                        .len()
                        .saturating_sub(sessions::PCM_WAV_HEADER_BYTES as u64)
                } else {
                    length
                };
                check_wave_size(length)?;
                let mut pcm = Vec::with_capacity(length as usize);
                for index in 0..length.div_ceil(sessions::VOICE_PART_BYTES as u64) {
                    pcm.extend(crate::recordings::read_part(&path, index)?);
                }
                return attach_voice(pending, &sessions::pcm_wav(&pcm));
            }
            self.transcribe(client, pending.id, &path, length).await?
        };
        set_transcript(pending, transcript)
    }

    async fn hex_ready(&self, client: &Arc<Client>) -> Result<bool, MobileError> {
        match self.rpc(client.clone(), Request::dictation_probe()).await? {
            Response::DictationReady => Ok(true),
            Response::Rejected(_) => Ok(false),
            other => Err(MobileError::from_response(other)),
        }
    }

    async fn transcribe(
        &self,
        client: Arc<Client>,
        id: [u8; 16],
        path: &Path,
        length: u64,
    ) -> Result<String, MobileError> {
        let _turn = self.transcription_turn(client.machine()).await?;
        crate::recordings::transcribe_recording_with(id, path, length, |request| {
            let client = client.clone();
            async move { self.rpc(client, request).await.map_err(MobileError::from) }
        })
        .await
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

    fn legacy_project_audio(
        &self,
        machine: &str,
        project: sessions::ProjectId,
    ) -> Result<Option<([u8; 16], PathBuf)>, MobileError> {
        let marker = self.project_path(machine, project, "recording-imported")?;
        if marker.is_file() {
            return Ok(None);
        }
        Ok(self
            .project_legacy_recording(project)?
            .filter(|(_, path)| path.join("0.wav").is_file()))
    }

    pub(super) fn clear_project_voice(
        &self,
        machine: &str,
        project: sessions::ProjectId,
    ) -> Result<(), MobileError> {
        self.clear_active_project_voice(machine, project)?;
        clear(&self.project_path(machine, project, "recording-previews")?)
    }

    fn clear_active_project_voice(
        &self,
        machine: &str,
        project: sessions::ProjectId,
    ) -> Result<(), MobileError> {
        let marker = self.project_path(machine, project, "recording-imported")?;
        fs::create_dir_all(marker.parent().ok_or_else(state_error)?)?;
        drafts::write(&marker, &true)?;
        clear(&self.project_path(machine, project, "recording")?)
    }

    fn archive_applied_project_preview(
        &self,
        machine: &str,
        project: sessions::ProjectId,
    ) -> Result<(), MobileError> {
        let active = self.project_path(machine, project, "recording")?;
        if let Some(recording) = read_json::<SavedVoice>(&active.join("recording.json"))?
            && let Some(base) = recording.preview_base
            && self
                .project_draft(machine.to_owned(), project.0.to_vec())?
                .text
                != base.text
        {
            let previews = self.project_path(machine, project, "recording-previews")?;
            fs::create_dir_all(&previews)?;
            fs::rename(
                &active,
                previews.join(sessions::submission_key(recording.id)),
            )?;
        }
        Ok(())
    }

    fn unqueued_voice(
        &self,
        owner: DeviceId,
        session: i64,
    ) -> Result<Option<(i64, UnqueuedVoice)>, MobileError> {
        if let Some(voice) = self.unqueued_voice_in(owner, session)? {
            return Ok(Some((session, voice)));
        }
        let target = self.promoted_session(owner, session)?.unwrap_or(session);
        if target != session
            && let Some(voice) = self.unqueued_voice_in(owner, target)?
        {
            return Ok(Some((target, voice)));
        }
        let mut current = target;
        for _ in 0..2 {
            let Some(previous) = read_json(&self.promoted_voice_path(owner, current))? else {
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
    ) -> Result<Option<UnqueuedVoice>, MobileError> {
        let folder = self.voice_session_directory(owner, session);
        if let Some((path, recording)) = current_capture(&folder)?
            && path.join("capture.pcm").is_file()
            && !self.voice_is_queued(owner, session, recording.id)?
        {
            return Ok(Some(UnqueuedVoice::Pcm(path, recording)));
        }
        Ok(self
            .legacy_voice(owner, session, &folder, None)?
            .map(UnqueuedVoice::Legacy))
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

    fn legacy_voice(
        &self,
        owner: DeviceId,
        session: i64,
        folder: &Path,
        id: Option<[u8; 16]>,
    ) -> Result<Option<LegacyVoice>, MobileError> {
        let messages: Vec<LegacyVoice> =
            read_json(&self.directory.join("voice-messages.json"))?.unwrap_or_default();
        for recording in messages.into_iter().filter(|recording| {
            recording.session == MachineSessionId::new(owner, session)
                && id.is_none_or(|id| recording.id == id)
                && recording.delivery != LegacyDelivery::Sent
                && !legacy_marker(folder, recording.id).is_file()
                && (recording.text.is_some()
                    || crate::recordings::recording_path(
                        &self.directory.join("replay.json"),
                        recording.id,
                        recording.parted,
                    )
                    .exists())
        }) {
            if id.is_some() || !self.voice_is_queued(owner, session, recording.id)? {
                return Ok(Some(recording));
            }
        }
        Ok(None)
    }

    pub(super) fn voice_session_directory(&self, owner: DeviceId, session: i64) -> PathBuf {
        self.directory
            .join("compose-recordings")
            .join(owner.to_string())
            .join(session.to_string())
    }
}

fn capture_directory(folder: &Path, id: [u8; 16]) -> PathBuf {
    folder.join("captures").join(sessions::submission_key(id))
}

fn current_capture(folder: &Path) -> Result<Option<(PathBuf, SavedVoice)>, MobileError> {
    if let Some(id) = read_json::<[u8; 16]>(&folder.join("current.json"))? {
        let path = capture_directory(folder, id);
        if let Some(recording) = read_json::<SavedVoice>(&path.join("recording.json"))?
            && recording.id == id
        {
            return Ok(Some((path, recording)));
        }
    }
    Ok(read_json(&folder.join("recording.json"))?
        .map(|recording| (folder.to_path_buf(), recording)))
}

fn saved_capture(
    folder: &Path,
    id: [u8; 16],
) -> Result<Option<(PathBuf, SavedVoice)>, MobileError> {
    let path = capture_directory(folder, id);
    for path in [path.as_path(), folder] {
        if let Some(recording) = read_json::<SavedVoice>(&path.join("recording.json"))?
            && recording.id == id
        {
            return Ok(Some((path.to_path_buf(), recording)));
        }
    }
    Ok(None)
}

fn remove_capture(session: &Path, path: &Path) -> Result<(), MobileError> {
    if session == path {
        clear_capture(path)
    } else {
        clear(path)
    }
}

fn can_replace_preview(base: &Draft, current: &Draft, preview: Option<&str>) -> bool {
    current.text == base.text
        || preview
            .is_some_and(|preview| current.text == insert_dictation(base.clone(), preview).text)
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
    let metadata = path.join("recording.json");
    if metadata.is_file() {
        return Err(MobileError::message(
            "Send or discard the saved recording first.",
        ));
    }
    fs::create_dir_all(path)?;
    let capture = path.join("capture.pcm");
    fs::File::create(&capture)?;
    drafts::write(
        &metadata,
        &SavedVoice {
            id,
            steer,
            transcript: None,
            local_transcript: None,
            preview_base: None,
        },
    )?;
    Ok(VoiceCapture {
        path: capture.to_string_lossy().into_owned(),
    })
}

enum ProjectVoice {
    Pcm((PathBuf, SavedVoice)),
    Legacy(([u8; 16], PathBuf)),
}

fn find_project_preview(
    folder: &Path,
    draft: &Draft,
) -> Result<Option<(PathBuf, SavedVoice)>, MobileError> {
    let paths = match fs::read_dir(folder) {
        Ok(paths) => paths,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    for path in paths {
        let path = path?.path();
        if let Some(recording) = read_json::<SavedVoice>(&path.join("recording.json"))?
            && recording.preview_base.as_ref().is_some_and(|base| {
                recording
                    .local_transcript
                    .as_deref()
                    .is_some_and(|preview| {
                        draft.text == insert_dictation(base.clone(), preview).text
                    })
            })
        {
            return Ok(Some((path, recording)));
        }
    }
    Ok(None)
}

pub(super) fn clear(folder: &Path) -> Result<(), MobileError> {
    match fs::remove_dir_all(folder) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn legacy_marker(folder: &Path, id: [u8; 16]) -> PathBuf {
    folder.join("legacy").join(sessions::submission_key(id))
}

fn mark_legacy(folder: &Path, id: [u8; 16]) -> Result<(), MobileError> {
    let marker = legacy_marker(folder, id);
    fs::create_dir_all(marker.parent().ok_or_else(state_error)?)?;
    Ok(drafts::write(&marker, &true)?)
}

fn clear_capture(folder: &Path) -> Result<(), MobileError> {
    match fs::read_dir(folder) {
        Ok(entries) => {
            for entry in entries {
                let path = entry?.path();
                if path.is_file() && entry_name_is_capture(&path) {
                    fs::remove_file(path)?;
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn entry_name_is_capture(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            name == "recording.json" || name == "capture.pcm" || name.ends_with(".wav")
        })
}
