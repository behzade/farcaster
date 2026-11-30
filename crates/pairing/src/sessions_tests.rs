use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn file_upload_preserves_binary_data_and_rejects_oversize_files() {
    let bytes = [0, 0xff, 0x81, 0x02];
    let file = FileUpload::new("trace.zip", &bytes).unwrap();
    let wire = serde_json::to_vec(&file).unwrap();
    let parsed: FileUpload = serde_json::from_slice(&wire).unwrap();
    assert_eq!(parsed.name(), "trace.zip");
    assert_eq!(parsed.bytes().unwrap(), bytes);
    assert!(FileUpload::new("oversized", &vec![0; MAX_FILE_BYTES + 1]).is_none());
}

fn jpeg_payload(length: usize) -> Vec<u8> {
    let mut bytes = vec![42; length];
    bytes[..2].copy_from_slice(&[0xff, 0xd8]);
    bytes[length - 2..].copy_from_slice(&[0xff, 0xd9]);
    bytes
}

#[test]
fn image_attachment_rejects_invalid_or_oversize_data() {
    assert!(ImageAttachment::jpeg(b"not a jpeg").is_none());
    assert!(ImageAttachment::jpeg(&jpeg_payload(MAX_IMAGE_BYTES + 1)).is_none());
    let bytes = jpeg_payload(MAX_IMAGE_BYTES);
    let attachment = ImageAttachment::jpeg(&bytes).unwrap();
    assert_eq!(attachment.bytes().unwrap(), bytes);
    let invalid: ImageAttachment = serde_json::from_str(r#""invalid base64""#).unwrap();
    assert!(invalid.bytes().is_none());
}

#[test]
fn oversized_history_pages_keep_a_contiguous_suffix() {
    let mut conversation = farcaster_conversation::ConversationState::default();
    conversation.push_extension_notice("X".repeat(MAX_RESPONSE_BYTES / 2));
    let mut latest = conversation.items[0].clone();
    Arc::make_mut(&mut latest).text = "Y".repeat(MAX_RESPONSE_BYTES / 2);
    let page = Transcript {
        context_percent: None,
        first: 18,
        total: 26,
        rows: vec![conversation.items[0].clone(), latest],
        running: false,
        steering: Vec::new(),
        queued: Vec::new(),
    };
    let response = page.into_response(None).unwrap();
    assert!(serde_json::to_vec(&response).unwrap().len() <= MAX_RESPONSE_BYTES);
    let Response::Transcript { revision, page } = response else {
        panic!("expected transcript")
    };
    assert_eq!((page.first, page.total, page.rows.len()), (19, 26, 1));
    assert!(page.rows[0].text.starts_with('Y'));
    assert!(matches!(
        page.into_response(Some(revision)).unwrap(),
        Response::Current
    ));
}

#[test]
fn an_individually_oversized_row_preserves_the_history_index() {
    let mut conversation = farcaster_conversation::ConversationState::default();
    conversation.push_extension_notice("X".repeat(MAX_RESPONSE_BYTES));
    let response = Transcript {
        context_percent: None,
        first: 18,
        total: 26,
        rows: vec![conversation.items[0].clone()],
        running: false,
        steering: Vec::new(),
        queued: Vec::new(),
    }
    .into_response(None)
    .unwrap();
    assert!(serde_json::to_vec(&response).unwrap().len() <= MAX_RESPONSE_BYTES);
    let Response::Transcript { page, .. } = response else {
        panic!("expected transcript")
    };
    assert_eq!((page.first, page.total, page.rows.len()), (18, 26, 1));
    assert_eq!(
        page.rows[0].text,
        "Full output is available on the paired device."
    );
}

#[tokio::test]
async fn session_rpc_rejects_unpaired_keys_and_carries_authenticated_actions() {
    let server = DeviceKey::generate();
    let server_id = server.public();
    let phone = DeviceKey::generate();
    let phone_id = phone.public();
    let approved = Arc::new(AtomicBool::new(true));
    let allow = approved.clone();
    let voice_entered = Arc::new(tokio::sync::Notify::new());
    let voice_release = Arc::new(tokio::sync::Notify::new());
    let entered = voice_entered.clone();
    let release = voice_release.clone();
    let (ready, address) = tokio::sync::oneshot::channel();
    let host = tokio::spawn(serve(
        server,
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0),
        move |address| {
            let _ = ready.send(address);
        },
        move |peer| peer == phone_id && allow.load(Ordering::Relaxed),
        move |peer, request| {
            let entered = entered.clone();
            let release = release.clone();
            async move {
                assert_eq!(peer, phone_id);
                match request {
                    Request::Catalog { query, offset } => {
                        assert_eq!((query.as_str(), offset), ("farcaster", 0));
                        Response::Catalog {
                            machine_name: String::new(),
                            sessions: vec![],
                            more: false,
                        }
                    }
                    Request::Transcript {
                        session: 9,
                        before: None,
                        revision: Some(12),
                    } => Response::Current,
                    Request::Transcript {
                        session: 9,
                        before: Some(1),
                        revision: None,
                    } => {
                        let mut conversation = farcaster_conversation::ConversationState::default();
                        conversation.push_extension_notice("Actual transcript row".to_owned());
                        Response::Transcript {
                            revision: 12,
                            page: Transcript {
                                context_percent: None,
                                first: 0,
                                total: 2,
                                rows: conversation.items.iter().cloned().collect(),
                                running: true,
                                steering: vec![],
                                queued: vec!["Review this".to_owned()],
                            },
                        }
                    }
                    Request::Prompt {
                        session: 9,
                        mode: Delivery::Queue | Delivery::Steer,
                        text,
                        ..
                    } => {
                        assert!(matches!(
                            text.as_str(),
                            "Review this" | "Fixture transcription"
                        ));
                        Response::Submitted
                    }
                    Request::Dictate { pcm } if pcm.is_empty() => Response::DictationReady,
                    Request::Dictate { pcm } => {
                        let audio = decode_dictation(&pcm).unwrap();
                        assert_eq!(audio.len(), 80_000);
                        assert!(audio.chunks_exact(4).all(|chunk| chunk == [1, 2, 3, 4]));
                        entered.notify_one();
                        release.notified().await;
                        Response::Dictated {
                            text: "Fixture transcription".to_owned(),
                        }
                    }
                    Request::StartChat { from, text, .. } => {
                        assert_eq!((from, text.as_str()), (9, "Start a chat"));
                        Response::ChatStarted {
                            session: Session {
                                draft: false,
                                id: 12,
                                title: text,
                                project: "farcaster".to_owned(),
                                backend: "test".to_owned(),
                                preview: String::new(),
                                running: true,
                            },
                        }
                    }
                    Request::ImagePrompt {
                        session: 9,
                        mode: Delivery::Queue,
                        text,
                        new_chat: false,
                        image,
                        ..
                    } => {
                        assert!(text.is_empty());
                        assert_eq!(image.bytes().unwrap(), jpeg_payload(320 * 1024));
                        Response::Submitted
                    }
                    Request::FilePrompt {
                        session: 9,
                        mode: Delivery::Queue,
                        text,
                        new_chat: false,
                        file,
                        ..
                    } => {
                        assert!(text.is_empty());
                        assert_eq!(file.name(), "trace.zip");
                        assert_eq!(file.bytes().unwrap(), [0, 0xff].repeat(300 * 1024));
                        Response::Submitted
                    }
                    _ => panic!("unexpected test request"),
                }
            }
        },
    ));
    let address = address.await.unwrap();
    let peer = Peer::new(server_id, address).unwrap();
    let catalog = || Request::Catalog {
        query: "farcaster".to_owned(),
        offset: 0,
    };
    let stranger = Client::connect(DeviceKey::generate(), &peer).await.unwrap();
    assert!(stranger.request(catalog()).await.is_err());
    let client = Client::connect(phone, &peer).await.unwrap();
    assert!(matches!(
        client.request(catalog()).await.unwrap(),
        Response::Catalog { .. }
    ));
    assert!(matches!(
        client
            .request(Request::Transcript {
                session: 9,
                before: None,
                revision: Some(12)
            })
            .await
            .unwrap(),
        Response::Current
    ));
    let Response::Transcript { revision, page } = client
        .request(Request::Transcript {
            session: 9,
            before: Some(1),
            revision: None,
        })
        .await
        .unwrap()
    else {
        panic!("expected transcript page");
    };
    assert_eq!((revision, page.first, page.total), (12, 0, 2));
    assert_eq!(page.rows[0].text, "Actual transcript row");
    assert_eq!(page.queued, ["Review this"]);
    for mode in [Delivery::Steer, Delivery::Queue] {
        assert!(matches!(
            client
                .request(Request::Prompt {
                    session: 9,
                    mode,
                    id: submission_id().unwrap(),
                    text: "Review this".to_owned()
                })
                .await
                .unwrap(),
            Response::Submitted
        ));
    }
    assert!(matches!(
        client.request(Request::dictation_probe()).await.unwrap(),
        Response::DictationReady
    ));
    assert!(matches!(
        client
            .request(Request::ImagePrompt {
                session: 9,
                id: submission_id().unwrap(),
                mode: Delivery::Queue,
                text: String::new(),
                new_chat: false,
                image: ImageAttachment::jpeg(&jpeg_payload(320 * 1024)).unwrap(),
            })
            .await
            .unwrap(),
        Response::Submitted
    ));
    assert!(matches!(
        client
            .request(Request::FilePrompt {
                session: 9,
                id: submission_id().unwrap(),
                mode: Delivery::Queue,
                text: String::new(),
                new_chat: false,
                file: FileUpload::new("trace.zip", &[0, 0xff].repeat(300 * 1024)).unwrap(),
            })
            .await
            .unwrap(),
        Response::Submitted
    ));
    let clip = [1, 2, 3, 4].repeat(20_000); // 2.5 seconds of 16 kHz mono PCM.
    let (voice, during_voice) =
        tokio::join!(client.request(Request::dictation(&clip).unwrap()), async {
            timeout(Duration::from_secs(5), voice_entered.notified())
                .await
                .unwrap();
            let result = timeout(
                Duration::from_secs(5),
                client.request(Request::Transcript {
                    session: 9,
                    before: None,
                    revision: Some(12),
                }),
            )
            .await;
            voice_release.notify_one();
            result
        });
    assert!(matches!(during_voice, Ok(Ok(Response::Current))));
    let Response::Dictated { text } = voice.unwrap() else {
        panic!("expected full-clip transcription");
    };
    assert_eq!(text, "Fixture transcription");
    assert!(matches!(
        client
            .request(Request::Prompt {
                session: 9,
                id: submission_id().unwrap(),
                mode: Delivery::Queue,
                text,
            })
            .await
            .unwrap(),
        Response::Submitted
    ));
    assert!(matches!(
        client.request(Request::StartChat {
            from: 9, id: submission_id().unwrap(), text: "Start a chat".to_owned(),
        }).await.unwrap(),
        Response::ChatStarted { session } if session.id == 12
    ));

    approved.store(false, Ordering::Relaxed);
    assert!(client.request(catalog()).await.is_err());
    host.abort();
}

