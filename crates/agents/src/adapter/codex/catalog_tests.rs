use super::*;
use crate::Backend;

#[test]
fn ordinary_fork_has_provenance_without_worker_ownership() -> Result<(), String> {
    let project = std::env::current_dir().map_err(|error| error.to_string())?;
    let fork = summary(
        &project,
        &json!({
            "id": "fork", "cwd": project, "source": "vscode", "parentThreadId": "source"
        }),
        false,
    )?
    .ok_or("fork")?;
    assert_eq!(fork.forked_from.as_deref(), Some("source"));
    assert!(fork.parent_session.is_none());
    let unknown = summary(
        &project,
        &json!({
            "id": "unknown", "cwd": project, "parentThreadId": "source"
        }),
        false,
    )?
    .ok_or("unknown session")?;
    assert_eq!(unknown.parent_session.as_deref(), Some("source"));
    assert!(unknown.forked_from.is_none());
    Ok(())
}

#[cfg(unix)]
#[test]
fn profile_history_and_rename_launch_in_requested_project() -> Result<(), String> {
    use crate::adapter::backend::BackendAdapter;
    use std::os::unix::fs::PermissionsExt;

    let project = tempfile::tempdir().map_err(|error| error.to_string())?;
    let bin = project.path().join("bin");
    std::fs::create_dir(&bin).map_err(|error| error.to_string())?;
    std::fs::write(project.path().join("project-marker"), "").map_err(|error| error.to_string())?;
    let executable = bin.join("codex-fixture");
    std::fs::write(
        &executable,
        r#"#!/bin/sh
test "$1" = app-server && test "$2" = --stdio && test -f project-marker || exit 1
IFS= read -r request || exit 1
printf '%s\n' '{"id":1,"result":{"userAgent":"fixture","codexHome":"/nonexistent-farcaster-codex-profile-history","platformFamily":"unix","platformOs":"linux"}}'
IFS= read -r notification || exit 1
IFS= read -r request || exit 1
case "$request" in
  *'"method":"thread/read"'*) printf '%s\n' '{"id":2,"result":{"thread":{"turns":[{"items":[{"type":"agentMessage","text":"project history"}]}]}}}' ;;
  *'"method":"thread/name/set"'*) printf '%s\n' '{"id":2,"result":{}}' ;;
  *) exit 1 ;;
esac
"#,
    )
    .map_err(|error| error.to_string())?;
    let mut permissions = std::fs::metadata(&executable)
        .map_err(|error| error.to_string())?
        .permissions();
    permissions.set_mode(0o700);
    std::fs::set_permissions(&executable, permissions).map_err(|error| error.to_string())?;

    let profile = crate::HarnessProfile {
        id: uuid::Uuid::new_v4().to_string(),
        name: "project Codex".into(),
        backend: Backend::Codex,
        executable: "bin/codex-fixture".into(),
        data_directory: Some(project.path().join("codex-home")),
    };
    let profiles = std::sync::Arc::new(crate::HarnessProfiles::default());
    profiles.replace(vec![profile.clone()])?;
    let config = crate::AgentLaunchConfig {
        profiles,
        profile_id: Some(profile.id),
        ..crate::AgentLaunchConfig::default()
    };
    let path = project.path().join("locators/codex-cli/thread-1");
    let adapter = super::super::backend::CodexAdapter;
    let history = adapter.load_history_for_profile(&config, &path, project.path())?;
    assert_eq!(history.messages.len(), 1);
    assert_eq!(history.messages[0]["content"][0]["text"], "project history");
    adapter.rename_session(&config, project.path(), &path, "thread-1", "new name")?;
    Ok(())
}

