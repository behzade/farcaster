use super::*;
use crate::Backend;

#[test]
fn frames_are_bounded_individually_before_parsing() {
    futures::executor::block_on(async {
        let mut reader = futures::io::Cursor::new(b"abc\nxyz\n");
        assert_eq!(
            read_frame(&mut reader, 4)
                .await
                .expect("test operation should succeed"),
            Some("abc".into())
        );
        assert_eq!(
            read_frame(&mut reader, 4)
                .await
                .expect("test operation should succeed"),
            Some("xyz".into())
        );
        assert_eq!(
            read_frame(&mut reader, 4)
                .await
                .expect("test operation should succeed"),
            None
        );
        for bytes in [b"abcde".as_slice(), b"abcde\n".as_slice()] {
            let mut reader = BufReader::with_capacity(2, futures::io::Cursor::new(bytes));
            assert_eq!(
                read_frame(&mut reader, 4)
                    .await
                    .expect_err("invalid test input must fail")
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
    });
}

#[test]
fn frames_preserve_unicode_and_accept_crlf() {
    futures::executor::block_on(async {
        let mut reader =
            BufReader::with_capacity(1, futures::io::Cursor::new("سلام\r\nlast".as_bytes()));
        assert_eq!(
            read_frame(&mut reader, 32)
                .await
                .expect("test operation should succeed"),
            Some("سلام".into())
        );
        assert_eq!(
            read_frame(&mut reader, 32)
                .await
                .expect("test operation should succeed"),
            Some("last".into())
        );
    });
}

#[cfg(unix)]
mod exchange {
    use super::*;
    use std::{
        io::{BufRead as _, Write as _},
        os::unix::net::UnixStream,
    };

    const PROFILE: AcpProfile = AcpProfile {
        backend: Backend::Cursor,
        name: "Example ACP",
        command: "example",
        path_environment: "EXAMPLE_ACP_PATH",
        arguments: &["acp"],
        auth_method: Some("login"),
        force_argument: None,
        resume_method: "session/load",
        permission_modes: None,
    };

    struct Peer(std::io::BufReader<UnixStream>);

    impl Peer {
        fn read(&mut self) -> Value {
            let mut line = String::new();
            assert!(
                self.0
                    .read_line(&mut line)
                    .expect("test operation should succeed")
                    > 0
            );
            serde_json::from_str(&line).expect("test operation should succeed")
        }

        fn write(&mut self, value: Value) {
            writeln!(self.0.get_mut(), "{value}").expect("test operation should succeed");
            self.0
                .get_mut()
                .flush()
                .expect("test operation should succeed");
        }

        fn reply(&mut self, request: &Value, result: Value) {
            self.write(json!({"jsonrpc":"2.0", "id":request["id"], "result":result}));
        }

        fn initialize(&mut self) {
            let request = self.read();
            assert_eq!(request["method"], "initialize");
            assert_eq!(request["params"]["clientCapabilities"]["terminal"], false);
            assert_eq!(
                request["params"]["clientCapabilities"]["elicitation"],
                json!({"form":{}})
            );
            self.reply(
                &request,
                json!({
                    "protocolVersion":1, "agentCapabilities":{"loadSession":true},
                    "authMethods":[{"id":"login", "name":"Login"}]
                }),
            );
            let request = self.read();
            assert_eq!(request["method"], "authenticate");
            assert_eq!(request["params"]["methodId"], "login");
            self.reply(&request, json!({}));
        }
    }

    fn connect(run: impl FnOnce(Peer) + Send + 'static) -> (AcpConnection, thread::JoinHandle<()>) {
        let (client, peer) = UnixStream::pair().expect("test operation should succeed");
        peer.set_read_timeout(Some(Duration::from_secs(3)))
            .expect("test operation should succeed");
        peer.set_write_timeout(Some(Duration::from_secs(3)))
            .expect("test operation should succeed");
        let connection = AcpConnection::new(
            blocking::Unblock::new(client.try_clone().expect("test operation should succeed")),
            blocking::Unblock::new(client),
            None,
        )
        .expect("test operation should succeed");
        let peer = thread::spawn(move || run(Peer(std::io::BufReader::new(peer))));
        (connection, peer)
    }

    fn next(connection: &AcpConnection) -> Result<AcpInbound, String> {
        connection
            .incoming
            .recv_timeout(Duration::from_secs(3))
            .expect("test operation should succeed")
    }

    #[test]
    fn sdk_authenticates_and_preserves_replay_before_load_response() {
        let (mut connection, peer) = connect(|mut peer| {
            peer.initialize();
            let request = peer.read();
            assert_eq!(request["method"], "session/load");
            peer.write(
                json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                    "sessionId":"one", "update":{"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text", "text":"history"}, "cursorExtra":42}
                }}),
            );
            peer.reply(
                &request,
                json!({"sessionId":"one", "cursorExtra":"retained"}),
            );
            assert_eq!(peer.read()["method"], "session/cancel");
        });
        assert_eq!(
            connection
                .initialize(&PROFILE)
                .expect("test operation should succeed")["protocolVersion"],
            1
        );
        let result = connection
            .request_blocking(
                "session/load",
                json!({"sessionId":"one", "cwd":"/project", "mcpServers":[]}),
            )
            .expect("test operation should succeed");
        assert_eq!(result["cursorExtra"], "retained");
        let replay = connection
            .drain_queued()
            .expect("test operation should succeed");
        assert_eq!(replay.len(), 1);
        assert!(
            matches!(&replay[0], AcpInbound::Notification {params,..} if params["update"]["cursorExtra"] == 42)
        );
        connection
            .notify("session/cancel", json!({"sessionId":"one"}))
            .expect("test operation should succeed");
        peer.join().expect("test operation should succeed");
    }

    #[test]
    fn mcp_confirmation_native_transport_preserves_all_choices() {
        for (choice, cancel, action, persistence) in [
            ("Allow for this session", false, "accept", Some("session")),
            ("Always allow", false, "accept", Some("always")),
            ("Decline", false, "decline", None),
            ("Always allow", true, "cancel", None),
        ] {
            let (finish, finished) = mpsc::channel();
            let (connection, peer) = connect(move |mut peer| {
                peer.initialize();
                let prompt = peer.read();
                peer.write(json!({"jsonrpc":"2.0","id":"desktop-approval","method":"elicitation/create","params":{
                    "sessionId":"one","mode":"form","message":"Allow desktop access?",
                    "requestedSchema":{"type":"object","properties":{}}, "_meta":{"persist":["session","always"]}
                }}));
                let answer = peer.read();
                assert_eq!(answer["id"], "desktop-approval");
                assert_eq!(answer["result"]["action"], action);
                assert_eq!(
                    answer["result"].get("_meta"),
                    persistence
                        .map(|persist| json!({"persist":persist}))
                        .as_ref()
                );
                assert_eq!(
                    answer["result"]["content"],
                    if action == "accept" {
                        json!({})
                    } else {
                        Value::Null
                    }
                );
                peer.reply(&prompt, json!({"stopReason":"end_turn"}));
                finished
                    .recv_timeout(Duration::from_secs(3))
                    .expect("release test peer");
            });
            connection.initialize(&PROFILE).expect("initialize");
            let prompt = connection
                .send_request("session/prompt", json!({"sessionId":"one","prompt":[]}))
                .expect("prompt");
            let AcpInbound::AgentRequest { id, method, params } =
                next(&connection).expect("request")
            else {
                panic!("missing native confirmation")
            };
            assert_eq!(method, "elicitation/create");
            assert_eq!(
                params["requestedSchema"],
                json!({"type":"object","properties":{}})
            );
            connection
                .respond(
                    &id,
                    crate::adapter::mcp_confirmation::Confirmation::parse("test", &params)
                        .expect("confirmation")
                        .reply(Some(choice), cancel),
                )
                .expect("reply");
            assert!(
                matches!(next(&connection).expect("result"),AcpInbound::Response {id,..} if id == prompt)
            );
            finish.send(()).expect("finish");
            peer.join().expect("native peer");
        }
    }

    #[test]
    fn pending_permission_does_not_block_updates_and_native_ids_survive() {
        let (finish, finished) = mpsc::channel();
        let (connection, peer) = connect(move |mut peer| {
            peer.initialize();
            let prompt = peer.read();
            peer.write(json!({"jsonrpc":"2.0", "id":"approve-7", "method":"session/request_permission", "params":{
                "sessionId":"one", "toolCall":{"toolCallId":"tool-1", "title":"Edit"},
                "options":[{"optionId":"allow-once-7", "name":"Allow", "kind":"allow_once"}]
            }}));
            peer.write(json!({"jsonrpc":"2.0", "method":"cursor/task", "params":{"extra":true}}));
            let answer = peer.read();
            assert_eq!(answer["id"], "approve-7");
            assert_eq!(answer["result"]["outcome"]["optionId"], "allow-once-7");
            peer.reply(&prompt, json!({"stopReason":"end_turn"}));
            finished
                .recv_timeout(Duration::from_secs(3))
                .expect("release ACP test peer");
        });
        connection
            .initialize(&PROFILE)
            .expect("test operation should succeed");
        let prompt_id = connection
            .send_request("session/prompt", json!({"sessionId":"one", "prompt":[]}))
            .expect("test operation should succeed");
        let AcpInbound::AgentRequest { id, method, .. } =
            next(&connection).expect("test operation should succeed")
        else {
            panic!("expected permission");
        };
        assert_eq!(method, "session/request_permission");
        assert!(
            matches!(next(&connection).expect("test operation should succeed"), AcpInbound::Notification {method,..} if method == "cursor/task")
        );
        connection
            .respond(
                &id,
                json!({"outcome":{"outcome":"selected", "optionId":"allow-once-7"}}),
            )
            .expect("test operation should succeed");
        assert!(
            matches!(next(&connection).expect("test operation should succeed"), AcpInbound::Response {id,..} if id == prompt_id)
        );
        finish.send(()).expect("release ACP test peer");
        peer.join().expect("test operation should succeed");
    }

    #[test]
    fn sdk_routes_errors_and_reports_eof() {
        let (finish, finished) = mpsc::channel();
        let (connection, peer) = connect(move |mut peer| {
            peer.initialize();
            for code in [-32602, -32000] {
                let request = peer.read();
                peer.write(json!({"jsonrpc":"2.0", "id":request["id"], "error":{"code":code, "message":"request denied"}}));
            }
            finished
                .recv_timeout(Duration::from_secs(3))
                .expect("release ACP error peer");
        });
        connection
            .initialize(&PROFILE)
            .expect("test operation should succeed");
        for reason in [
            crate::RejectionReason::Other,
            crate::RejectionReason::Authentication,
        ] {
            let id = connection
                .send_request(
                    "session/set_config_option",
                    json!({"sessionId":"one", "configId":"model", "value":"missing"}),
                )
                .expect("test operation should succeed");
            assert!(
                matches!(next(&connection).expect("test operation should succeed"), AcpInbound::Error {id: response_id, rejection} if response_id == id && rejection.message.contains("request denied") && rejection.reason == reason)
            );
        }
        finish.send(()).expect("release ACP error peer");
        assert!(next(&connection).is_err());
        peer.join().expect("test operation should succeed");
    }

    #[test]
    fn startup_updates_can_be_inspected_then_delivered_live() {
        let (mut connection, peer) = connect(|mut peer| {
            peer.initialize();
            let request = peer.read();
            peer.write(
                json!({"jsonrpc":"2.0", "method":"session/update", "params":{
                    "sessionId":"one", "update":{"sessionUpdate":"available_commands_update",
                    "availableCommands":[{"name":"review", "description":"Review changes"}]}
                }}),
            );
            peer.reply(&request, json!({"sessionId":"one"}));
            assert_eq!(peer.read()["method"], "session/cancel");
        });
        connection
            .initialize(&PROFILE)
            .expect("test operation should succeed");
        connection
            .request_blocking("session/new", json!({"cwd":"/project", "mcpServers":[]}))
            .expect("test operation should succeed");
        let queued = connection
            .drain_queued()
            .expect("test operation should succeed");
        assert_eq!(queued.len(), 1);
        assert!(super::super::super::translate::commands_from_update(&queued[0], "one").is_some());
        connection.restore_queued(queued);
        assert!(matches!(
            connection.poll(),
            Some(Ok(AcpInbound::Notification { .. }))
        ));
        assert!(connection.poll().is_none());
        connection
            .notify("session/cancel", json!({"sessionId":"one"}))
            .expect("test operation should succeed");
        peer.join().expect("test operation should succeed");
    }

    #[test]
    fn deletion_holds_missing_sources_and_lost_replies() {
        let (connection, peer) = connect(|mut peer| {
            peer.initialize();
            for (code, message) in [(-32000, "sign in"), (-32002, "missing session")] {
                let request = peer.read();
                peer.write(json!({"jsonrpc":"2.0","id":request["id"],"error":{"code":code,"message":message}}));
            }
            let _ = peer.read();
        });
        connection
            .initialize(&PROFILE)
            .expect("test operation should succeed");
        let delete = || connection.request_checked("session/delete", json!({"sessionId":"one"}));
        assert!(matches!(delete(), Err(RequestError::Refused(_))));
        assert!(
            matches!(delete(), Err(RequestError::Unconfirmed(_))),
            "missing source"
        );
        assert!(
            matches!(delete(), Err(RequestError::Unconfirmed(_))),
            "lost reply"
        );
        peer.join().expect("test operation should succeed");
    }
}