#[test]
fn full_voice_part_fits_the_wire_and_round_trips() {
    let audio = vec![42; VOICE_PART_BYTES];
    let request = Request::voice_part([7; 16], 17, &audio).unwrap();
    let length = serde_json::to_vec(&request).unwrap().len();
    assert!(length <= request.wire_limit() && length <= MAX_WIRE_REQUEST_BYTES);
    let Request::SaveVoicePart { pcm, index: 17, .. } = request else {
        panic!("expected dictation")
    };
    assert_eq!(decode_dictation(&pcm).unwrap(), audio);
    assert!(Request::voice_part([7; 16], 18, &vec![0; VOICE_PART_BYTES + 2]).is_err());
}

#[tokio::test]
async fn discovery_answers_only_for_its_own_machine_identity() {
    let id = DeviceKey::generate().public();
    let socket = tokio::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let SocketAddr::V4(address) = socket.local_addr().unwrap() else {
        unreachable!()
    };
    let server = tokio::spawn(answer_discovery(socket, id));
    assert_eq!(
        discover_address(id, address).await.unwrap(),
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, SESSION_PORT)
    );
    assert!(
        timeout(
            Duration::from_millis(150),
            discover_address(DeviceKey::generate().public(), address)
        )
        .await
        .is_err()
    );
    server.abort();
}

#[test]
fn context_changes_invalidate_a_transcript_revision_and_old_pages_still_load() {
    let mut page: Transcript = serde_json::from_value(serde_json::json!({
        "first":0,"total":0,"running":false,"rows":[],"steering":[],"queued":[]
    }))
    .unwrap();
    assert_eq!(page.context_percent, None);
    page.context_percent = Some(42);
    let Response::Transcript { mut page, revision } = page.into_response(None).unwrap() else {
        unreachable!()
    };
    page.context_percent = Some(43);
    assert!(matches!(
        page.into_response(Some(revision)).unwrap(),
        Response::Transcript { .. }
    ));
}
