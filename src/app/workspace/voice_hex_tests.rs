use super::*;

const RESET_CONNECTION: u16 = 0;

#[test]
fn hex_busy_and_missing_capture_are_errors_not_empty_dictations() {
    for code in [
        "dictation-busy",
        "service-capture-unavailable",
        "microphone-lost",
    ] {
        let reply = format!("HTTP/1.1 409 Conflict\r\n\r\n{{\"code\":\"{code}\"}}");
        assert!(parse_response(reply.as_bytes()).unwrap_err().contains(code));
    }
    assert!(
        parse_response(b"HTTP/1.1 401 Unauthorized\r\n\r\n")
            .unwrap_err()
            .contains("401")
    );
}

#[test]
fn hex_rejects_incomplete_and_oversized_replies() {
    assert!(parse_response(b"HTTP/1.1 200 OK\r\n").is_err());
    assert!(parse_response(b"HTTP/1.1 200 OK\r\n\r\n{\"transcript\":").is_err());
    assert!(parse_response(&vec![0; 1024 * 1024 + 1]).is_err());
}

#[test]
fn transcription_path_encodes_model_and_language() {
    for (model, encoded) in [
        ("base.en", "base.en"),
        ("small.en", "small.en"),
        ("parakeet-tdt-0.6b-v2", "parakeet-tdt-0.6b-v2"),
        ("org/model", "org%2Fmodel"),
    ] {
        assert_eq!(
            transcription_path(&json!({"model": model, "language": "auto/en-US.v1"})).unwrap(),
            format!("/transcriptions?model={encoded}&language=auto%2Fen-US.v1"),
        );
    }
}

#[test]
fn transcription_path_rejects_invalid_model_and_language() {
    for value in [
        "",
        "en US",
        "en\r\n",
        "en\0",
        "en\u{a0}",
        "..",
        "org/../model",
        "org/model/..",
        "org/%2e%2e/model",
        "en&model=other",
    ] {
        assert!(transcription_path(&json!({"model": value, "language": "en"})).is_none());
        assert!(transcription_path(&json!({"model": "base.en", "language": value})).is_none());
    }
    assert!(transcription_path(&json!({"model": "base.en"})).is_none());
    assert!(transcription_path(&json!({"model": 1, "language": "en"})).is_none());
}

struct MockHex {
    endpoint: Endpoint,
    requests: mpsc::Receiver<&'static str>,
    server: std::thread::JoinHandle<()>,
}

impl MockHex {
    fn start(replies: Vec<(&'static str, u16, Value)>) -> Self {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = Endpoint {
            port: listener.local_addr().unwrap().port(),
            token: "test-token".into(),
            api_version: "2".into(),
        };
        let (send, requests) = mpsc::channel();
        let server = std::thread::spawn(move || {
            for (path, status, reply) in replies {
                let deadline = std::time::Instant::now() + Duration::from_secs(10);
                let stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(std::time::Instant::now() < deadline, "missing {path}");
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("accept: {error}"),
                    }
                };
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(stream);
                let mut request = String::new();
                loop {
                    let mut line = String::new();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    request.push_str(&line);
                    if line == "\r\n" {
                        break;
                    }
                }
                assert!(
                    request.starts_with(&format!("{path} HTTP/1.1\r\n")),
                    "{request}"
                );
                assert!(request.contains("Authorization: Bearer test-token\r\n"));
                if path.contains("/7/") {
                    assert!(request.contains("X-Hex-Dictation-Token: recording-token\r\n"));
                }
                if path.starts_with("POST /streams/8/") {
                    assert!(request.contains("X-Hex-Stream-Token: preview-token\r\n"));
                }
                let length: usize = request
                    .lines()
                    .find_map(|line| line.strip_prefix("Content-Length: "))
                    .unwrap()
                    .parse()
                    .unwrap();
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                if path == "POST /dictations" {
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap()["source"],
                        "Farcaster"
                    );
                } else if path == "POST /streams" {
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        json!({"sampleRate": 16000, "sampleFormat": "s16le"})
                    );
                } else if path.starts_with("POST /transcriptions?") {
                    assert!(request.contains("Content-Type: audio/wav\r\n"));
                    assert!(!request.contains("X-Hex-Stream-Token"));
                    assert_eq!(&body[..12], b"RIFF*\0\0\0WAVE");
                    assert_eq!(&body[20..28], &[1, 0, 1, 0, 0x80, 0x3e, 0, 0]);
                    assert_eq!(&body[36..44], b"data\x06\0\0\0");
                    assert_eq!(&body[44..], &[1, 2, 3, 4, 5, 6]);
                } else {
                    assert!(body.is_empty(), "{path} must not send an unused body");
                }
                if status == RESET_CONNECTION {
                    socket2::SockRef::from(reader.get_ref())
                        .set_linger(Some(Duration::ZERO))
                        .unwrap();
                    drop(reader);
                    let _ = send.send(path);
                    continue;
                }
                let body = if status == 204 {
                    String::new()
                } else {
                    reply.to_string()
                };
                write!(reader.get_mut(), "HTTP/1.1 {status} Mock\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                let _ = send.send(path);
            }
        });
        Self {
            endpoint,
            requests,
            server,
        }
    }
}