#[test]
fn discovers_previewless_descendants_across_pages_without_duplicates() -> Result<(), String> {
    let home = tempfile::tempdir().map_err(|error| error.to_string())?;
    let database =
        Connection::open(home.path().join("state_5.sqlite")).map_err(|error| error.to_string())?;
    database.execute_batch(
        "CREATE TABLE threads (id TEXT PRIMARY KEY, model_provider TEXT, model TEXT, reasoning_effort TEXT);
         INSERT INTO threads VALUES ('child', 'openai', 'gpt-5.6-terra', 'xhigh');
         INSERT INTO threads VALUES ('nested', 'openai', NULL, NULL);",
    ).map_err(|error| error.to_string())?;
    let project = std::env::current_dir().map_err(|error| error.to_string())?;
    let root = json!({"id": "root", "cwd": project, "preview": "Review"});
    let child = json!({"id": "child", "cwd": project, "preview": "",
        "parentThreadId": "root", "status": {"type": "active"}});
    let nested = json!({"id": "nested", "cwd": project, "preview": "",
        "parentThreadId": "child"});
    let responses = [
        json!({"data": [root]}),
        json!({"data": []}),
        json!({"data": []}),
        json!({"data": []}),
        json!({"data": [child], "nextCursor": "page-2"}),
        json!({"data": [child, nested], "nextCursor": null}),
        json!({"data": [], "nextCursor": null}),
    ];
    let input = responses
        .into_iter()
        .enumerate()
        .map(|(index, result)| format!("{}\n", json!({"id": index + 1, "result": result})))
        .collect::<String>();
    let mut requests = Vec::new();
    let mut connection = CodexConnection::new(std::io::Cursor::new(input), &mut requests);
    let sessions = discover_with_client(&mut connection, home.path(), &project, "")?;
    assert_eq!(sessions.len(), 3);
    assert_eq!(sessions[1].parent_session.as_deref(), Some("root"));
    assert!(sessions[1].is_running);
    assert_eq!(
        sessions[1].model,
        Some(("openai".into(), "gpt-5.6-terra".into()))
    );
    assert_eq!(sessions[1].thinking_level.as_deref(), Some("xhigh"));
    assert!(sessions[0].model.is_none());
    assert!(sessions[2].model.is_none());
    assert_eq!(sessions[2].parent_session.as_deref(), Some("child"));
    let requests = String::from_utf8(requests)
        .expect("test operation should succeed")
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).expect("test operation should succeed"))
        .collect::<Vec<_>>();
    assert_eq!(requests[4]["params"]["ancestorThreadId"], "root");
    assert_eq!(requests[5]["params"]["cursor"], "page-2");
    assert_eq!(requests[6]["params"]["archived"], true);
    Ok(())
}

#[test]
fn native_child_history_keeps_identity_and_outcome() {
    let messages = history_messages(&json!({"type": "subAgentActivity", "id": "activity",
        "kind": "completed", "agentThreadId": "child", "agentPath": "/root/reviewer"}));
    assert_eq!(messages.len(), 2);
    assert_eq!(
        messages[0]["content"][0]["arguments"]["agentThreadId"],
        "child"
    );
    assert_eq!(
        messages[0]["content"][0]["toolMetadata"]["category"],
        "delegate"
    );
    assert_eq!(
        messages[1]["content"][0]["text"],
        "/root/reviewer completed"
    );
}

#[test]
fn owning_connection_supplies_child_status_when_catalog_reports_not_loaded() -> Result<(), String> {
    let project = std::env::current_dir().map_err(|error| error.to_string())?;
    let thread = json!({"id": "catalog-native-child", "cwd": project,
        "preview": "", "parentThreadId": "catalog-native-parent",
        "source": {"subAgent": {"thread_spawn": {"agent_path": "/root/reviewer"}}},
        "status": {"type": "notLoaded"}});
    for (kind, running) in [
        ("started", true),
        ("interacted", true),
        ("completed", false),
        ("interacted", false),
    ] {
        super::super::subagents::observe(
            "catalog-native-parent",
            &json!({
                "agentThreadId": "catalog-native-child", "kind": kind
            }),
        );
        let session = summary(&project, &thread, false)?.ok_or("child")?;
        assert_eq!(session.is_running, running);
        assert_eq!(session.title, "/root/reviewer");
    }
    super::super::subagents::forget_parent("catalog-native-parent");
    Ok(())
}

