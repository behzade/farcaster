use std::sync::Arc;

use super::*;

use crate::{
    app::ui::theme::theme,
    conversation::{self, TranscriptItem, TranscriptKind},
    utility::persistent_vec::PersistentVec,
};
use gpui::px;

fn item(kind: TranscriptKind, label: &str, text: &str) -> Arc<TranscriptItem> {
    Arc::new(TranscriptItem {
        kind,
        label: label.into(),
        text: text.into(),
        images: Arc::default(),
        files: Arc::default(),
        stream_chunks: Arc::default(),
        git: None,
        streaming: false,
        is_error: false,
        tool_call_id: None,
        tool_output: String::new(),
        tool_presentation: None,
        tool_details: None,
        tool_review: None,
        invocation: None,
        submission_id: None,
    })
}

#[test]
fn scratch_uses_visible_activity_summaries_instead_of_raw_tool_payloads() {
    let mut state = conversation::ConversationState::default();
    state.push_local_user_with_prompt_images("Read the file".into(), &[], false);
    state.reduce(&serde_json::json!({
        "type": "tool_execution_start", "toolCallId": "read", "toolName": "read",
        "args": {"path": "src/main.rs", "raw_argument": "hidden input"},
        "toolMetadata": {"category": "read", "targets": ["src/main.rs"]}
    }));
    state.reduce(&serde_json::json!({
        "type": "tool_execution_end", "toolCallId": "read", "isError": false,
        "result": {"content": [{"type": "text", "text": "hidden output"}]}
    }));
    let mut answer = item(TranscriptKind::Assistant, "", "Final line");
    Arc::make_mut(&mut answer).streaming = true;
    Arc::make_mut(&mut answer).stream_chunks = Arc::new(vec![Arc::from("First line\n")]);
    state.items.push(answer);
    let text = transcript_scratch_text(&state.items);
    assert_eq!(
        text,
        "## You\n\nRead the file\n\n## Tool\n\nRead src/main.rs\n\n## Assistant\n\nFirst line\nFinal line"
    );
    assert!(copy_transcript_items(&state.items, 0..=2).contains("hidden output"));
    assert!(transcript_scratch_text(&PersistentVec::default()).is_empty());
}

#[test]
fn transcript_copy_keeps_image_attachment_markers() {
    let mut attached = item(TranscriptKind::User, "", "look here");
    Arc::make_mut(&mut attached).images = Arc::new(vec![Arc::new(
        crate::conversation::EncodedImage::new(vec![1, 2, 3], "image/png").expect("fixture image"),
    )]);
    let mut items = PersistentVec::default();
    items.push(attached);

    assert_eq!(
        copy_transcript_items(&items, 0..=0),
        "look here\n\n[Image attachment]"
    );
}

#[test]
fn tail_reserve_is_responsive_but_bounded() {
    assert_eq!(tail_reserve(theme().size(100.0)), theme().size(72.0));
    assert_eq!(tail_reserve(theme().size(500.0)), theme().size(160.0));
    assert_eq!(tail_reserve(px(2_000.0)), theme().size(280.0));
}

#[test]
fn selection_groups_are_resolved_from_adjacent_visual_rows() {
    let rows = [
        TranscriptRow::Item {
            index: 5,
            revision: 0,
        },
        TranscriptRow::StreamChunk {
            index: 8,
            chunk: 0,
            revision: 0,
            first: true,
            last: false,
        },
        TranscriptRow::StreamChunk {
            index: 8,
            chunk: 1,
            revision: 0,
            first: false,
            last: true,
        },
        TranscriptRow::Item {
            index: 2,
            revision: 0,
        },
    ]
    .into_iter()
    .collect();

    assert_eq!(render::selection_group_start(&rows, 0), 0);
    assert_eq!(render::selection_group_start(&rows, 1), 1);
    assert_eq!(render::selection_group_start(&rows, 2), 1);
    assert_eq!(render::selection_group_start(&rows, 3), 3);
}

#[test]
fn expanded_latest_tools_keep_space_above_the_composer() {
    let mut items = PersistentVec::default();
    items.push(item(TranscriptKind::Tool, "Read", ""));

    assert!(latest_allows_tail_reserve(
        TranscriptRow::Item {
            index: 0,
            revision: 0,
        },
        &items,
        true,
    ));
    assert!(latest_allows_tail_reserve(
        TranscriptRow::ActivityGroup {
            start: 0,
            len: 1,
            revision: 0,
        },
        &items,
        true,
    ));
}

#[test]
fn invocation_tooltip_kinds_distinguish_skills_prompts_and_stacks() {
    assert_eq!(
        invocation_kind("$review", "<skill name=\"review\">body</skill>"),
        "Skill"
    );
    assert_eq!(
        invocation_kind("please $review", "Review this change"),
        "Prompt"
    );
    assert_eq!(invocation_kind("$review $commit", "resolved"), "Stack");
    assert_eq!(
        invocation_kind("cost $100 then $review", "resolved"),
        "Prompt"
    );
    assert_eq!(invocation_kind("$review", ""), "Invocation");
}