#[test]
fn mobile_dictation_uploads_audio_once_using_the_loaded_model() {
    let start = "POST /streams";
    let cancel = "POST /streams/8/cancel";
    let transcribe = "POST /transcriptions?model=org%2Fparakeet-tdt-0.6b-v2&language=en";
    let hex = MockHex::start(vec![
        (
            start,
            201,
            json!({
                "id": 8,
                "ownerToken": "preview-token",
                "model": "org/parakeet-tdt-0.6b-v2",
                "language": "en",
            }),
        ),
        (cancel, 204, Value::Null),
        (
            transcribe,
            200,
            json!({"transcript": "Start. Middle. End."}),
        ),
    ]);
    assert_eq!(
        transcribe_pcm_with_endpoint(&hex.endpoint, &[1, 2, 3, 4, 5, 6]).unwrap(),
        "Start. Middle. End."
    );
    hex.server.join().unwrap();
    assert_eq!(
        hex.requests.try_iter().collect::<Vec<_>>(),
        [start, cancel, transcribe]
    );
}

fn capture_start() -> Vec<(&'static str, u16, Value)> {
    vec![
        ("GET /capabilities", 200, json!({"serviceCapture": true})),
        (
            "POST /dictations",
            201,
            json!({"id": 7, "ownerToken": "recording-token"}),
        ),
    ]
}

#[gpui::test]
fn rapid_restart_waits_for_the_previous_recording_to_cancel(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::rapid_restart_waits_for_the_previous_recording_to_cancel"
        ),
        cx,
        |cx, _, _, _| {
            cx.run_until_parked();
            let mut replies = capture_start();
            replies.push(("POST /dictations/7/cancel", 204, Value::Null));
            replies.extend(capture_start());
            replies.push(("POST /dictations/7/cancel", 204, Value::Null));
            let mock = MockHex::start(replies);
            let directory = dirs::data_dir().unwrap().join("hex");
            std::fs::create_dir_all(&directory).unwrap();
            std::fs::write(
                directory.join("local-api.json"),
                json!({
                    "port": mock.endpoint.port, "token": "test-token", "apiVersion": "2"
                })
                .to_string(),
            )
            .unwrap();
            let expect = |path| {
                assert_eq!(
                    mock.requests.recv_timeout(Duration::from_secs(10)).unwrap(),
                    path
                )
            };
            let (first, _) = Dictation::start().unwrap();
            expect("GET /capabilities");
            expect("POST /dictations");
            let (second, _) = Dictation::start().unwrap();
            assert!(
                mock.requests
                    .recv_timeout(Duration::from_millis(30))
                    .is_err()
            );
            drop(first);
            expect("POST /dictations/7/cancel");
            expect("GET /capabilities");
            expect("POST /dictations");
            drop(second);
            expect("POST /dictations/7/cancel");
            mock.server.join().unwrap();
        },
    );
}

#[test]
fn release_before_hex_starts_still_finishes_and_returns_raw_text() {
    let mut replies = capture_start();
    replies.extend([
        (
            "POST /dictations/7/finish",
            200,
            json!({"transcript": "  Explain this\n", "durationMs": 250}),
        ),
        ("GET /capabilities", 200, json!({"serviceCapture": true})),
    ]);
    let mock = MockHex::start(replies);
    let (send, commands) = mpsc::channel();
    let (updates, receiver) = async_channel::unbounded();
    send.send(Control::Finish).unwrap();
    record_with_endpoint(&mock.endpoint, commands, &updates).unwrap();
    assert!(matches!(receiver.try_recv().unwrap(), Event::Recording));
    assert!(
        matches!(receiver.try_recv().unwrap(), Event::Transcript(text) if text == "  Explain this\n")
    );
    mock.endpoint
        .request("GET", "/capabilities", None, Value::Null)
        .unwrap();
    mock.server.join().unwrap();
}

