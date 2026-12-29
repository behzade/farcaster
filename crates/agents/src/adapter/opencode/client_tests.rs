use crate::adapter::backend::RequestError;
use std::collections::VecDeque;

use serde_json::{Value, json};

use super::{
    client::OpenCodeClient,
    contract::{
        OpenCodeDelivery, OpenCodeFileInput, OpenCodeHttpMethod, OpenCodeHttpRequest,
        OpenCodeHttpResponse, OpenCodeHttpTransport,
    },
};

#[derive(Default)]
pub(super) struct FakeTransport {
    responses: VecDeque<OpenCodeHttpResponse>,
    pub(super) requests: Vec<OpenCodeHttpRequest>,
}

impl FakeTransport {
    pub(super) fn with_responses(
        responses: impl IntoIterator<Item = OpenCodeHttpResponse>,
    ) -> Self {
        Self {
            responses: responses.into_iter().collect(),
            requests: Vec::new(),
        }
    }
}

impl OpenCodeHttpTransport for FakeTransport {
    fn execute(
        &mut self,
        request: OpenCodeHttpRequest,
    ) -> Result<OpenCodeHttpResponse, RequestError> {
        self.requests.push(request);
        self.responses
            .pop_front()
            .ok_or_else(|| RequestError::Unconfirmed("missing fake OpenCode response".into()))
    }
}

pub(super) fn response(status: u16, body: Value) -> OpenCodeHttpResponse {
    OpenCodeHttpResponse {
        status,
        body: serde_json::to_vec(&body).expect("test JSON serializes"),
    }
}

fn body(request: &OpenCodeHttpRequest) -> Value {
    serde_json::from_slice(request.body.as_ref().expect("request has body"))
        .expect("request body is JSON")
}

fn prompt_error(error: super::contract::OpenCodePromptDispatchError) -> String {
    match error {
        super::contract::OpenCodePromptDispatchError::Unsent(error) => error.message,
        super::contract::OpenCodePromptDispatchError::Unknown(error) => error,
    }
}

#[test]
fn native_vertical_slice_preserves_session_and_prompt_features() -> Result<(), String> {
    let session = json!({
        "data": {
            "id": "session/1",
            "location": {"directory": "/project"},
            "parentID": "parent-1",
            "title": "Work"
        }
    });
    let transport = FakeTransport::with_responses([
        response(200, session.clone()),
        response(200, session),
        response(
            200,
            json!({"data": {"id": "prompt-1", "sessionID": "session/1", "delivery": "queue"}}),
        ),
        response(200, json!({"interrupted": true})),
        response(204, Value::Null),
    ]);
    let mut client = OpenCodeClient::new(transport);

    let created = client.create_session("/project", Some("parent-1"), None)?;
    assert_eq!(created.parent_id.as_deref(), Some("parent-1"));
    assert_eq!(client.get_session("session/1")?.id, "session/1");
    let admission = client
        .prompt(
            "session/1",
            Some("msg_prompt-1"),
            Some("opencode-submission-1"),
            "inspect this",
            vec![OpenCodeFileInput {
                uri: "file:///tmp/image.png".into(),
                name: Some("image.png".into()),
                description: None,
            }],
            OpenCodeDelivery::Queue,
        )
        .map_err(prompt_error)?;
    assert_eq!(admission.session_id, "session/1");
    assert!(client.interrupt("session/1", false)?);
    client.delete_session("session/1")?;

    let transport = client.into_transport();
    assert_eq!(transport.requests[0].path, "/api/session");
    assert_eq!(
        body(&transport.requests[0]),
        json!({"location": {"directory": "/project"}, "parentID": "parent-1", "model": null})
    );
    assert_eq!(transport.requests[1].path, "/api/session/session%2F1");
    assert_eq!(
        body(&transport.requests[2]),
        json!({
            "id": "msg_prompt-1",
            "text": "inspect this",
            "files": [{"uri": "file:///tmp/image.png", "name": "image.png"}],
            "agents": [],
            "metadata": {"farcasterSubmissionId": "opencode-submission-1"},
            "delivery": "queue",
            "resume": true
        })
    );
    assert_eq!(
        transport.requests[3].path,
        "/api/session/session%2F1/interrupt?resume=false"
    );
    assert!(transport.requests[3].body.is_none());
    assert_eq!(transport.requests[4].method, OpenCodeHttpMethod::Delete);
    Ok(())
}

#[test]
fn steer_is_encoded_independently_from_queue() -> Result<(), String> {
    let transport = FakeTransport::with_responses([response(
        200,
        json!({"data": {"id": "prompt-1", "sessionID": "session-1", "delivery": "steer"}}),
    )]);
    let mut client = OpenCodeClient::new(transport);

    client
        .prompt(
            "session-1",
            Some("msg_prompt-1"),
            None,
            "more",
            Vec::new(),
            OpenCodeDelivery::Steer,
        )
        .map_err(prompt_error)?;

    assert_eq!(
        body(&client.into_transport().requests[0])["delivery"],
        "steer"
    );
    Ok(())
}