#[test]
fn invocations_choose_standalone_or_user_message_treatment() {
    let skill = "<skill name=\"review\">body</skill>";

    assert!(!is_mixed_invocation_message("$review", skill));
    assert!(!is_mixed_invocation_message("$review $commit", skill));
    assert!(is_mixed_invocation_message("please $review this", skill));
    assert!(!is_mixed_invocation_message("$commit", "expanded prompt"));
    assert!(!is_mixed_invocation_message("$commit.", "expanded prompt"));
    assert!(is_mixed_invocation_message(
        "$commit\nwhy did this happen",
        "expanded prompt"
    ));
    assert!(is_mixed_invocation_message(
        "$commit costs $100",
        "expanded prompt"
    ));
}

#[test]
fn mixed_user_messages_highlight_only_recognized_invocation_tokens() {
    assert_eq!(
        highlighted_invocation_markdown("Please $commit.", "expanded prompt"),
        "Please `$commit`."
    );
    let skill = "<skill name=\"review\">body</skill>\nPrompt body";

    assert_eq!(
        highlighted_invocation_markdown("Please $review then $commit", skill),
        "Please `$review` then $commit"
    );
    assert_eq!(
        highlighted_invocation_markdown("Use $skill:review\nnow", skill),
        "Use `$skill:review`\nnow"
    );
    assert_eq!(
        highlighted_invocation_markdown(
            "$commit\n\nwhy did this happen\n\nAttached image",
            "expanded prompt"
        ),
        "`$commit`\n\nwhy did this happen\n\nAttached image"
    );
    assert_eq!(
        highlighted_invocation_markdown("$commit costs $100", "expanded prompt"),
        "`$commit` costs $100"
    );
}

#[test]
fn invocation_treatment_uses_distinct_skill_and_prompt_palettes() {
    assert_ne!(theme().colors.skill, theme().colors.accent);
    let skill = invocation_transcript_markdown_style("<skill name=\"review\">body</skill>");
    assert_eq!(skill.inline_code.color, Some(theme().colors.skill.into()));
    assert_eq!(skill.inline_code.background_color, None);

    let prompt = invocation_transcript_markdown_style("expanded prompt");
    assert_eq!(prompt.inline_code.color, Some(theme().colors.accent.into()));
    assert_eq!(
        prompt.inline_code.background_color,
        Some(theme().colors.panel.into())
    );
}

#[test]
fn failed_commands_share_activity_with_surrounding_calls() {
    use serde_json::json;

    let mut state = conversation::ConversationState::default();
    for (id, command, failed) in [
        ("format", "rustfmt --check src/main.rs", false),
        ("check", "cargo check --bin farcaster", true),
        ("diff", "git diff --check", false),
    ] {
        state.reduce(&json!({
            "type":"tool_execution_start", "toolCallId":id, "toolName":"bash",
            "args":{"command":command},
            "toolMetadata":{"category":"execute", "title":"Run command"}
        }));
        state.reduce(&json!({
            "type":"tool_execution_end", "toolCallId":id, "isError":failed,
            "result":{"content":[]}
        }));
    }
    let rows = project_rows(&state.items);
    assert_eq!(rows.len(), 1);
    assert!(matches!(
        rows[0],
        TranscriptRow::ActivityGroup {
            start: 0,
            len: 3,
            ..
        }
    ));
}

#[test]
fn file_changes_share_the_surrounding_work_interval() {
    for label in ["Edit", "Write"] {
        let rows = project_rows(&[
            item(TranscriptKind::Tool, "Read", "Path: a"),
            item(TranscriptKind::Tool, "Bash", "Command: true"),
            item(TranscriptKind::Tool, label, "Path: a"),
            item(TranscriptKind::Tool, label, "Path: b"),
            item(TranscriptKind::Tool, "Read", "Path: b"),
            item(TranscriptKind::Tool, "Mcp", ""),
        ]);
        assert!(matches!(
            rows.iter().collect::<Vec<_>>().as_slice(),
            [TranscriptRow::ActivityGroup {
                start: 0,
                len: 6,
                ..
            },]
        ));
    }
}

#[test]
fn structured_file_changes_share_activity_across_backends() {
    use serde_json::json;

    let mut conversation = conversation::ConversationState::default();
    for (id, category) in [("read", "read"), ("change", "change"), ("search", "search")] {
        conversation.reduce(&json!({"type":"tool_execution_start", "toolCallId":id, "toolName":"Custom", "args":{}, "toolMetadata":{"category":category}}));
        conversation.reduce(&json!({"type":"tool_execution_end", "toolCallId":id, "isError":false, "result":{"content":[]}}));
    }
    let rows = project_rows(&conversation.items);
    assert!(matches!(
        rows.iter().collect::<Vec<_>>().as_slice(),
        [TranscriptRow::ActivityGroup {
            start: 0,
            len: 3,
            ..
        },]
    ));
}

#[test]
fn long_assistant_messages_become_independently_virtualized_rows() {
    let text = format!(
        "{}\n\n{}\n\n{}",
        "first ".repeat(600),
        "second ".repeat(600),
        "third ".repeat(600)
    );
    let assistant = item(TranscriptKind::Assistant, "", &text);
    let rows = project_rows(std::slice::from_ref(&assistant));

    assert!(rows.len() >= 3);
    let reconstructed = rows
        .iter()
        .map(|row| match row {
            TranscriptRow::MessageChunk { start, end, .. } => &text[*start..*end],
            _ => panic!("expected only message chunks"),
        })
        .collect::<String>();
    assert_eq!(reconstructed, text);
}