#[test]
fn translates_thread_metadata() -> Result<(), String> {
    let project = std::env::current_dir().map_err(|error| error.to_string())?;
    let value = json!({
        "id": "thread-1",
        "cwd": project,
        "name": "Fix tests",
        "preview": "Please fix tests",
        "createdAt": 1_790_337_600,
        "updatedAt": SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_secs(),
        "status": {"type": "active"},
        "tokenUsage": {"total": {"inputTokens": 100, "outputTokens": 20, "cachedInputTokens": 80}},
    });
    let session = summary(project.as_path(), &value, false)?.ok_or("summary")?;
    assert_eq!(session.harness, Backend::Codex);
    assert!(session.is_running);
    assert_eq!(session.title, "Fix tests");
    assert_eq!(session.usage.input, 20);
    assert_eq!(session.usage.output, 20);
    assert_eq!(session.usage.cache_read, 80);
    assert_eq!(session.usage.total, 120);
    assert_eq!(
        crate::adapter::session_storage::import_session(session).created_at,
        Some(UNIX_EPOCH + Duration::from_secs(1_790_337_600))
    );
    Ok(())
}

#[test]
fn skips_auto_review_subsessions() -> Result<(), String> {
    let project = std::env::current_dir().map_err(|error| error.to_string())?;
    let base = json!({
        "id": "thread-1",
        "cwd": project,
        "preview": "reviewing tool call",
    });
    assert!(
        summary(project.as_path(), &base, false)?.is_some(),
        "regular threads are discovered"
    );
    let auto_review = json!({
        "id": "thread-2",
        "cwd": project,
        "model": EPHEMERAL_MODELS[0],
    });
    assert!(
        summary(project.as_path(), &auto_review, false)?.is_none(),
        "auto-review subsessions are not discovered"
    );
    for (source, discovered) in [
        (json!({"subAgent": {"other": "guardian"}}), false),
        (json!({"subAgent": {"other": "custom-worker"}}), true),
        (json!({"subAgent": "review"}), true),
    ] {
        let mut thread = base.clone();
        thread["source"] = source;
        assert_eq!(summary(&project, &thread, false)?.is_some(), discovered);
    }
    Ok(())
}

#[test]
fn discovery_requests_native_agent_sources_explicitly() {
    let params = thread_list_params(false, "", AGENT_SOURCE_KINDS);
    assert_eq!(
        params["sourceKinds"],
        json!([
            "subAgent",
            "subAgentReview",
            "subAgentCompact",
            "subAgentThreadSpawn",
            "subAgentOther"
        ])
    );
    assert!(params["searchTerm"].is_null());
}