#[test]
fn slash_commands_use_native_endpoints_and_preserve_attachments() -> Result<(), String> {
    let mut client = OpenCodeClient::new(FakeTransport::with_responses([
        response(200, json!({"data":{"id":"compact-1"}})),
        response(204, Value::Null),
    ]));
    client
        .run_command("session/1", "compact", "", vec![])
        .map_err(prompt_error)?;
    client
        .run_command(
            "session/1",
            "review",
            "src/lib.rs  tests",
            vec![OpenCodeFileInput {
                uri: "data:image/png;base64,AQID".into(),
                name: Some("image-1".into()),
                description: None,
            }],
        )
        .map_err(prompt_error)?;
    let requests = client.into_transport().requests;
    assert_eq!(requests[0].path, "/api/session/session%2F1/compact");
    assert_eq!(body(&requests[0]), json!({}));
    assert_eq!(requests[1].path, "/api/session/session%2F1/command");
    assert_eq!(
        body(&requests[1]),
        json!({
            "command":"review", "text":"src/lib.rs  tests", "delivery":"queue", "agents":[],
            "files":[{"uri":"data:image/png;base64,AQID", "name":"image-1"}]
        })
    );
    Ok(())
}

#[test]
fn deletion_holds_network_failures_but_releases_proven_refusals() {
    let transport = super::transport::OpenCodeTcpTransport::new(
        url::Url::parse("http://127.0.0.1:0").unwrap(),
        "user",
        "token",
    )
    .unwrap();
    let mut client = OpenCodeClient::new(transport);
    assert!(matches!(
        client.delete_session_checked("session"),
        Err(RequestError::Refused(_))
    ));
    for (status, unknown) in [(403, false), (408, true), (502, true)] {
        let mut client = OpenCodeClient::new(FakeTransport::with_responses([response(
            status,
            Value::Null,
        )]));
        let error = client.delete_session_checked("session").unwrap_err();
        assert_eq!(matches!(error, RequestError::Unconfirmed(_)), unknown);
    }
}

#[test]
fn command_failures_distinguish_rejection_from_uncertain_execution() {
    for (status, reason) in [
        (400, Some(crate::RejectionReason::Other)),
        (401, Some(crate::RejectionReason::Authentication)),
        (403, Some(crate::RejectionReason::Permission)),
        (404, Some(crate::RejectionReason::Other)),
        (500, None),
    ] {
        let mut client = OpenCodeClient::new(FakeTransport::with_responses([response(
            status,
            json!({"_tag":"CommandExecutionError", "message":"auth config access failed"}),
        )]));
        let error = client
            .run_command("session-1", "review", "", vec![])
            .expect_err("failure");
        match error {
            super::contract::OpenCodePromptDispatchError::Unsent(rejection) => {
                assert_eq!(Some(rejection.reason), reason)
            }
            super::contract::OpenCodePromptDispatchError::Unknown(_) => assert_eq!(reason, None),
        }
    }
}

#[test]
fn prompt_only_rejects_receipts_that_prove_no_admission() {
    for (response, unknown) in [
        (
            response(409, json!({"_tag":"Conflict","message":"busy"})),
            false,
        ),
        (
            response(500, json!({"_tag":"Internal","message":"failed"})),
            true,
        ),
        (
            response(200, json!({"data": {"id": "missing-fields"}})),
            true,
        ),
    ] {
        let mut client = OpenCodeClient::new(FakeTransport::with_responses([response]));
        let error = client
            .prompt(
                "session-1",
                Some("msg_prompt-1"),
                None,
                "work",
                Vec::new(),
                OpenCodeDelivery::Queue,
            )
            .expect_err("prompt should fail");
        assert_eq!(
            matches!(
                error,
                super::contract::OpenCodePromptDispatchError::Unknown(_)
            ),
            unknown
        );
    }
}

#[test]
fn apply_steering_uses_resume_query_and_reports_idle() -> Result<(), String> {
    for interrupted in [true, false] {
        let transport =
            FakeTransport::with_responses([response(200, json!({"interrupted": interrupted}))]);
        let mut client = OpenCodeClient::new(transport);
        assert_eq!(client.interrupt("session/1", true)?, interrupted);
        let requests = client.into_transport().requests;
        assert_eq!(requests[0].method, OpenCodeHttpMethod::Post);
        assert_eq!(
            requests[0].path,
            "/api/session/session%2F1/interrupt?resume=true"
        );
        assert!(requests[0].body.is_none());
    }
    Ok(())
}