#[test]
fn a_table_above_the_viewport_is_separate_from_a_medium_reply_tail() {
    let mut table = String::from("| File | Result |\n|---|---|\n");
    for row in 0..20 {
        table.push_str(&format!("| report-{row} | {} |\n", "details ".repeat(20)));
    }
    let text = format!("{table}\nAll checks passed.");
    assert!(text.len() < MARKDOWN_CHUNK_HARD_BYTES);
    let mut presentation = crate::reviews::presentation::TranscriptPresentation::default();
    presentation
        .items
        .push(item(TranscriptKind::Assistant, "", &text));
    let markdown = [(
        0,
        crate::conversation::markdown_structure::MarkdownStructure::parse(&text).unwrap(),
    )]
    .into_iter()
    .collect();
    let rows = project_indexed_rows(&presentation, Some(&markdown));
    let live = project_presentation_rows(&presentation);
    assert!(rows.iter().eq(live.iter()));
    assert_eq!(rows.len(), 2);
    let TranscriptRow::MessageChunk { start, end, .. } = rows[0] else {
        panic!("expected a table chunk");
    };
    assert_eq!(&text[start..end], format!("{table}\n"));
    let TranscriptRow::MessageChunk { start, end, .. } = rows[1] else {
        panic!("expected an independently laid out tail");
    };
    assert_eq!(&text[start..end], "All checks passed.");
}

#[test]
fn a_medium_loose_list_keeps_its_continuation_and_sibling_items_together() {
    let list = format!(
        "- {}\n\n  continuation\n\n- second item",
        "résultat ".repeat(245)
    );
    let rows = project_rows(&[item(TranscriptKind::Assistant, "", &list)]);
    assert_eq!(rows.len(), 1);
    assert!(matches!(rows[0], TranscriptRow::Item { .. }));

    let text = format!("{list}\n\nSummary.");
    let rows = project_rows(&[item(TranscriptKind::Assistant, "", &text)]);
    assert_eq!(rows.len(), 2);
    let TranscriptRow::MessageChunk { start, end, .. } = rows[0] else {
        panic!("expected the complete list in one chunk");
    };
    assert_eq!(&text[start..end], format!("{list}\n\n"));
}

#[test]
fn medium_markdown_keeps_document_wide_references_together() {
    for (reference, definition) in [
        ("See [the report][report].", "[report]: /report"),
        ("See the result[^note].", "[^note]: Explanation"),
    ] {
        let text = format!(
            "{reference} {}\n\nTail.\n\n{definition}",
            "details ".repeat(300)
        );
        let rows = project_rows(&[item(TranscriptKind::Assistant, "", &text)]);
        assert_eq!(rows.len(), 1);
        assert!(matches!(rows[0], TranscriptRow::Item { .. }));
    }
}

#[test]
fn link_heavy_user_messages_become_independently_virtualized_rows() {
    let text = (0..200)
        .map(|line| {
            format!(
                "frame_{line} @ http://localhost:3000/ai/node_modules/.vite/deps/library.js?v=50efe34d:{line}\n"
            )
        })
        .collect::<String>();
    let user = item(TranscriptKind::User, "", &text);
    let rows = project_rows(std::slice::from_ref(&user));

    assert!(rows.len() > 1);
    let reconstructed = rows
        .iter()
        .map(|row| match row {
            TranscriptRow::MessageChunk { start, end, .. } => &text[*start..*end],
            _ => panic!("expected only message chunks"),
        })
        .collect::<String>();
    assert_eq!(reconstructed, text);
}

#[test]
fn a_giant_plain_paragraph_is_split_at_word_boundaries() {
    let text = "word ".repeat(5_000);
    let chunks = markdown_chunks(&text);

    assert!(chunks.len() > 1);
    assert_eq!(
        chunks
            .iter()
            .map(|chunk| &text[chunk.start..chunk.end])
            .collect::<String>(),
        text
    );
}

#[test]
fn oversized_fenced_code_is_split_into_bounded_valid_markdown() {
    let code = "let value = 1;\n".repeat(1_000);
    let text = format!("before\n\n```rust\n{code}```\n\nafter");
    let chunks = markdown_chunks(&text);
    let fenced = chunks
        .iter()
        .copied()
        .filter(|chunk| chunk.fence.is_some())
        .collect::<Vec<_>>();

    assert!(fenced.len() > 1);
    assert_eq!(
        chunks
            .iter()
            .map(|chunk| &text[chunk.start..chunk.end])
            .collect::<String>(),
        text
    );
    for chunk in fenced {
        let rendered = markdown_chunk_text(&text, chunk);
        assert!(rendered.starts_with("```rust\n"));
        assert!(rendered.trim_end().ends_with("```"));
        assert!(rendered.len() <= MARKDOWN_CHUNK_HARD_BYTES + 64);
    }
}

