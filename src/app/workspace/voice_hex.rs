use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::PathBuf,
    sync::{
        Mutex,
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use serde::Deserialize;
use serde_json::{Value, json};

pub(super) enum Event {
    Recording(LevelStream),
    Transcript(String),
    Failed(String),
}

pub(super) fn available() -> bool {
    Endpoint::discover()
        .and_then(|endpoint| endpoint.request("GET", "/capabilities", None, Value::Null))
        .is_ok_and(|capabilities| capabilities["serviceCapture"] == true)
}

enum Control {
    Finish,
    Cancel,
}

pub(super) struct Dictation(mpsc::Sender<Control>);

impl Dictation {
    #[cfg(test)]
    pub(super) fn stub() -> Self {
        Self(mpsc::channel().0)
    }

    #[cfg(test)]
    pub(super) fn stub_with_finish() -> (Self, impl Fn() -> bool) {
        let (send, receive) = mpsc::channel();
        (Self(send), move || {
            matches!(receive.try_recv(), Ok(Control::Finish))
        })
    }

    pub(super) fn start() -> Result<(Self, async_channel::Receiver<Event>), String> {
        let (control, commands) = mpsc::channel();
        let (updates, receiver) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("hex-dictation".into())
            .spawn(move || {
                let result = record(commands, &updates);
                if let Err(error) = result {
                    let _ = updates.send_blocking(Event::Failed(error));
                }
            })
            .map_err(|error| format!("Start dictation: {error}"))?;
        Ok((Self(control), receiver))
    }

    pub(super) fn finish(&self) {
        let _ = self.0.send(Control::Finish);
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        let _ = self.0.send(Control::Cancel);
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Endpoint {
    port: u16,
    token: String,
    api_version: String,
}

#[derive(Debug, thiserror::Error)]
enum RequestError {
    #[error("{0}: {1}")]
    Io(&'static str, std::io::Error),
    #[error("{0}")]
    Response(String),
}

impl RequestError {
    fn broken_connection(&self) -> bool {
        matches!(self, Self::Io(_, error) if matches!(error.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::BrokenPipe))
    }
}

impl Endpoint {
    fn discover() -> Result<Self, String> {
        let directory = match std::env::var_os("HEX_APPLICATION_SUPPORT_DIR") {
            Some(path) => PathBuf::from(path),
            None => dirs::data_dir()
                .ok_or("Cannot find the Hex data directory")?
                .join("hex"),
        };
        let bytes = std::fs::read(directory.join("local-api.json")).map_err(|_| {
            if cfg!(target_os = "linux") {
                "Install and open Hex 3.3 or later to use voice."
            } else {
                "Install and open Hex to use voice."
            }
        })?;
        let endpoint: Self = serde_json::from_slice(&bytes)
            .map_err(|error| format!("Read Hex connection: {error}"))?;
        if endpoint.api_version != "2" {
            return Err("This Hex API version is not supported. Update Hex.".into());
        }
        Ok(endpoint)
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        owner: Option<&str>,
        body: Value,
    ) -> Result<Value, String> {
        let result = self.request_once(method, path, owner, &body);
        // Capability reads and renewing our recording are safe to replay.
        // Do not replay start/finish, HTTP rejections, or timeouts that may have
        // already used up the recording lease.
        let result = match result {
            Err(error)
                if ((method == "GET" && path == "/capabilities")
                    || (method == "POST" && path.ends_with("/heartbeat")))
                    && error.broken_connection() =>
            {
                zlog::warn!("Hex {method} {path}: {error}; retrying once");
                self.request_once(method, path, owner, &body)
            }
            result => result,
        };
        result.map_err(|error| {
            let message = format!("Hex {method} {path}: {error}");
            zlog::warn!("{message}");
            message
        })
    }

    fn request_once(
        &self,
        method: &str,
        path: &str,
        owner: Option<&str>,
        body: &Value,
    ) -> Result<Value, RequestError> {
        // Hex reads bodies only for endpoints that accept JSON.
        let body = if body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(body).map_err(|error| RequestError::Response(error.to_string()))?
        };
        self.request_bytes(method, path, owner, "application/json", &body)
    }

    fn request_bytes(
        &self,
        method: &str,
        path: &str,
        owner: Option<&str>,
        content_type: &str,
        body: &[u8],
    ) -> Result<Value, RequestError> {
        let stream = self.open_request(method, path, owner, content_type, body)?;
        let mut response = Vec::new();
        stream
            .take(1024 * 1024 + 1)
            .read_to_end(&mut response)
            .map_err(|error| RequestError::Io("Read response", error))?;
        parse_response(&response).map_err(RequestError::Response)
    }

    fn open_request(
        &self,
        method: &str,
        path: &str,
        owner: Option<&str>,
        content_type: &str,
        body: &[u8],
    ) -> Result<TcpStream, RequestError> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))
            .map_err(|error| RequestError::Io("Connect", error))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(
                if path.starts_with("/transcriptions?") {
                    45
                } else if path.ends_with("/finish") {
                    125
                } else {
                    5
                },
            )))
            .map_err(|error| RequestError::Io("Set read timeout", error))?;
        stream
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|error| RequestError::Io("Set write timeout", error))?;
        if [self.token.as_str(), owner.unwrap_or("")]
            .iter()
            .any(|token| token.contains(['\r', '\n']))
        {
            return Err(RequestError::Response(
                "Invalid Hex connection token".into(),
            ));
        }
        write!(stream, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n", self.port, self.token, body.len()).map_err(|error| RequestError::Io("Write headers", error))?;
        if let Some(owner) = owner {
            let token_header = if path.starts_with("/streams/") {
                "X-Hex-Stream-Token"
            } else {
                "X-Hex-Dictation-Token"
            };
            write!(stream, "{token_header}: {owner}\r\n")
                .map_err(|error| RequestError::Io("Write owner header", error))?;
        }
        stream
            .write_all(b"\r\n")
            .and_then(|_| stream.write_all(body))
            .map_err(|error| RequestError::Io("Write body", error))?;
        Ok(stream)
    }
}

