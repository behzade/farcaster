use super::*;
use crate::{
    app::test_support::with_offline_app,
    runtime::{RuntimeEvent, RuntimeSnapshot, TestRuntime},
};
use serde_json::{Value, json};

fn send_history(runtime: &TestRuntime, project: &std::path::Path, messages: &[Value]) {
    let mut conversation = crate::conversation::ConversationState::default();
    conversation.replace_history(messages);
    runtime.send_event(RuntimeEvent::Snapshot {
        generation: 1,
        snapshot: Arc::new(RuntimeSnapshot {
            project: project.into(),
            selected_session: Some(project.join("messages")),
            conversation: Arc::new(conversation),
            document_ready: true,
            ..Default::default()
        }),
    });
}

#[gpui::test]
fn review_shell_blocks_and_quote_partial_selections(cx: &mut gpui::TestAppContext) {
    use crate::app::project::trust::PendingTrustAction;
    use gpui::{MouseButton, point, px};

    with_offline_app(
        concat!(
            module_path!(),
            "::review_shell_blocks_and_quote_partial_selections"
        ),
        cx,
        |cx, app, runtime, project| {
            let message = "Select only some of these words to quote in a reply.";
            let command = "printf '%s\\n' \"$PWD\"";
            send_history(
                runtime,
                project,
                &[
                    json!({"role":"assistant", "content":[{"type":"text","text":message}]}),
                    json!({"role":"assistant", "content":[{"type":"text","text":format!("```bash\n{command}\n```")}]}),
                ],
            );
            cx.update(|window, cx| {
                // Root installs the same cross-row text selection layer as the desktop app.
                window.replace_root(cx, |window, cx| {
                    gpui_base::Root::new(app.clone(), window, cx)
                });
                window.activate_window();
                app.update(cx, |app, cx| {
                    app.sessions.selected_draft = None;
                    app.drain_runtime(cx);
                    app.set_repository_project_execution(project.to_owned(), false, cx);
                    app.composer.focus.focus(window, cx);
                });
                window.draw(cx).clear(cx);
            });
            let code = cx.debug_bounds("transcript-row-1").expect("shell block");
            cx.simulate_mouse_move(code.center(), None, Default::default());
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let run = cx.debug_bounds("run-in-terminal").expect("terminal action");
            cx.simulate_click(run.center(), Default::default());
            let check_review = |cx: &mut gpui::VisualTestContext, expected: &str| {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        let Some(PendingTrustAction::Terminal {
                            review: Some(review),
                            ..
                        }) = &app.project.pending_trust_action
                        else {
                            panic!("expected command review before starting a terminal");
                        };
                        assert_eq!(review.text.as_ref(), expected);
                        app.dismiss_project_trust(window, cx);
                    });
                });
                cx.run_until_parked();
            };
            check_review(cx, command);

            let row = cx
                .debug_bounds("transcript-row-0")
                .expect("assistant reply");
            let start = point(row.left() + theme().size(60.), row.center().y);
            let end = start + point(px(105.), px(0.));
            let select = |cx: &mut gpui::VisualTestContext| {
                cx.simulate_mouse_down(start, MouseButton::Left, Default::default());
                cx.simulate_mouse_move(end, Some(MouseButton::Left), Default::default());
                cx.simulate_mouse_up(end, MouseButton::Left, Default::default());
            };
            let menu = |cx: &mut gpui::VisualTestContext, keys: &str| {
                select(cx);
                cx.simulate_mouse_down(end, MouseButton::Right, Default::default());
                cx.simulate_mouse_up(end, MouseButton::Right, Default::default());
                cx.update(|window, cx| window.draw(cx).clear(cx));
                cx.simulate_keystrokes(keys);
                cx.run_until_parked();
            };
            select(cx);
            let selected = cx.update(gpui_base::TextSelection::selected_text);
            let selected = selected.trim_end_matches('\n');
            assert!(!selected.is_empty() && message.contains(selected) && selected != message);
            cx.simulate_keystrokes(&crate::app::ui::keybindings::application_key("shift-l"));
            cx.run_until_parked();
            menu(cx, "down down enter"); // Quote in reply
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert_eq!(
                    app.composer.input.read(cx).value().as_ref(),
                    format!("> {selected}\n\n").repeat(2)
                );
                assert!(app.composer.focus.is_focused(window));
                assert!(app.workspace.terminal.view().is_none());
            });
            menu(cx, "down down down enter"); // Run selection
            check_review(cx, selected);
        },
    );
}