#[test]
fn single_long_fenced_lines_keep_bounded_utf8_chunks() {
    for code in ["x".repeat(32 * 1024), "界".repeat(16 * 1024)] {
        for closing in ["", "```\n"] {
            let text = format!("```json\n{code}\n{closing}");
            let chunks = markdown_chunks(&text);
            assert!(chunks.len() > 1);
            assert_eq!(
                chunks
                    .iter()
                    .map(|chunk| &text[chunk.start..chunk.end])
                    .collect::<String>(),
                text
            );
            for chunk in chunks {
                let rendered = markdown_chunk_text(&text, chunk);
                assert!(rendered.starts_with("```json\n"));
                assert!(rendered.trim_end().ends_with("```"));
                assert!(rendered.len() <= MARKDOWN_CHUNK_HARD_BYTES + 64);
            }
        }
    }
}

#[test]
fn unclosed_fences_keep_code_context_and_commonmark_boundaries() {
    let text = format!(
        "  ~~~~rust\r\n{}  ~~~~not-a-close\r\n{}",
        "line\r\n".repeat(100),
        "tail\r\n".repeat(100)
    );
    let chunks = markdown_chunks(&text);

    assert!(chunks.len() > 1);
    assert!(chunks.iter().all(|chunk| {
        let rendered = markdown_chunk_text(&text, *chunk);
        rendered.starts_with("  ~~~~rust\r\n") && rendered.trim_end().ends_with("~~~~")
    }));

    let indented = "    ```rust\n";
    assert!(markdown_fence(indented, 0, indented.len()).is_none());
    let opening = "````text\n";
    let fence = markdown_fence(opening, 0, opening.len()).expect("opening fence");
    assert!(!markdown_fence_closes("```\n", fence));
    assert!(!markdown_fence_closes("````not-a-close\n", fence));
    assert!(markdown_fence_closes("  `````\n", fence));
}

#[test]
fn item_prefix_accounting_counts_only_performed_comparisons() {
    let first = item(TranscriptKind::Assistant, "", "first");
    let second = item(TranscriptKind::Assistant, "", "second");

    assert_eq!(
        matching_item_prefix(&[first.clone(), second.clone()], &[first.clone(), second]),
        (2, 2)
    );
    assert_eq!(
        matching_item_prefix(
            &[first.clone(), item(TranscriptKind::Assistant, "", "old")],
            &[first.clone(), item(TranscriptKind::Assistant, "", "new")]
        ),
        (1, 2)
    );
    assert_eq!(
        matching_item_prefix(
            std::slice::from_ref(&first),
            &[first.clone(), item(TranscriptKind::User, "", "appended")]
        ),
        (1, 1)
    );
}

#[test]
fn row_updates_reproject_only_the_changed_shared_item_suffix() {
    let first = item(TranscriptKind::Assistant, "", "unchanged");
    let second = item(TranscriptKind::Assistant, "", "short");
    let previous_items = vec![first.clone(), second];
    let previous_rows = project_rows(&previous_items);
    let long = item(
        TranscriptKind::Assistant,
        "",
        &format!(
            "section\n\n{}\n\n{}",
            "updated ".repeat(700),
            "tail ".repeat(700)
        ),
    );
    let items = vec![first, long];

    let rows = update_rows(&previous_rows, &previous_items, &items);

    assert_eq!(rows[0], previous_rows[0]);
    assert!(matches!(
        rows[1],
        TranscriptRow::MessageChunk { index: 1, .. }
    ));
}

#[test]
fn changed_item_revision_invalidates_an_equal_length_row() {
    let previous_items = vec![item(TranscriptKind::Assistant, "", "old")];
    let previous_rows = project_rows(&previous_items);
    let items = vec![item(TranscriptKind::Assistant, "", "new")];

    let rows = update_rows(&previous_rows, &previous_items, &items);

    assert_ne!(rows, previous_rows);
}

#[test]
fn reconstructed_equal_history_skips_the_row_update() {
    let previous_items = vec![
        item(TranscriptKind::User, "", "question"),
        item(TranscriptKind::Assistant, "", "answer"),
    ];
    let previous_rows = project_rows(&previous_items);
    let reconstructed = previous_items
        .iter()
        .map(|item| Arc::new(item.as_ref().clone()))
        .collect::<Vec<_>>();

    let update = update_rows_incremental(&previous_rows, &previous_items, &reconstructed, Some(0));

    assert!(update.rows.is_none());
}

#[test]
fn row_update_identifies_the_unchanged_prefix() {
    let previous_items = vec![
        item(TranscriptKind::User, "", "question"),
        item(TranscriptKind::Assistant, "", "first answer"),
        item(TranscriptKind::Assistant, "", "old tail"),
    ];
    let previous_rows = project_rows(&previous_items);
    let changed = vec![
        previous_items[0].clone(),
        previous_items[1].clone(),
        item(TranscriptKind::Assistant, "", "new tail"),
    ];
    let update = update_rows_incremental(&previous_rows, &previous_items, &changed, Some(2));

    assert_eq!(update.unchanged_prefix_rows, 2);
}