#[test]
fn capabilities_reset_retries_before_starting_a_recording() {
    let mut replies = vec![("GET /capabilities", RESET_CONNECTION, Value::Null)];
    replies.extend(capture_start());
    replies.push(("POST /dictations/7/cancel", 204, Value::Null));
    let mock = MockHex::start(replies);
    let (send, commands) = mpsc::channel();
    let (updates, receiver) = async_channel::unbounded();
    send.send(Control::Cancel).unwrap();
    record_with_endpoint(&mock.endpoint, commands, &updates).unwrap();
    mock.server.join().unwrap();
    assert!(matches!(receiver.try_recv().unwrap(), Event::Recording));
    assert!(receiver.try_recv().is_err());
    assert_eq!(
        mock.requests.try_iter().collect::<Vec<_>>(),
        [
            "GET /capabilities",
            "GET /capabilities",
            "POST /dictations",
            "POST /dictations/7/cancel",
        ]
    );
}

#[test]
fn second_capabilities_reset_fails_without_starting_a_recording() {
    let mock = MockHex::start(vec![
        ("GET /capabilities", RESET_CONNECTION, Value::Null);
        2
    ]);
    let (_send, commands) = mpsc::channel();
    let (updates, receiver) = async_channel::unbounded();
    let error = record_with_endpoint(&mock.endpoint, commands, &updates).unwrap_err();
    assert!(
        error.contains("GET /capabilities: Read response"),
        "{error}"
    );
    assert!(!error.contains("test-token"));
    assert!(receiver.try_recv().is_err());
    mock.server.join().unwrap();
    assert_eq!(mock.requests.try_iter().count(), 2);
}

#[test]
fn finished_recording_without_a_transcript_is_not_cancelled() {
    let mut replies = capture_start();
    replies.extend([
        ("POST /dictations/7/finish", 200, json!({})),
        ("GET /capabilities", 200, json!({"serviceCapture": true})),
    ]);
    let mock = MockHex::start(replies);
    let (send, commands) = mpsc::channel();
    let (updates, receiver) = async_channel::unbounded();
    send.send(Control::Finish).unwrap();
    let error = record_with_endpoint(&mock.endpoint, commands, &updates).unwrap_err();
    assert!(error.contains("did not return a transcript"), "{error}");
    assert!(matches!(receiver.try_recv().unwrap(), Event::Recording));
    assert!(receiver.try_recv().is_err());
    mock.endpoint
        .request("GET", "/capabilities", None, Value::Null)
        .unwrap();
    mock.server.join().unwrap();
}

#[test]
fn dropping_dictation_after_heartbeat_cancels_only_its_owned_recording() {
    let mut replies = capture_start();
    replies.extend([
        ("POST /dictations/7/heartbeat", 204, Value::Null),
        ("POST /dictations/7/cancel", 204, Value::Null),
    ]);
    let mock = MockHex::start(replies);
    let (send, commands) = mpsc::channel();
    let dictation = Dictation(send);
    let (updates, receiver) = async_channel::unbounded();
    let worker =
        std::thread::spawn(move || record_with_endpoint(&mock.endpoint, commands, &updates));
    for path in [
        "GET /capabilities",
        "POST /dictations",
        "POST /dictations/7/heartbeat",
    ] {
        assert_eq!(
            mock.requests.recv_timeout(Duration::from_secs(10)).unwrap(),
            path
        );
    }
    drop(dictation);
    worker.join().unwrap().unwrap();
    mock.server.join().unwrap();
    assert!(matches!(receiver.try_recv().unwrap(), Event::Recording));
    assert!(
        receiver.try_recv().is_err(),
        "cancellation must not return a transcript"
    );
}

#[test]
fn linux_microphone_loss_is_an_error_and_releases_ownership() {
    let mut replies = capture_start();
    replies.extend([
        (
            "POST /dictations/7/finish",
            409,
            json!({"code": "microphone-lost"}),
        ),
        ("POST /dictations/7/cancel", 204, Value::Null),
    ]);
    let mock = MockHex::start(replies);
    let (send, commands) = mpsc::channel();
    let (updates, receiver) = async_channel::unbounded();
    send.send(Control::Finish).unwrap();
    assert!(
        record_with_endpoint(&mock.endpoint, commands, &updates)
            .unwrap_err()
            .contains("microphone-lost")
    );
    mock.server.join().unwrap();
    assert!(matches!(receiver.try_recv().unwrap(), Event::Recording));
    assert!(
        receiver.try_recv().is_err(),
        "do not submit an empty or partial transcript"
    );
}

