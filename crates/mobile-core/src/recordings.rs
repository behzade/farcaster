use std::{
    future::Future,
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use farcaster_pairing::sessions::{self, RemoteRequest as Request, RemoteResponse as Response};

type VoiceId = [u8; 16];

pub fn read_part(path: &Path, index: u64) -> io::Result<Vec<u8>> {
    let (mut file, offset) = if path.is_dir() {
        (std::fs::File::open(path.join(format!("{index}.wav")))?, 0)
    } else {
        (
            std::fs::File::open(path)?,
            index * sessions::VOICE_PART_BYTES as u64,
        )
    };
    read_pcm_at(&mut file, sessions::PCM_WAV_HEADER_BYTES as u64 + offset)
}

pub(crate) fn read_pcm_at(source: &mut (impl Read + Seek), offset: u64) -> io::Result<Vec<u8>> {
    source.seek(SeekFrom::Start(offset))?;
    let mut audio = Vec::new();
    source
        .take(sessions::VOICE_PART_BYTES as u64)
        .read_to_end(&mut audio)?;
    if audio.is_empty() || !audio.len().is_multiple_of(2) {
        return Err(io::Error::other("Incomplete recording on this device."));
    }
    Ok(audio)
}

pub async fn transcribe_recording<F: Future<Output = Result<Response, String>>>(
    id: VoiceId,
    path: &Path,
    bytes: u64,
    request: impl FnMut(Request) -> F,
) -> Result<String, String> {
    transcribe_recording_with(id, path, bytes, request).await
}

pub(crate) async fn transcribe_recording_with<
    E: From<String>,
    F: Future<Output = Result<Response, E>>,
>(
    id: VoiceId,
    path: &Path,
    bytes: u64,
    request: impl FnMut(Request) -> F,
) -> Result<String, E> {
    let bytes = if bytes == 0 && path.is_file() {
        std::fs::metadata(path)
            .map_err(|e| e.to_string())?
            .len()
            .saturating_sub(sessions::PCM_WAV_HEADER_BYTES as u64)
    } else {
        bytes
    };
    transcribe_parts_with(id, bytes, |index| read_part(path, index), request).await
}

pub(crate) async fn transcribe_parts_with<
    E: From<String>,
    F: Future<Output = Result<Response, E>>,
>(
    id: VoiceId,
    bytes: u64,
    mut read_part: impl FnMut(u64) -> io::Result<Vec<u8>>,
    mut request: impl FnMut(Request) -> F,
) -> Result<String, E> {
    let part_size = sessions::VOICE_PART_BYTES as u64;
    let mut transcript = String::new();
    let mut legacy = false;
    for index in 0..bytes.div_ceil(part_size) {
        let query = || Request::TranscribeVoicePart { id, index };
        let mut response = if legacy {
            Response::VoicePartMissing
        } else {
            request(query()).await?
        };
        if matches!(&response, Response::Rejected(reason) if reason == "Invalid request.") {
            legacy = true;
        }
        if legacy || matches!(response, Response::VoicePartMissing) {
            let audio = read_part(index).map_err(|e| e.to_string())?;
            if audio.len() as u64 != (bytes - index * part_size).min(part_size) {
                return Err("A saved voice part is incomplete.".to_owned().into());
            }
            if legacy {
                response = request(Request::dictation(&audio).map_err(|e| e.to_string())?).await?;
            } else {
                match request(Request::voice_part(id, index, &audio).map_err(|e| e.to_string())?)
                    .await?
                {
                    Response::VoicePartSaved => response = request(query()).await?,
                    Response::Rejected(e) => return Err(e.into()),
                    _ => {
                        return Err("The desktop could not save this voice part."
                            .to_owned()
                            .into());
                    }
                }
            }
        }
        match response {
            Response::Dictated { text } => {
                let words = text.trim();
                if !words.is_empty() {
                    if !transcript.is_empty() {
                        transcript.push(' ');
                    }
                    transcript.push_str(words);
                }
            }
            Response::Rejected(reason) => return Err(reason.into()),
            _ => {
                return Err("The desktop could not transcribe this voice message."
                    .to_owned()
                    .into());
            }
        }
    }
    if transcript.is_empty() {
        Err("No speech detected in this recording.".to_owned().into())
    } else {
        Ok(transcript)
    }
}

// Only the last file can have an unfinished header if Android killed the process.
pub fn finish_parts(directory: &Path) -> io::Result<u64> {
    let mut bytes = 0u64;
    for index in 0u64.. {
        let path = directory.join(format!("{index}.wav"));
        let size = match std::fs::metadata(&path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        };
        let payload = size.saturating_sub(sessions::PCM_WAV_HEADER_BYTES as u64) & !1;
        if payload == 0 {
            std::fs::remove_file(path)?;
            break;
        }
        if payload > sessions::VOICE_PART_BYTES as u64 {
            return Err(io::Error::other("Invalid voice part length."));
        }
        bytes = bytes
            .checked_add(payload)
            .ok_or_else(|| io::Error::other("Recording size overflow"))?;
        if payload < sessions::VOICE_PART_BYTES as u64 {
            let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
            f.set_len(payload + sessions::PCM_WAV_HEADER_BYTES as u64)?;
            f.seek(SeekFrom::Start(4))?;
            f.write_all(&(36 + payload as u32).to_le_bytes())?;
            f.seek(SeekFrom::Start(40))?;
            f.write_all(&(payload as u32).to_le_bytes())?;
            f.sync_data()?;
            break;
        }
    }
    Ok(bytes)
}

// The legacy recorder stores either a single WAV or a directory of numbered WAV parts.
pub fn recording_path(checkpoint: &Path, id: [u8; 16], parted: bool) -> PathBuf {
    let name = format!("{:032x}", u128::from_be_bytes(id));
    checkpoint.with_file_name("voice-messages").join(if parted {
        name
    } else {
        format!("{name}.wav")
    })
}