#[test]
fn equal_snapshot_recovers_items_missing_from_the_row_cache() {
    let rendered_items = vec![item(TranscriptKind::Assistant, "", "answer")];
    let previous_rows = project_rows(&rendered_items);
    let mut previous_items = rendered_items;
    previous_items.push(item(TranscriptKind::User, "", "follow up"));
    let reconstructed = previous_items
        .iter()
        .map(|item| Arc::new(item.as_ref().clone()))
        .collect::<Vec<_>>();

    let rows = update_rows_from(&previous_rows, &previous_items, &reconstructed, Some(1));

    assert!(matches!(
        rows.iter().copied().collect::<Vec<_>>().as_slice(),
        [
            TranscriptRow::Item { index: 0, .. },
            TranscriptRow::Item { index: 1, .. }
        ]
    ));
}

#[test]
fn appended_reads_merge_with_the_existing_read_group() {
    let previous_items = vec![item(TranscriptKind::Tool, "Read", "Path: one")];
    let previous_rows = project_rows(&previous_items);
    let items = vec![
        previous_items[0].clone(),
        item(TranscriptKind::Tool, "Read", "Path: two"),
    ];

    let rows = update_rows(&previous_rows, &previous_items, &items);

    assert!(matches!(
        rows.iter().copied().collect::<Vec<_>>().as_slice(),
        [TranscriptRow::ActivityGroup { len: 2, .. }]
    ));
}

#[test]
fn completed_native_reads_and_searches_share_activity() {
    let mut state = conversation::ConversationState::default();
    for (id, category) in [("a", "read"), ("b", "read"), ("c", "search"), ("d", "read")] {
        let previous = state.items.clone();
        let previous_rows = project_rows(&previous);
        state.reduce(&serde_json::json!({
            "type": "tool_execution_start", "toolCallId": id, "toolName": "native",
            "args": {}, "toolMetadata": {"category": category, "targets": [format!("{id}.rs")]}
        }));
        state.reduce(&serde_json::json!({
            "type": "tool_execution_end", "toolCallId": id,
            "isError": false, "result": {"content": []}
        }));
        assert_eq!(
            update_rows(&previous_rows, &previous, &state.items),
            project_rows(&state.items)
        );
    }
    let rows = project_rows(&state.items);
    assert!(matches!(
        rows[0],
        TranscriptRow::ActivityGroup {
            start: 0,
            len: 4,
            ..
        }
    ));
    assert_eq!(rows.len(), 1);
}

#[test]
fn failed_native_reads_share_activity() {
    let mut state = conversation::ConversationState::default();
    for id in ["ok", "failed"] {
        state.reduce(&serde_json::json!({"type":"tool_execution_start", "toolCallId":id,
            "toolName":"native", "args":{}, "toolMetadata":{"category":"read", "targets":["file.rs"]}}));
        state.reduce(
            &serde_json::json!({"type":"tool_execution_end", "toolCallId":id,
            "isError":id == "failed", "result":{"content":[]}}),
        );
    }
    let rows = project_rows(&state.items);
    assert_eq!(rows.len(), 1);
    assert!(matches!(
        rows[0],
        TranscriptRow::ActivityGroup {
            start: 0,
            len: 2,
            ..
        }
    ));
}

#[test]
fn markdown_row_height_estimates_reflect_wrapping_and_physical_lines() {
    let assistant = item(
        TranscriptKind::Assistant,
        "",
        &format!("```text\n{}```", "line\n".repeat(1_000)),
    );
    let items = vec![assistant];
    let rows = project_rows(&items);

    assert!(rows.len() > 10);
    assert!(
        rows.iter()
            .all(|row| estimated_row_height(*row, &items) > theme().size(24.0))
    );
}

#[test]
fn thinking_rows_have_details_only_when_body_exceeds_the_title() {
    let single = item(TranscriptKind::Thinking, "", "one line");
    let trailing = item(TranscriptKind::Thinking, "", "one line\n");
    let empty = item(TranscriptKind::Thinking, "", "");
    let multiline = item(TranscriptKind::Thinking, "", "first line\nmore");
    let mut continued = item(TranscriptKind::Thinking, "", " world");
    Arc::make_mut(&mut continued).stream_chunks = Arc::new(vec!["hello".into()]);
    let mut whitespace_tail = item(TranscriptKind::Thinking, "", "   ");
    Arc::make_mut(&mut whitespace_tail).stream_chunks = Arc::new(vec!["hello".into()]);

    assert!(!thinking_has_details(&single));
    assert!(!thinking_has_details(&trailing));
    assert!(!thinking_has_details(&empty));
    assert!(!thinking_has_details(&whitespace_tail));
    assert!(thinking_has_details(&multiline));
    assert!(thinking_has_details(&continued));
    assert_eq!(thinking_preview(&single), "one line");
    assert_eq!(thinking_preview(&empty), "Thinking…");
    assert_eq!(
        thinking_preview_emphasis("**Inspecting concurrent additions**"),
        ("Inspecting concurrent additions", true)
    );
    assert_eq!(
        thinking_preview_emphasis("ordinary thought"),
        ("ordinary thought", false)
    );
}

#[test]
fn long_worker_messages_remain_one_compact_row() {
    let items = vec![item(
        TranscriptKind::PeerMessage,
        "Worker · reviewer",
        &"Detailed worker report.\n".repeat(2_000),
    )];
    let rows = project_rows(&items);

    assert_eq!(rows.len(), 1);
    assert!(matches!(rows[0], TranscriptRow::Item { index: 0, .. }));
    assert!(!expanded_by_default(rows[0], &items));
    assert_eq!(estimated_row_height(rows[0], &items), theme().size(24.0));
}

