use super::*;
use crate::{ConversationState, display::Row};
use serde_json::{Value, json};

fn message(text: &str) -> Value {
    json!({"role":"assistant","content":[{"type":"text","text":text}]})
}

fn reply(text: &str) -> Arc<TranscriptItem> {
    ConversationState::from_history(Some(Backend::Codex), &[message(text)]).items[0].clone()
}

#[test]
fn git_footer_keeps_distinct_commit_ids_and_excludes_other_identifiers() {
    let text = "User ID `123456789`\nPath /a/abc12345-ffff-0000-0000-abcd12345678\nCommitted as `0123456` and `7fb123a`, then 0123456.";
    let item = reply(&format!(
        "{text}\n\n::git-stage{{cwd=\"/test root\"}}  \n::git-commit{{cwd=\"/test root\"}}\n"
    ));
    assert_eq!(item.text, text);
    let git = item.git.as_ref().expect("Git controls");
    assert_eq!(git.cwd, PathBuf::from("/test root"));
    assert!(git.staged);
    assert_eq!(
        git.commits.as_ref().expect("commit IDs"),
        &["0123456", "7fb123a"]
    );

    let actions = |text| reply(text).git.clone().expect("Git controls");
    assert_eq!(
        actions("Committed.\n::git-commit{cwd=\"/repo\"}").commits,
        Some(vec![])
    );
    assert_eq!(
        actions("Staged after 0123abc.\n::git-stage{cwd=\"/repo\"}").commits,
        None
    );
}

#[test]
fn review_links_and_visualizations_keep_order_and_escape_paths() {
    let item = reply(
        "Before\n\n::code-comment{title=\"Check } here\" body=\"Use `get` instead\" file=\"/a b/#1.rs\" start=3 end=6 priority=1 confidence=0.9}\n\nAfter\n\n\u{e200}visualize\u{e202}{\"path\":\"/tmp/test (a).html\",\"title\":\"Open [chart]\",\"mode\":\"wide\"}\u{e201}",
    );
    let html = Row::from_item(0, &item).html.expect("html");
    assert!(
        html.contains("Before")
            && html.contains("Check } here")
            && html.contains("<code>get</code>")
    );
    assert_eq!(html.matches("<a href=").count(), 2, "{html}");
    assert!(
        html.contains("href=\"/a%20b/%231.rs#L3\"") && html.contains("href=\"/tmp/test%20"),
        "{html}"
    );
    assert!(html.contains("Open [chart]") && html.contains("After"));
}

#[test]
fn citation_and_inbox_preserve_substantive_text() {
    let item = reply(
        "Source \u{e200}cite\u{e202}turn9view0\u{e201} here.\n\n::inbox-item{title=\"Complete\" summary=\"Report ready\"}",
    );
    assert_eq!(item.text.trim(), "Source *(source unavailable)* here.");
    let standalone = reply("::inbox-item{title=\"Complete\" summary=\"Report ready\"}");
    assert!(standalone.text.contains("Report ready"));
}

#[test]
fn file_citations_link_outputs_and_keep_inline_source_locations() {
    let source = concat!(
        r#":codex-file-citation{path="/tmp/report.pdf" purpose="output"}"#,
        "\n\n",
        r#"See :codex-file-citation{path="/tmp/notes.docx" purpose="source" page_number="4"}"#,
        r#" and :codex-file-citation{path="/tmp/data.xlsx" purpose="source" artifact_kind="workbook" sheet="Sales Q1" range="C27"}."#,
    );
    let expected = concat!(
        "[report.pdf](</tmp/report.pdf>)\n\n",
        "See [notes.docx · p. 4](</tmp/notes.docx>) and [data.xlsx · Sales Q1!C27](</tmp/data.xlsx>).",
    );
    assert_eq!(reply(source).text, expected);
    for (backend, text) in [(Backend::Codex, expected), (Backend::Pi, source)] {
        assert_eq!(
            searchable_reply(Some(backend), source).as_deref(),
            Some(text)
        );
    }
}

#[test]
fn streaming_waits_for_the_closing_brace_outside_the_file_name() {
    let mut state = ConversationState::default();
    state.set_backend(Some(Backend::Codex));
    let source = r#"See :codex-file-citation{path="/tmp/a} b.md" purpose="output"}"#;
    let live = |text| state.project_message(&message(text), true);
    for end in "See :".len()..source.len() {
        assert_eq!(live(&source[..end])[0].text, "See ");
    }
    assert_eq!(live(source)[0].text, "See [a} b.md](</tmp/a%7D%20b.md>)");
}

#[test]
fn preserve_examples_unknown_directives_and_user_text() {
    for text in [
        r#"Use `:codex-file-citation{path="/tmp/a.pdf" purpose="output"}`."#,
        r#"[:codex-file-citation{path="/tmp/a.pdf" purpose="source"}](url)"#,
        r#":codex-file-citation{path="/tmp/a.pdf" purpose="output" mode="live"}"#,
        r#":codex-file-citation{path="file.pdf" purpose="output"}"#,
        r#":codex-file-citation{path="//example.org/a.pdf" purpose="output"}"#,
        r#":codex-file-citation{path="/tmp/incomplete"#,
        "```text\n::git-stage{cwd=\"/tmp\"}\n```",
        "~~~\n::browser-complete{title=\"Example\"}\n~~~",
        "    ::browser-complete{title=\"Example\"}",
        "Use `::git-commit{cwd=\"/tmp\"}`.",
        "`\u{e200}cite\u{e202}turn9view0\u{e201}`",
        "::unknown{title=\"Keep\"}",
        "::browser-complete{title=\"Keep\" extra=2}",
        "::git-commit{cwd=\"relative\"}",
        "Visible\n::git-commit{cwd=\"/tmp\"}\nMore prose",
        "::code-comment{body=\"Missing fields\"}",
        "\u{e200}visualize\u{e202}{\"path\":\"https://invalid.example\"}\u{e201}",
    ] {
        let item = reply(text);
        assert_eq!(item.text, text);
        assert!(item.git.is_none());
    }
    let text = "::browser-complete{title=\"Keep\"}";
    let user = json!({"role":"user","content":text});
    let state = ConversationState::from_history(Some(Backend::Codex), &[user]);
    assert_eq!(state.items[0].text, text);
}

#[test]
fn partial_markers_never_flash_and_malformed_final_text_is_restored() {
    let mut state = ConversationState::default();
    state.set_backend(Some(Backend::Codex));
    state.reduce(&json!({"type":"message_start","message":{"role":"assistant","content":[]}}));
    let prefix = format!("{}\n", "ordinary text ".repeat(380));
    for chunk in [prefix.as_str(), ":", ":git-", "comm", "it{cwd=\"/repo"] {
        state.reduce(&json!({"type":"message_update","assistantMessageEvent":{
            "type":"text_delta","contentIndex":0,"delta":chunk
        }}));
        assert_eq!(state.items[0].complete_text(), prefix);
        assert!(!state.items[0].stream_chunks.is_empty());
    }
    let raw = format!("{prefix}::git-commit{{cwd=\"/repo");
    state.reduce(&json!({"type":"message_end","message":message(&raw)}));
    assert_eq!(state.items[0].text, raw);
}
