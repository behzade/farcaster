use std::io::{BufReader, Read, Seek, SeekFrom, Write};

use super::*;

#[derive(Clone, Deserialize, Serialize)]
struct SavedVoice {
    id: [u8; 16],
    steer: bool,
    transcript: Option<String>,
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

#[cfg_attr(feature = "bindings", derive(uniffi::Enum))]
pub enum VoicePart {
    Recording,
    Uploaded,
    Unsupported,
}

#[cfg_attr(feature = "bindings", uniffi::export)]
impl MobileClient {
    pub fn voice_saved(&self, machine: String, session: i64) -> Result<bool, MobileError> {
        let path = self.voice_directory(&machine, session)?;
        Ok(
            (path.join("recording.json").is_file() && path.join("capture.pcm").is_file())
                || self
                    .legacy_voice(self.machine_id(&machine)?, session, &path)?
                    .is_some(),
        )
    }

    pub fn begin_voice(
        &self,
        machine: String,
        session: i64,
        steer: bool,
    ) -> Result<VoiceCapture, MobileError> {
        let path = self.voice_directory(&machine, session)?;
        begin(&path, steer)
    }

    pub async fn discard_voice(&self, machine: String, session: i64) -> Result<(), MobileError> {
        let owner = self.machine_id(&machine)?;
        let _guard = self.send_gate(owner, session)?.lock_owned().await;
        let folder = self.voice_directory(&machine, session)?;
        if folder.join("recording.json").is_file() {
            return clear_capture(&folder);
        }
        if let Some(legacy) = self.legacy_voice(owner, session, &folder)? {
            mark_legacy(&folder, legacy.id)?;
        }
        Ok(())
    }

    pub fn project_voice_saved(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<bool, MobileError> {
        let project = features::project_id(project)?;
        let folder = self.project_path(&machine, project, "recording")?;
        Ok(folder.join("recording.json").is_file()
            || self.legacy_project_audio(&machine, project)?.is_some())
    }

    pub fn begin_project_voice(
        &self,
        machine: String,
        project: Vec<u8>,
    ) -> Result<VoiceCapture, MobileError> {
        begin(
            &self.project_path(&machine, features::project_id(project)?, "recording")?,
            false,
        )
    }

    pub async fn upload_voice_part(
        &self,
        machine: String,
        session: i64,
        index: u64,
    ) -> Result<VoicePart, MobileError> {
        let folder = self.voice_directory(&machine, session)?;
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
    ) -> Result<String, MobileError> {
        let _guard = self.launch.lock().await;
        let project = features::project_id(project)?;
        let folder = self.project_path(&draft_machine, project, "recording")?;
        let (id, path, length) =
            if let Some(recording) = read_json::<SavedVoice>(&folder.join("recording.json"))? {
                (recording.id, folder.clone(), prepare_parts(&folder)?)
            } else if let Some((id, path)) = self.legacy_project_audio(&draft_machine, project)? {
                let bytes = crate::recordings::finish_parts(&path)?;
                (id, path, bytes)
            } else {
                return Err(MobileError::message("No voice recording is saved."));
            };
        let client = self.connected(&machine).await?;
        self.transcribe(client, id, &path, length).await
    }

    pub async fn stage_voice(&self, machine: String, session: i64) -> Result<bool, MobileError> {
        let owner = self.machine_id(&machine)?;
        let _guard = self.send_gate(owner, session)?.lock_owned().await;
        let folder = self.voice_directory(&machine, session)?;
        let path = folder.join("recording.json");
        let current = read_json::<SavedVoice>(&path)?;
        let legacy = if current.is_none() {
            self.legacy_voice(owner, session, &folder)?
        } else {
            None
        };
        let saved = current
            .or_else(|| {
                legacy.as_ref().map(|recording| SavedVoice {
                    id: recording.id,
                    steer: matches!(recording.mode, Delivery::Steer),
                    transcript: recording.text.clone(),
                })
            })
            .ok_or_else(|| MobileError::message("No voice recording is saved."))?;
        let pending_path = self.pending_path(owner, session);
        if let Some((_, pending)) = self.pending_send(owner, session)? {
            if pending.voice && pending.id == saved.id {
                return Ok(pending.waiting_for_connection);
            }
            return Err(MobileError::message(
                "Resolve the previous send before sending this recording.",
            ));
        }
        let mut pending = PendingSend {
            id: saved.id,
            text: String::new(),
            steer: saved.steer,
            attachment: None,
            voice: true,
            voice_source: Some(session),
            detached_draft: false,
            waiting_for_connection: legacy.as_ref().is_none_or(|recording| {
                !matches!(
                    recording.delivery,
                    LegacyDelivery::Sending | LegacyDelivery::Unknown
                )
            }),
            failed: false,
            failure_reason: None,
        };
        if let Some(transcript) = saved.transcript {
            set_transcript(&mut pending, transcript)?;
        }
        fs::create_dir_all(pending_path.parent().ok_or_else(state_error)?)?;
        drafts::write(&pending_path, &pending)?;
        Ok(pending.waiting_for_connection)
    }
}

impl MobileClient {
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
        let folder = self.voice_directory(machine, session)?;
        if read_json::<SavedVoice>(&folder.join("recording.json"))?
            .is_some_and(|capture| capture.id == id)
        {
            clear_capture(&folder)?;
        } else if self
            .legacy_voice(self.machine_id(machine)?, session, &folder)?
            .is_some_and(|capture| capture.id == id)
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
        let folder = self.voice_directory(machine, session)?;
        let (path, length) = if read_json::<SavedVoice>(&folder.join("recording.json"))?
            .is_some_and(|capture| capture.id == pending.id)
        {
            let length = prepare_parts(&folder)?;
            (folder, length)
        } else {
            let owner = self.machine_id(machine)?;
            let capture = self
                .legacy_voice(owner, session, &folder)?
                .filter(|capture| capture.id == pending.id)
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
            (path, length)
        };
        let transcript = self.transcribe(client, pending.id, &path, length).await?;
        set_transcript(pending, transcript)
    }