#[test]
fn agent_results_are_collapsed_by_default() {
    let result = item(
        TranscriptKind::AgentResult,
        "Subagent result",
        "Subagent child-1 (idle) returned:\n# Findings\nlong body",
    );
    let items = vec![result];
    let row = project_rows(&items)[0];

    assert!(!expanded_by_default(row, &items));
}

#[test]
fn tool_rows_are_collapsed_by_default_even_while_running_or_failed() {
    let successful_mutation = item(TranscriptKind::Tool, "Edit", "Path: src/main.rs");
    let mut running = item(TranscriptKind::Tool, "Bash", "Command: sleep 1");
    Arc::make_mut(&mut running).streaming = true;
    let mut failed = item(TranscriptKind::Tool, "Write", "Path: denied");
    Arc::make_mut(&mut failed).is_error = true;
    let items = vec![successful_mutation, running, failed];
    let rows = project_rows(&items);

    assert_eq!(rows.len(), 1);
    for row in rows.iter() {
        assert!(!expanded_by_default(*row, &items));
    }
}

#[test]
fn read_groups_stay_collapsed_when_a_call_needs_attention() {
    let successful = item(TranscriptKind::Tool, "Read", "Path: one");
    let mut failed = item(TranscriptKind::Tool, "Read", "Path: two");
    Arc::make_mut(&mut failed).is_error = true;
    let items = vec![successful, failed];
    let rows = project_rows(&items);

    assert!(!expanded_by_default(rows[0], &items));
}

#[test]
fn assistant_turn_after_tool_receives_conclusion_spacing_signal() {
    let items = vec![
        item(TranscriptKind::User, "", "question"),
        item(TranscriptKind::Tool, "Read", "Path: one"),
        item(TranscriptKind::Assistant, "", "answer"),
    ];
    let rows = project_rows(&items);

    assert!(!message_follows_tool(rows[0], &items));
    assert!(message_follows_tool(rows[2], &items));
}

#[test]
fn explicit_disclosure_state_survives_default_changes() {
    let mut running = item(TranscriptKind::Tool, "Edit", "Path: src/main.rs");
    Arc::make_mut(&mut running).streaming = true;
    let row = project_rows(std::slice::from_ref(&running))[0];
    let states = std::collections::HashMap::from([(row.key(), false)]);
    assert!(!resolved_expanded(
        row,
        std::slice::from_ref(&running),
        &states
    ));

    Arc::make_mut(&mut running).streaming = false;
    assert!(!resolved_expanded(
        row,
        std::slice::from_ref(&running),
        &states
    ));
}

#[test]
fn row_position_ignores_content_revision() {
    let original = TranscriptRow::Item {
        index: 3,
        revision: 1,
    };
    let streamed = TranscriptRow::Item {
        index: 3,
        revision: 2,
    };
    let next = TranscriptRow::Item {
        index: 4,
        revision: 2,
    };

    assert!(original.same_position(&streamed));
    assert!(!original.same_position(&next));
    assert_ne!(original, streamed);
}

#[test]
fn streaming_chunk_growth_keeps_stable_row_position() {
    let original = TranscriptRow::MessageChunk {
        index: 3,
        start: 0,
        end: 100,
        block: 0,
        revision: 1,
        first: true,
        last: true,
        fence: None,
    };
    let streamed = TranscriptRow::MessageChunk {
        index: 3,
        start: 0,
        end: 180,
        block: 0,
        revision: 2,
        first: true,
        last: false,
        fence: None,
    };

    assert!(original.same_position(&streamed));
    assert_ne!(original, streamed);
}

#[test]
fn transcript_copy_keeps_pasted_file_links() {
    let mut state = conversation::ConversationState::default();
    state.push_local_user_with_prompt_images(
        "look here\n\nPasted text files:\n- [paste.txt](</tmp/paste.txt>)".into(),
        &[],
        false,
    );
    assert_eq!(
        copy_transcript_items(&state.items, 0..=0),
        "look here\n\n[Pasted text](</tmp/paste.txt>)"
    );
}

#[test]
fn activity_groups_include_thinking_failures_and_approvals() {
    use crate::conversation::{ToolReview, ToolReviewState};
    let mut running = item(TranscriptKind::Tool, "Bash", "Command: sleep 1");
    Arc::make_mut(&mut running).streaming = true;
    let mut failed = item(TranscriptKind::Tool, "Read", "Path: denied");
    Arc::make_mut(&mut failed).is_error = true;
    let mut approval = item(TranscriptKind::Tool, "Bash", "Command: deploy");
    Arc::make_mut(&mut approval).tool_review = Some(ToolReview {
        state: ToolReviewState::Reviewing,
        detail: None,
    });
    let items = vec![
        item(TranscriptKind::Tool, "Read", "Path: one"),
        item(TranscriptKind::Thinking, "", "Inspecting attachments"),
        item(TranscriptKind::Tool, "Bash", "Command: opaque script"),
        running,
        failed,
        approval,
        item(TranscriptKind::Assistant, "", "Done"),
        item(TranscriptKind::Tool, "Read", "Path: two"),
    ];
    let rows = project_rows(&items);
    assert_eq!(rows.len(), 3);
    assert!(matches!(
        rows[0],
        TranscriptRow::ActivityGroup {
            start: 0,
            len: 6,
            ..
        }
    ));
    assert!(matches!(rows[1], TranscriptRow::Item { index: 6, .. }));
    assert!(matches!(rows[2], TranscriptRow::Item { index: 7, .. }));
}