#[test]
fn unavailable_capture_never_starts_a_dictation() {
    let mock = MockHex::start(vec![(
        "GET /capabilities",
        200,
        json!({"serviceCapture": false}),
    )]);
    let (_send, commands) = mpsc::channel();
    let (updates, receiver) = async_channel::unbounded();
    let error = record_with_endpoint(&mock.endpoint, commands, &updates).unwrap_err();
    assert!(
        error.contains("Open Hex desktop"),
        "unexpected error: {error}"
    );
    assert_eq!(error.contains("3.3"), cfg!(target_os = "linux"));
    assert!(receiver.try_recv().is_err());
    mock.server.join().unwrap();
}

#[test]
fn heartbeat_reset_retries_and_keeps_the_recording_until_finish() {
    let mut replies = capture_start();
    replies.extend([
        (
            "POST /dictations/7/heartbeat",
            RESET_CONNECTION,
            Value::Null,
        ),
        ("POST /dictations/7/heartbeat", 204, Value::Null),
        (
            "POST /dictations/7/finish",
            200,
            json!({"transcript": "kept recording"}),
        ),
    ]);
    let mock = MockHex::start(replies);
    let (send, commands) = mpsc::channel();
    let (updates, receiver) = async_channel::unbounded();
    let worker =
        std::thread::spawn(move || record_with_endpoint(&mock.endpoint, commands, &updates));
    for expected in [
        "GET /capabilities",
        "POST /dictations",
        "POST /dictations/7/heartbeat",
        "POST /dictations/7/heartbeat",
    ] {
        assert_eq!(
            mock.requests.recv_timeout(Duration::from_secs(10)).unwrap(),
            expected
        );
    }
    send.send(Control::Finish).unwrap();
    worker.join().unwrap().unwrap();
    mock.server.join().unwrap();
    assert!(matches!(receiver.try_recv().unwrap(), Event::Recording));
    assert!(
        matches!(receiver.try_recv().unwrap(), Event::Transcript(text) if text == "kept recording")
    );
    assert!(receiver.try_recv().is_err());
}

#[test]
fn second_heartbeat_reset_fails_with_context_and_releases_recording() {
    let mut replies = capture_start();
    replies.extend([
        (
            "POST /dictations/7/heartbeat",
            RESET_CONNECTION,
            Value::Null,
        ),
        (
            "POST /dictations/7/heartbeat",
            RESET_CONNECTION,
            Value::Null,
        ),
        ("POST /dictations/7/cancel", 204, Value::Null),
    ]);
    let mock = MockHex::start(replies);
    let (_send, commands) = mpsc::channel();
    let (updates, receiver) = async_channel::unbounded();
    let error = record_with_endpoint(&mock.endpoint, commands, &updates).unwrap_err();
    assert!(error.contains("POST /dictations/7/heartbeat"), "{error}");
    assert!(!error.contains("recording-token"));
    assert!(!error.contains("test-token"));
    mock.server.join().unwrap();
    assert!(matches!(receiver.try_recv().unwrap(), Event::Recording));
    assert!(receiver.try_recv().is_err());
}

#[test]
fn safe_request_http_rejections_are_not_retried() {
    for (method, path, method_path) in [
        (
            "POST",
            "/dictations/7/heartbeat",
            "POST /dictations/7/heartbeat",
        ),
        ("GET", "/capabilities", "GET /capabilities"),
    ] {
        for status in [401, 409, 500] {
            let mock = MockHex::start(vec![(method_path, status, json!({"code": "rejected"}))]);
            let error = mock
                .endpoint
                .request(method, path, Some("recording-token"), Value::Null)
                .unwrap_err();
            assert!(error.contains(&format!("HTTP {status}")), "{error}");
            mock.server.join().unwrap();
            assert_eq!(mock.requests.try_iter().count(), 1);
        }
    }
}

#[test]
fn start_and_finish_connection_resets_are_not_retried() {
    for (method_path, path, body) in [
        (
            "POST /dictations",
            "/dictations",
            json!({"source": "Farcaster"}),
        ),
        (
            "POST /dictations/7/finish",
            "/dictations/7/finish",
            Value::Null,
        ),
    ] {
        let mock = MockHex::start(vec![(method_path, RESET_CONNECTION, Value::Null)]);
        let error = mock
            .endpoint
            .request("POST", path, Some("recording-token"), body)
            .unwrap_err();
        assert!(error.contains(method_path), "{error}");
        assert!(error.contains("Read response"), "{error}");
        mock.server.join().unwrap();
        assert_eq!(mock.requests.try_iter().count(), 1);
    }
}