pub(super) struct LevelStream {
    endpoint: Endpoint,
    id: u64,
    owner: String,
}

impl LevelStream {
    // The meter is optional. A slow or unsupported stream must never hold up
    // the recording's heartbeat, finish or cancel requests.
    pub(super) fn subscribe(self) -> async_channel::Receiver<f32> {
        let (send, receive) = async_channel::bounded(8);
        let _ = std::thread::Builder::new()
            .name("hex-levels".into())
            .spawn(move || {
                let path = format!("/dictations/{}/levels", self.id);
                if let Ok(stream) = self.endpoint.open_request(
                    "GET",
                    &path,
                    Some(&self.owner),
                    "application/json",
                    &[],
                ) {
                    let _ = read_levels(BufReader::new(stream), &send);
                }
            });
        receive
    }
}

fn read_levels(
    mut reader: impl BufRead,
    levels: &async_channel::Sender<f32>,
) -> std::io::Result<()> {
    let mut headers = Vec::new();
    let mut head = reader.by_ref().take(8192);
    while !headers.ends_with(b"\r\n\r\n") {
        if head.read_until(b'\n', &mut headers)? == 0 {
            return Ok(());
        }
    }
    if parse_response(&headers).is_err() {
        return Ok(());
    }
    // Hex emits one JSON object per SSE data line, with levels in dBFS.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Level {
        peak_db: f32,
    }
    let mut line = String::new();
    while !levels.is_closed() {
        line.clear();
        reader.by_ref().take(4096).read_line(&mut line)?;
        if !line.ends_with('\n') {
            break;
        }
        if let Some(data) = line.strip_prefix("data:")
            && let Ok(level) = serde_json::from_str::<Level>(data)
            && level.peak_db.is_finite()
        {
            // Match mobile's square-root compression of linear peak amplitude.
            let peak = 10_f32.powf(level.peak_db.min(0.) / 40.);
            if levels.force_send(peak).is_err() {
                break;
            }
        }
    }
    Ok(())
}

pub(in crate::app) fn check_hex_streams() -> Result<(), String> {
    let capabilities = Endpoint::discover()?
        .request("GET", "/capabilities", None, Value::Null)
        .map_err(|_| "Open Hex on the paired device to dictate.".to_owned())?;
    if capabilities["streams"] != true {
        return Err("Update Hex on the paired device to use mobile dictation.".into());
    }
    Ok(())
}

pub(in crate::app) fn transcribe_pcm(audio: &[u8]) -> Result<String, String> {
    let endpoint = Endpoint::discover()?;
    transcribe_pcm_with_endpoint(&endpoint, audio)
}