#[test]
fn file_activity_never_crosses_a_message_or_session_notice() {
    let items = vec![
        item(TranscriptKind::Tool, "Edit", "Path: same.rs"),
        item(TranscriptKind::Assistant, "", "Checking the change"),
        item(TranscriptKind::Tool, "Edit", "Path: same.rs"),
        item(TranscriptKind::Notice, "", "Session resumed"),
        item(TranscriptKind::Tool, "Edit", "Path: same.rs"),
    ];
    let rows = project_rows(&items);
    assert_eq!(rows.len(), 5);
    for index in [0, 2, 4] {
        assert!(
            matches!(rows[index], TranscriptRow::Item { index: actual, .. } if actual == index)
        );
    }
}

#[test]
fn failed_tool_completion_keeps_activity_and_disclosure_identity() {
    let mut running = item(TranscriptKind::Tool, "Bash", "Command: opaque");
    Arc::make_mut(&mut running).streaming = true;
    let previous = vec![item(TranscriptKind::Thinking, "", "Working"), running];
    let previous_rows = project_rows(&previous);
    let mut items = previous.clone();
    Arc::make_mut(&mut items[1]).streaming = false;
    Arc::make_mut(&mut items[1]).is_error = true;
    let rows = update_rows_from(&previous_rows, &previous, &items, Some(1));
    assert_eq!(rows, project_rows(&items));
    assert!(rows[0].same_position(&previous_rows[0]));
    assert!(matches!(
        rows[0],
        TranscriptRow::ActivityGroup { len: 2, .. }
    ));
    assert_ne!(rows[0].disclosure_key(), rows[0].key());
    let states = std::collections::HashMap::from([(rows[0].disclosure_key(), true), (0, false)]);
    assert!(resolved_expanded(rows[0], &items, &states));
    assert!(!states[&0]);
    let opened_running_call = std::collections::HashMap::from([(1, true)]);
    assert!(resolved_expanded(rows[0], &items, &opened_running_call));
    let explicitly_closed =
        std::collections::HashMap::from([(1, true), (rows[0].disclosure_key(), false)]);
    assert!(!resolved_expanded(rows[0], &items, &explicitly_closed));
}

#[test]
fn activity_incremental_projection_matches_full_projection_at_every_boundary() {
    let mut running = item(TranscriptKind::Tool, "Bash", "Command: test");
    Arc::make_mut(&mut running).streaming = true;
    let mut failed = item(TranscriptKind::Tool, "Bash", "Command: test");
    Arc::make_mut(&mut failed).is_error = true;
    let sequence = vec![
        item(TranscriptKind::User, "", "Go"),
        item(TranscriptKind::Thinking, "", "Inspect"),
        item(TranscriptKind::Thinking, "", "Inspect further"),
        item(TranscriptKind::Tool, "Read", "Path: one"),
        item(TranscriptKind::Tool, "Bash", "Command: unknown"),
        running,
        failed,
        item(TranscriptKind::Tool, "Read", "Path: two"),
        item(TranscriptKind::Thinking, "", "Review"),
        item(TranscriptKind::Assistant, "", "Finished"),
    ];
    let mut previous = Vec::new();
    let mut rows = project_rows(&previous);
    for next in sequence {
        let mut items = previous.clone();
        items.push(next);
        rows = update_rows_from(&rows, &previous, &items, Some(previous.len()));
        assert_eq!(rows, project_rows(&items));
        previous = items;
    }
    for index in 0..previous.len() {
        let mut changed = previous.clone();
        Arc::make_mut(&mut changed[index]).is_error = !previous[index].is_error;
        let updated = update_rows_from(&rows, &previous, &changed, Some(index));
        assert_eq!(updated, project_rows(&changed), "changed index {index}");
    }
}

#[test]
fn selecting_an_activity_row_copies_every_call_and_thought_in_order() {
    let mut items = PersistentVec::default();
    items.extend([
        item(TranscriptKind::Tool, "Read", "first"),
        item(TranscriptKind::Thinking, "", "second"),
        item(TranscriptKind::Tool, "Bash", "third"),
        item(TranscriptKind::Assistant, "", "fourth"),
    ]);
    let rows = project_rows(&items);
    assert_eq!(
        copy_transcript_row_range(&items, &rows, 0..=0),
        "first\n\nsecond\n\nthird"
    );
    assert_eq!(
        copy_transcript_row_range(&items, &rows, 0..=3),
        "first\n\nsecond\n\nthird\n\nfourth"
    );
    assert!(rows[0].contains_disclosure_key(rows[0].disclosure_key()));
    assert!(rows[0].contains_disclosure_key(2));
    assert!(!rows[0].contains_disclosure_key(3));
}