#[test]
fn preview_stops_at_the_first_incomplete_turn_in_descending_order() {
    let turn = |id: &str, text: &str| {
        json!({
            "id":id, "status":"completed", "itemsView":"full",
            "items":[{"type":"agentMessage","id":id,"text":text}]
        })
    };
    let older = turn("older", "old answer");
    let newer = turn("newer", "new answer");
    let mut abbreviated = turn("middle", "discard the entire turn");
    abbreviated["items"].as_array_mut().unwrap().push(json!({
        "id":"image","type":"mcpToolCall","server":"computer","tool":"capture","status":"completed",
        "result":{"content":[{"type":"text","text":r#"{"content":[{"type":"image","mimeType":"image/png","data":"AQID\u20268 chars truncated\u2026CgsM"}]}"#}]}
    }));
    for incomplete in [
        abbreviated,
        json!({"id":"middle","itemsView":"summary","status":"completed","items":[]}),
        json!({"id":"middle","itemsView":"notLoaded","status":"completed","items":[]}),
        json!({"id":"middle","itemsView":"full","status":"inProgress","items":[]}),
        json!({"id":"middle","itemsView":"full","status":"completed","items":null}),
        json!({"id":"middle","itemsView":"full","status":"completed","items":[{"id":"x","type":"agentMessage"}]}),
        json!({"id":"middle","itemsView":"full","status":"completed","items":[
            {"id":"x","type":"agentMessage","text":"one"},{"id":"x","type":"agentMessage","text":"two"}
        ]}),
    ] {
        let page = json!({"data":[newer, incomplete, older], "nextCursor":null});
        let tail = recent_page_messages(&page).unwrap();
        assert_eq!(tail.coverage, crate::HistoryCoverage::Suffix);
        assert_eq!(tail.content, turn_item_messages(&newer, &newer["items"][0]));
        let page = json!({"data":[incomplete, older]});
        assert!(recent_page_messages(&page).unwrap().content.is_empty());
    }
    let mut native = turn("middle", "first…12 chars truncated…last");
    native["items"].as_array_mut().unwrap().extend([
        json!({"id":"command","type":"commandExecution","status":"inProgress","command":"pwd","aggregatedOutput":null}),
        json!({"id":"user","type":"userMessage","content":[{"type":"localImage","path":"/image.png"}]}),
    ]);
    let expected: Vec<_> = native["items"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|item| turn_item_messages(&native, item))
        .collect();
    for (page, coverage) in [
        (json!({"data":[native]}), crate::HistoryCoverage::Suffix),
        (
            json!({"data":[native], "nextCursor":"older"}),
            crate::HistoryCoverage::Suffix,
        ),
        (
            json!({"data":[native], "nextCursor":null}),
            crate::HistoryCoverage::Complete,
        ),
    ] {
        let page = recent_page_messages(&page).unwrap();
        assert_eq!(page.content, expected);
        assert_eq!(page.coverage, coverage);
    }
    assert!(recent_page_messages(&json!({"data":[older, newer, older]})).is_none());
}

#[test]
fn restored_native_skills_are_visible_once_without_a_catalog_or_private_paths() {
    let item = json!({
        "type":"userMessage", "content":[
            {"type":"text", "text":"Please $review, now"},
            {"type":"skill", "name":"review", "path":"/private/review/SKILL.md"},
            {"type":"skill", "name":"check", "path":"/private/check/SKILL.md"},
        ]
    });
    let messages = history_messages(&item);
    assert!(!messages[0].to_string().contains("/private"));
    let mut history = farcaster_conversation::ConversationState::default();
    history.replace_history(&messages);
    let row = farcaster_conversation::display::Row::from_item(0, &history.items[0]);
    assert_eq!(row.text, "$check\nPlease $review, now");
    let html = row.html.expect("skill markup");
    assert!(html.contains("<code>$review</code>,"));
    assert!(html.contains("<code>$check</code>"));
}

#[test]
fn translates_thread_messages() {
    assert_eq!(
        history_messages(&json!({
            "type": "userMessage",
            "content": [{"type": "text", "text": "hello"}],
        }))[0]["role"],
        "user"
    );
    assert_eq!(
        history_messages(&json!({"type": "agentMessage", "text": "done"}))[0]["role"],
        "assistant"
    );
}

#[test]
fn native_history_recovers_only_exact_farcaster_delivery_ids() {
    let delivered = json!({
        "type":"userMessage",
        "clientId":"farcaster-normal-codex-cli-session-17",
        "content":[{"type":"text","text":"same text"}]
    });
    assert_eq!(
        delivered_submission_id(&delivered),
        Some("codex-cli-session-17")
    );
    assert_eq!(
        delivered_submission_id(&json!({
            "type":"userMessage", "clientId":"farcaster-normal-17",
            "content":[{"type":"text","text":"same text"}]
        })),
        None
    );
    assert_eq!(
        delivered_submission_id(&json!({
            "type":"agentMessage", "clientId":"farcaster-normal-codex-cli-session-17"
        })),
        None
    );
}

#[test]
fn translates_historical_command_calls_and_output() {
    let messages = history_messages(&json!({
        "type": "commandExecution",
        "id": "command-1",
        "command": "cargo test",
        "commandActions": [],
        "status": "completed",
        "aggregatedOutput": "ok",
    }));

    assert_eq!(messages.len(), 2);
    assert_eq!(
        messages[0].pointer("/content/0/type"),
        Some(&json!("toolCall"))
    );
    assert_eq!(messages[0].pointer("/content/0/name"), Some(&json!("bash")));
    assert_eq!(
        messages[0].pointer("/content/0/arguments/command"),
        Some(&json!("cargo test"))
    );
    assert_eq!(
        messages[0].pointer("/content/0/toolMetadata/category"),
        Some(&json!("execute"))
    );
    assert_eq!(
        messages[0].pointer("/content/0/toolMetadata/native"),
        Some(&json!({
            "type": "commandExecution",
            "id": "command-1",
            "command": "cargo test",
            "commandActions": [],
            "status": "completed",
            "aggregatedOutput": "ok",
        }))
    );
    assert_eq!(messages[1]["role"], "toolResult");
    assert_eq!(messages[1].pointer("/content/0/text"), Some(&json!("ok")));
    assert_eq!(messages[1]["isError"], false);
}

#[test]
fn translates_historical_mcp_failures() {
    let messages = history_messages(&json!({
        "type": "mcpToolCall",
        "id": "mcp-1",
        "server": "github",
        "tool": "get_pull_request",
        "arguments": {"number": 42},
        "status": "failed",
        "result": null,
        "error": {"message": "not found"},
    }));

    assert_eq!(messages.len(), 2);
    assert_eq!(
        messages[0].pointer("/content/0/name"),
        Some(&json!("get_pull_request"))
    );
    assert_eq!(
        messages[0].pointer("/content/0/arguments/number"),
        Some(&json!(42))
    );
    assert_eq!(
        messages[1].pointer("/content/0/text"),
        Some(&json!("not found"))
    );
    assert_eq!(messages[1]["isError"], true);
}

#[test]
fn translates_historical_file_changes_and_web_searches() {
    let native_file = json!({
        "type": "fileChange",
        "id": "change-1",
        "changes": [
            {"path": "src/main.rs", "diff": "+fn main() {}"},
            {"path": "src/lib.rs", "diff": "+pub mod new;"}
        ],
        "status": "completed",
    });
    let file = history_messages(&native_file);
    assert_eq!(file[0].pointer("/content/0/name"), Some(&json!("edit")));
    assert_eq!(
        file[0].pointer("/content/0/arguments/path"),
        Some(&json!("src/main.rs"))
    );
    assert_eq!(
        file[0].pointer("/content/0/toolMetadata/targets"),
        Some(&json!(["src/main.rs", "src/lib.rs"]))
    );
    let expected_metadata = serde_json::to_value(tool::metadata(&native_file, "fileChange"))
        .expect("metadata serializes");
    assert_eq!(
        file[0].pointer("/content/0/toolMetadata"),
        Some(&expected_metadata)
    );
    assert_eq!(
        file[1].pointer("/content/0/text"),
        Some(&json!("Applied patch"))
    );

    let search = history_messages(&json!({
        "type": "webSearch",
        "id": "search-1",
        "query": "Codex app-server",
    }));
    assert_eq!(
        search[0].pointer("/content/0/name"),
        Some(&json!("web_search"))
    );
    assert_eq!(
        search[0].pointer("/content/0/arguments/query"),
        Some(&json!("Codex app-server"))
    );
}

#[test]
fn reload_preserves_image_only_user_messages() {
    let messages = history_messages(&json!({
        "type":"userMessage", "content":[
            {"type":"image", "url":"data:image/png;base64,aGVsbG8="}
        ]
    }));
    assert_eq!(
        messages,
        vec![json!({"role":"user", "content":[
            {"type":"image", "mimeType":"image/png", "data":"aGVsbG8="}
        ]})]
    );
}

#[test]
fn restored_nested_mcp_images_reach_the_conversation() {
    let images = json!([
        {"type":"text","text":"Inspect settings"},
        {"type":"image","data":"iVBORw0KGgo=","mimeType":"image/png"},
        {"type":"image","data":"iVBORw0KGgo=","mimeType":"image/png"}
    ]);
    let item = json!({
        "type":"mcpToolCall", "id":"nested", "tool":"js", "status":"completed",
        "arguments":{"title":"Inspect settings"},
        "result":{"content":[{"type":"text","text":json!({"content":images,"isError":false}).to_string()}]}
    });
    let messages = history_messages(&item);
    assert_eq!(messages[1]["content"], images);
    let mut history = farcaster_conversation::ConversationState::default();
    history.replace_history(&messages);
    assert_eq!(history.items[0].images.len(), 2);
    assert_eq!(history.items[0].tool_output, "Inspect settings");
    assert_eq!(
        history.items[0]
            .tool_details
            .as_ref()
            .unwrap()
            .metadata
            .native
            .as_ref(),
        Some(&item)
    );
}

#[test]
fn completed_tool_details_survive_history_import() {
    let turn = json!({"id":"turn"});
    let command = json!({
        "id":"command", "type":"commandExecution", "command":"false", "status":"failed",
        "durationMs":37,"exitCode":1,"aggregatedOutput":"diagnostic","futureMetadata":{"test":true}
    });
    let messages = turn_item_messages(&turn, &command);
    assert_eq!(
        messages[0]["content"][0]["toolMetadata"]["native"]["futureMetadata"],
        json!({"test":true})
    );
    assert_eq!(
        messages[1]["details"],
        json!({"durationMs":37,"exitCode":1})
    );
    assert_eq!(messages[1]["isError"], true);
    assert_eq!(messages[1]["content"][0]["text"], "diagnostic");
    let dynamic = json!({"type":"dynamicToolCall","id":"custom","tool":"lookup","arguments":{"term":"x"},"contentItems":[{"type":"inputText","text":"match"},{"type":"inputImage","imageUrl":"data:image/png;base64,YQ=="}],"success":true});
    let messages = turn_item_messages(&turn, &dynamic);
    assert_eq!(messages[0]["content"][0]["arguments"]["term"], "x");
    assert_eq!(
        messages[1]["content"],
        json!([{"type":"text","text":"match"},{"type":"image","mimeType":"image/png","data":"YQ=="}])
    );
    assert_eq!(messages[1]["nativeTurnId"], "turn");
}

#[test]
fn mcp_history_retains_structured_results_even_without_text() {
    for content in [json!([]), json!([{"type":"text","text":"summary"}])] {
        let item = json!({"id":"call","type":"mcpToolCall","server":"s","tool":"t",
            "status":"completed","extension":{"future":true},"arguments":{"id":1},
            "result":{"content":content,"structuredContent":{"id":123},"_meta":{"v":2}}});
        let rows = history_messages(&item);
        assert_eq!(
            rows[0]["content"][0]["toolMetadata"]["native"]["extension"],
            item["extension"]
        );
        assert_eq!(rows[1]["content"], content);
        assert_eq!(
            rows[1]["details"]["native"]["result"],
            json!({"structuredContent":{"id":123},"_meta":{"v":2}})
        );
        assert!(
            rows[0]["content"][0]["toolMetadata"]["native"]["result"]
                .get("structuredContent")
                .is_none()
        );
    }
    let error = json!({"code":413,"message":"too large","data":{"limit":500}});
    let failed = history_messages(
        &json!({"id":"call","type":"mcpToolCall","status":"failed","error":error}),
    );
    assert_eq!(failed[1]["details"]["native"]["error"], error);
    assert_eq!(failed[1]["content"][0]["text"], "too large");
}
