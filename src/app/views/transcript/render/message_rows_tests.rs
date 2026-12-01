use super::*;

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