#[gpui::test]
fn sent_messages_fit_their_content_and_group_until_a_reply(cx: &mut gpui::TestAppContext) {
    with_offline_app(
        concat!(
            module_path!(),
            "::sent_messages_fit_their_content_and_group_until_a_reply"
        ),
        cx,
        |cx, app, runtime, project| {
            send_history(
                runtime,
                project,
                &[
                    json!({"role":"user", "content":"Try this\ngit diff | head"}),
                    json!({"role":"user", "content":"A longer message that wraps. ".repeat(7)}),
                    json!({"role":"user", "content":"More"}),
                    json!({"role":"assistant", "content":[{"type":"text","text":"Done."}]}),
                    json!({"role":"user", "content":"Thanks"}),
                ],
            );
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.selected_draft = None;
                    app.drain_runtime(cx);
                });
                window.draw(cx).clear(cx);
            });

            let [multiline, long, short, next] = [
                "user-bubble-0",
                "user-bubble-1",
                "user-bubble-2",
                "user-bubble-4",
            ]
            .map(|id| cx.debug_bounds(id).expect(id));
            assert!(multiline.size.width < long.size.width);
            assert_eq!(long.right(), short.right());
            assert_eq!(long.top() - multiline.bottom(), theme().space.sm);
            assert_eq!(short.top() - long.bottom(), theme().space.sm);
            let reply = cx.debug_bounds("transcript-row-3").unwrap();
            assert!(next.top() - reply.bottom() > theme().space.sm);
        },
    );
}

fn message_style(source: &str, frozen_chunks: &[&str]) -> gpui::StyleRefinement {
    let mut state = crate::conversation::ConversationState::default();
    let mut item = state
        .push_local_user(source.to_owned(), 0, false)
        .as_ref()
        .clone();
    item.streaming = !frozen_chunks.is_empty();
    item.stream_chunks =
        std::sync::Arc::new(frozen_chunks.iter().map(|&chunk| chunk.into()).collect());
    let mut text = align_message_text(TextView::markdown("message", source.to_owned()), &item);
    gpui::Styled::style(&mut text).clone()
}

#[test]
fn rtl_message_style_applies_to_markdown_text_with_links() {
    let style = message_style("**سلام** [پرونده](README.md) ![عکس](image.png)", &[]);
    assert_eq!(style.text.text_align, Some(gpui::TextAlign::Right));
    assert_eq!(style.text.font_family.as_deref(), Some(FARSI_FONT_FAMILY));
}

#[test]
fn ltr_and_fenced_messages_keep_the_default_text_style() {
    for source in [
        "Hello, سلام",
        "سلام\n\n```text\nexample\n```",
        "```\nسلام",
        "سلام\n\n> ~~~text\n> example\n> ~~~",
    ] {
        let style = message_style(source, &[]);
        assert_eq!(style.text.text_align, None, "{source}");
        assert_eq!(style.text.font_family, None, "{source}");
    }

    let style = message_style("سلام `~~~`", &[]);
    assert_eq!(style.text.text_align, Some(gpui::TextAlign::Right));
}

#[test]
fn stream_alignment_uses_the_same_text_as_the_finished_message() {
    for (frozen, tail, expected) in [
        (["سلام "].as_slice(), "English", Some(gpui::TextAlign::Right)),
        (&["Hello "][..], "سلام", None),
        (&["1. ", "🙂 "][..], "سلام", Some(gpui::TextAlign::Right)),
        (&["سلام\n\n``"][..], "`text\ncode", None),
    ] {
        let stream = message_style(tail, frozen);
        let finished = message_style(&format!("{}{tail}", frozen.concat()), &[]);
        assert_eq!(stream.text.text_align, expected);
        assert_eq!(stream.text.text_align, finished.text.text_align);
        assert_eq!(stream.text.font_family, finished.text.font_family);
    }
}

#[test]
fn invocation_tooltip_normalizes_whitespace_and_limits_unicode_characters() {
    let mut state = crate::conversation::ConversationState::default();
    state.reduce_deferred(&serde_json::json!({
        "type":"message_start", "message":{"role":"user", "content":"$example"}
    }));
    let mut item = state.items[0].as_ref().clone();
    item.invocation = Some("  hello\t世界\u{a0}there\n ".into());
    assert_eq!(
        invocation_tooltip_text(&item).as_deref(),
        Some("Prompt expansion: hello 世界 there")
    );
    for (length, suffix) in [(320, ""), (321, "…")] {
        item.invocation = Some("界".repeat(length));
        assert_eq!(
            invocation_tooltip_text(&item),
            Some(format!("Prompt expansion: {}{suffix}", "界".repeat(320)))
        );
    }
}