    async fn transcribe(
        &self,
        client: Arc<Client>,
        id: [u8; 16],
        path: &Path,
        length: u64,
    ) -> Result<String, MobileError> {
        crate::recordings::transcribe_recording_with(id, path, length, |request| {
            let client = client.clone();
            async move { self.rpc(client, request).await.map_err(MobileError::from) }
        })
        .await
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
        let marker = self.project_path(machine, project, "recording-imported")?;
        fs::create_dir_all(marker.parent().ok_or_else(state_error)?)?;
        drafts::write(&marker, &true)?;
        clear(&self.project_path(machine, project, "recording")?)
    }

    fn legacy_voice(
        &self,
        owner: DeviceId,
        session: i64,
        folder: &Path,
    ) -> Result<Option<LegacyVoice>, MobileError> {
        let messages: Vec<LegacyVoice> =
            read_json(&self.directory.join("voice-messages.json"))?.unwrap_or_default();
        Ok(messages.into_iter().find(|recording| {
            recording.session == MachineSessionId::new(owner, session)
                && recording.delivery != LegacyDelivery::Sent
                && !legacy_marker(folder, recording.id).is_file()
                && (recording.text.is_some()
                    || crate::recordings::recording_path(
                        &self.directory.join("replay.json"),
                        recording.id,
                        recording.parted,
                    )
                    .exists())
        }))
    }

    fn voice_directory(&self, machine: &str, session: i64) -> Result<PathBuf, MobileError> {
        Ok(self
            .directory
            .join("compose-recordings")
            .join(self.machine_id(machine)?.to_string())
            .join(session.to_string()))
    }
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

fn begin(path: &Path, steer: bool) -> Result<VoiceCapture, MobileError> {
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
            id: sessions::submission_id()?,
            steer,
            transcript: None,
        },
    )?;
    Ok(VoiceCapture {
        path: capture.to_string_lossy().into_owned(),
    })
}

fn prepare_parts(folder: &Path) -> Result<u64, MobileError> {
    let source = fs::File::open(folder.join("capture.pcm"))?;
    let len = source.metadata()?.len() & !1;
    let mut source = BufReader::new(source);
    let mut remaining = len;
    let mut part = vec![0; sessions::VOICE_PART_BYTES];
    for index in 0..len.div_ceil(part.len() as u64) {
        let count = remaining.min(part.len() as u64) as usize;
        source.read_exact(&mut part[..count])?;
        let file = tempfile::NamedTempFile::new_in(folder)?;
        (&*file.as_file()).write_all(&sessions::pcm_wav(&part[..count]))?;
        file.persist(folder.join(format!("{index}.wav")))
            .map_err(|error| error.error)?;
        remaining -= count as u64;
    }
    Ok(len)
}

fn clear(folder: &Path) -> Result<(), MobileError> {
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
                if path.is_file() {
                    fs::remove_file(path)?;
                }
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}