fn transcribe_pcm_with_endpoint(endpoint: &Endpoint, audio: &[u8]) -> Result<String, String> {
    // Hex reports the loaded dictation model and language when a stream opens.
    // Close that empty stream before sending the recording to the clip endpoint.
    static MODEL_LOOKUP: Mutex<()> = Mutex::new(());
    let lookup = MODEL_LOOKUP
        .lock()
        .map_err(|_| "Could not prepare the recording for Hex.")?;
    let stream = endpoint
        .request(
            "POST",
            "/streams",
            None,
            json!({"sampleRate": 16000, "sampleFormat": "s16le"}),
        )
        .map_err(|_| "Open Hex and select a dictation model on the paired device.")?;
    let id = stream["id"]
        .as_u64()
        .ok_or("Hex did not return a stream ID.")?;
    let owner = stream["ownerToken"]
        .as_str()
        .ok_or("Hex did not return a stream token.")?;
    endpoint
        .request(
            "POST",
            &format!("/streams/{id}/cancel"),
            Some(owner),
            Value::Null,
        )
        .map_err(|_| "Could not prepare the recording for Hex.")?;
    drop(lookup);
    let path = transcription_path(&stream)
        .ok_or("Update Hex on the paired device to use voice messages.")?;
    let response = endpoint
        .request_bytes(
            "POST",
            &path,
            None,
            "audio/wav",
            &farcaster_pairing::sessions::pcm_wav(audio),
        )
        .map_err(|error| {
            zlog::warn!("Hex POST /transcriptions: {error}");
            "Hex could not transcribe the recording."
        })?;
    response["transcript"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "Hex did not return a transcript.".into())
}

fn transcription_path(stream: &Value) -> Option<String> {
    let parameter = |name: &str| {
        stream[name].as_str().filter(|value| {
            !value.is_empty()
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_./".contains(&byte))
                && !value.split('/').any(|segment| segment == "..")
        })
    };
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("model", parameter("model")?)
        .append_pair("language", parameter("language")?)
        .finish();
    Some(format!("/transcriptions?{query}"))
}

fn parse_response(response: &[u8]) -> Result<Value, String> {
    if response.len() > 1024 * 1024 {
        return Err("Hex response is too large".into());
    }
    let boundary = response
        .windows(4)
        .position(|part| part == b"\r\n\r\n")
        .ok_or("Invalid Hex response")?;
    let headers = std::str::from_utf8(&response[..boundary]).map_err(|e| e.to_string())?;
    let status = headers
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or("Missing Hex response status")?;
    let bytes = &response[boundary + 4..];
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(bytes).map_err(|e| format!("Read Hex JSON: {e}"))?
    };
    if !(200..300).contains(&status) {
        return Err(format!(
            "Hex: {} (HTTP {status})",
            body["code"].as_str().unwrap_or("request failed")
        ));
    }
    Ok(body)
}

fn record(
    commands: mpsc::Receiver<Control>,
    updates: &async_channel::Sender<Event>,
) -> Result<(), String> {
    static RECORDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _recording = RECORDING.lock().unwrap_or_else(|error| error.into_inner());
    if !matches!(commands.try_recv(), Err(mpsc::TryRecvError::Empty)) {
        return Ok(());
    }
    let endpoint = Endpoint::discover()?;
    record_with_endpoint(&endpoint, commands, updates)
}

fn record_with_endpoint(
    endpoint: &Endpoint,
    commands: mpsc::Receiver<Control>,
    updates: &async_channel::Sender<Event>,
) -> Result<(), String> {
    let capabilities = endpoint.request("GET", "/capabilities", None, Value::Null)?;
    if capabilities["serviceCapture"] != true {
        return Err(if cfg!(target_os = "linux") {
            "This Hex instance does not support microphone capture. Open Hex desktop 3.3 or later."
        } else {
            "This Hex instance does not support microphone capture. Open Hex desktop."
        }
        .into());
    }
    let started = endpoint.request("POST", "/dictations", None, json!({"source": "Farcaster"}))?;
    let id = started["id"]
        .as_u64()
        .ok_or("Hex did not return a recording ID")?;
    let owner = started["ownerToken"]
        .as_str()
        .ok_or("Hex did not return a recording token")?;
    let path = format!("/dictations/{id}");
    let _ = updates.send_blocking(Event::Recording(LevelStream {
        endpoint: endpoint.clone(),
        id,
        owner: owner.to_owned(),
    }));
    let result = loop {
        match commands.recv_timeout(Duration::from_secs(3)) {
            Ok(Control::Finish) => {
                let reply = match endpoint.request(
                    "POST",
                    &format!("{path}/finish"),
                    Some(owner),
                    Value::Null,
                ) {
                    Ok(reply) => reply,
                    Err(error) => break Err(error),
                };
                let text = reply["transcript"]
                    .as_str()
                    .ok_or("Hex did not return a transcript")?;
                let _ = updates.send_blocking(Event::Transcript(text.to_owned()));
                return Ok(());
            }
            Ok(Control::Cancel) | Err(RecvTimeoutError::Disconnected) => break Ok(()),
            Err(RecvTimeoutError::Timeout) => {
                if let Err(error) = endpoint.request(
                    "POST",
                    &format!("{path}/heartbeat"),
                    Some(owner),
                    Value::Null,
                ) {
                    break Err(error);
                }
            }
        }
    };
    let _ = endpoint.request("POST", &format!("{path}/cancel"), Some(owner), Value::Null);
    result
}

#[cfg(test)]
#[path = "voice_hex_tests.rs"]
mod tests;