#[test]
fn tool_completion_metadata_and_approvals_refresh_the_existing_group() {
    use serde_json::json;
    let mut conversation = conversation::ConversationState::default();
    for id in ["first", "second"] {
        conversation.reduce(&json!({"type":"tool_execution_start", "toolCallId":id, "toolName":"bash", "args":{"command":"true"}}));
    }
    let mut rows = project_rows(&conversation.items);
    let group = rows[0];
    let disclosure = std::collections::HashMap::from([(group.disclosure_key(), true)]);
    for event in [
        json!({"type":"tool_execution_end", "toolCallId":"first", "result":{"content":[]}, "isError":false}),
        json!({"type":"tool_metadata_changed", "toolCallId":"first", "toolMetadata":{"category":"execute","title":"Finished tests"}}),
        json!({"type":"tool_review_changed", "toolCallId":"first", "state":"reviewing"}),
        json!({"type":"tool_review_changed", "toolCallId":"first", "state":"blocked"}),
        json!({"type":"tool_review_changed", "toolCallId":"first", "state":"approved"}),
        json!({"type":"message_end", "message":{"role":"toolResult", "toolCallId":"first", "content":[], "isError":false}}),
    ] {
        let before = conversation.items.clone();
        let previous_row = rows[0];
        let changed = conversation.reduce(&event);
        assert_eq!(changed, Some(0));
        rows = update_rows_from(&rows, &before, &conversation.items, changed);
        assert_eq!(rows, project_rows(&conversation.items));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].same_position(&group));
        assert_ne!(rows[0], previous_row);
        assert!(resolved_expanded(rows[0], &conversation.items, &disclosure));
    }
}
#[test]
fn long_inline_images_and_distant_reference_definitions_survive_chunks() {
    let inline = format!("![inline](data:image/png;base64,{})", "a".repeat(20_000));
    let text = format!(
        "{inline}\n\n![reference][picture]\n\n{}\n\n[picture]: /tmp/picture.png\n",
        "some prose\n\n".repeat(1500)
    );
    let chunks = markdown_chunks(&text);
    let rendered: Vec<_> = chunks
        .iter()
        .map(|chunk| markdown_chunk_text(&text, *chunk))
        .collect();
    assert!(rendered.iter().any(|chunk| chunk.contains(&inline)));
    let reference = rendered
        .iter()
        .find(|chunk| chunk.contains("![reference][picture]"))
        .unwrap();
    let root = ::markdown::to_mdast(reference, &::markdown::ParseOptions::gfm()).unwrap();
    assert!(format!("{root:?}").contains("ImageReference"));
}

#[test]
fn html_presentation_actions_keep_the_entire_document() {
    let text = format!(
        "```html\n<!doctype html>\n{}\n<script>document.title='complete'</script>\n```",
        "<p>slide</p>\n".repeat(1000)
    );
    let chunks = markdown_chunks(&text);
    assert_eq!(chunks.len(), 1);
    assert_eq!(markdown_chunk_text(&text, chunks[0]), text);
}

#[test]
fn tool_images_share_activity_groups_and_refresh_on_arrival() {
    let mut image_tool = item(TranscriptKind::Tool, "Generate", "");
    Arc::make_mut(&mut image_tool).images = Arc::new(vec![Arc::new(
        conversation::EncodedImage::new(vec![1, 2, 3], "image/png").unwrap(),
    )]);
    let mut items = PersistentVec::from_iter([
        item(TranscriptKind::Thinking, "", "working"),
        image_tool,
        item(TranscriptKind::Tool, "Read", ""),
    ]);
    let rows = project_rows(&items);
    assert_eq!(rows.len(), 1);
    assert!(matches!(
        rows[0],
        TranscriptRow::ActivityGroup {
            start: 0,
            len: 3,
            ..
        }
    ));
    assert!(!resolved_expanded(rows[0], &items, &Default::default()));
    assert!(estimated_row_height(rows[0], &items) > theme().size(100.0));

    let previous = items.clone();
    let mut changed = items[1].as_ref().clone();
    let image = changed.images[0].clone();
    Arc::make_mut(&mut changed.images).push(image);
    items.set(1, Arc::new(changed));
    let updated = update_rows_from(&rows, &previous, &items, Some(1));
    assert_eq!(updated, project_rows(&items));
    assert_eq!(updated[0].key(), rows[0].key());
    assert_ne!(
        updated[0], rows[0],
        "an arriving image invalidates the group layout"
    );
}

#[test]
fn browser_completion_keeps_surrounding_activity_together() {
    use serde_json::json;
    let state = conversation::ConversationState::from_history(
        Some(crate::agents::Backend::Codex),
        &[
            json!({"role":"assistant","content":[{"type":"toolCall","id":"a","name":"js"}]}),
            json!({"role":"assistant","content":[{"type":"text","text":r#"::browser-complete{title="Inspected the window"}"#}]}),
            json!({"role":"assistant","content":[{"type":"toolCall","id":"b","name":"bash"}]}),
        ],
    );
    let rows = render::project_rows(&state.items);
    assert_eq!(rows.len(), 1);
    assert!(matches!(
        rows[0],
        TranscriptRow::ActivityGroup {
            start: 0,
            len: 3,
            ..
        }
    ));
    assert_eq!(
        copy_transcript_items(&state.items, 1..=1),
        "Inspected the window"
    );
}