#[test]
fn promoting_followup_patches_inbox_delivery_and_preserves_conflicts() -> Result<(), String> {
    let transport = FakeTransport::with_responses([
        response(204, Value::Null),
        response(409, json!({"message":"already delivered"})),
        response(404, json!({"message":"not found"})),
    ]);
    let mut client = OpenCodeClient::new(transport);
    assert!(client.steer_inbox("session/1", "input/1")?);
    assert!(!client.steer_inbox("session/1", "input/1")?);
    assert!(client.steer_inbox("session/1", "missing").is_err());
    for request in client.into_transport().requests {
        assert_eq!(request.method, OpenCodeHttpMethod::Patch);
        assert!(matches!(
            request.path.as_str(),
            "/api/session/session%2F1/inbox/input%2F1" | "/api/session/session%2F1/inbox/missing"
        ));
        assert_eq!(body(&request), json!({"delivery":"steer"}));
    }
    Ok(())
}

#[test]
fn model_selection_omits_an_unset_variant() -> Result<(), String> {
    let session = json!({
        "data": {
            "id": "session-1",
            "location": {"directory": "/project"}
        }
    });
    let transport = FakeTransport::with_responses([
        response(200, session),
        response(204, Value::Null),
        response(204, Value::Null),
    ]);
    let mut client = OpenCodeClient::new(transport);

    client.create_session("/project", None, Some(("openai", "gpt-5", None)))?;
    client.select_model("session-1", "openai", "gpt-5", None)?;
    client.select_model("session-1", "openai", "gpt-5", Some("high"))?;

    let requests = client.into_transport().requests;
    assert_eq!(
        body(&requests[0])["model"],
        json!({"providerID": "openai", "id": "gpt-5"})
    );
    assert_eq!(
        body(&requests[1])["model"],
        json!({"providerID": "openai", "id": "gpt-5"})
    );
    assert_eq!(
        body(&requests[2])["model"],
        json!({"providerID": "openai", "id": "gpt-5", "variant": "high"})
    );
    Ok(())
}

#[test]
fn permission_replies_use_requested_session() -> Result<(), String> {
    let transport = FakeTransport::with_responses([response(204, Value::Null)]);
    let mut client = OpenCodeClient::new(transport);

    client.reply_permission("child/1", "permission/1", "once")?;

    let transport = client.into_transport();
    let request = &transport.requests[0];
    assert_eq!(request.method, OpenCodeHttpMethod::Post);
    assert_eq!(
        request.path,
        "/api/session/child%2F1/permission/permission%2F1/reply"
    );
    assert_eq!(body(request), json!({"decision": "once"}));
    Ok(())
}

#[test]
fn api_errors_preserve_status_tag_and_message() {
    let transport = FakeTransport::with_responses([response(
        409,
        json!({"_tag": "SessionBusy", "message": "already running"}),
    )]);
    let mut client = OpenCodeClient::new(transport);

    let error = client
        .get_session("session-1")
        .expect_err("request should fail");
    assert_eq!(
        error,
        "OpenCode API error 409 (SessionBusy): already running"
    );
}

#[test]
fn session_messages_follow_cursor_next_without_repeating_order() -> Result<(), String> {
    let mut client = OpenCodeClient::new(FakeTransport::with_responses([
        response(
            200,
            json!({
                "data": [{"id": "msg_a", "role": "user"}, {"id": "msg_b", "role": "assistant"}],
                "cursor": {"next": "page-2"}
            }),
        ),
        response(
            200,
            json!({
                "data": [{"id": "msg_b", "role": "assistant"}, {"id": "msg_c", "role": "user"}],
                "cursor": {}
            }),
        ),
    ]));

    let messages = client.session_messages("session/1")?;
    assert_eq!(
        messages,
        json!([
            {"id": "msg_a", "role": "user"},
            {"id": "msg_b", "role": "assistant"},
            {"id": "msg_c", "role": "user"}
        ])
    );

    let requests = client.into_transport().requests;
    assert_eq!(
        requests[0].path,
        "/api/session/session%2F1/message?limit=200&order=asc"
    );
    assert_eq!(
        requests[1].path,
        "/api/session/session%2F1/message?limit=200&cursor=page-2"
    );
    assert!(!requests[1].path.contains("order="));
    Ok(())
}

#[test]
fn session_messages_stop_on_a_single_page_without_cursor() -> Result<(), String> {
    let mut client = OpenCodeClient::new(FakeTransport::with_responses([response(
        200,
        json!({"data": [{"id": "msg_a"}]}),
    )]));

    assert_eq!(
        client.session_messages("session-1")?,
        json!([{"id": "msg_a"}])
    );
    assert_eq!(client.into_transport().requests.len(), 1);
    Ok(())
}

#[test]
fn session_messages_reject_a_repeated_cursor() {
    let mut client = OpenCodeClient::new(FakeTransport::with_responses([
        response(
            200,
            json!({"data": [{"id": "msg_a"}], "cursor": {"next": "loop"}}),
        ),
        response(
            200,
            json!({"data": [{"id": "msg_b"}], "cursor": {"next": "loop"}}),
        ),
    ]));

    let error = client
        .session_messages("session-1")
        .expect_err("repeated cursor");
    assert_eq!(error, "OpenCode session history cursor repeated");
}
