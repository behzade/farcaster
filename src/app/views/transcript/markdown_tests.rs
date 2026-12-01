use super::RecentCache;

#[test]
fn cold_chunk_text_uses_saved_definitions_and_falls_back_for_unindexed_items() {
    use super::{MarkdownChunk, TranscriptMarkdownCache};
    use crate::conversation::markdown_structure::MarkdownStructure;

    let tail = "See [report].";
    let source = format!("[report]: /report\n\n[other]: /other\n\n{tail}");
    let chunk = MarkdownChunk {
        start: source.len() - tail.len(),
        end: source.len(),
        fence: None,
    };
    let mut structure = MarkdownStructure::parse(&source).unwrap();
    assert_eq!(structure.definitions.len(), 2);
    structure.definitions.truncate(1);
    let cache = TranscriptMarkdownCache::with_index(std::sync::Arc::new([(4, structure)].into()));
    let frame_cache = cache.clone();
    assert_eq!(
        frame_cache.chunk_text(4, &source, chunk),
        format!("{tail}\n\n[report]: /report\n")
    );
    for (document, item) in [(&frame_cache, 5), (&TranscriptMarkdownCache::default(), 4)] {
        assert_eq!(
            document.chunk_text(item, &source, chunk),
            format!("{tail}\n\n[report]: /report\n[other]: /other\n")
        );
    }
}

#[test]
fn images_gain_click_targets_without_changing_existing_links_or_code() {
    let source = "![local](a.png)\n\n![ref][image]\n\n[image]: a%20b.png\n\n[![linked](thumb.png)](large.png)\n\n```md\n![code](code.png)\n```";
    let rendered = super::clickable_images(source);
    assert!(rendered.contains("src=\"a.png\""));
    assert!(rendered.contains("src=\"a%20b.png\""));
    assert!(rendered.contains("src=\"thumb.png\""));
    assert!(rendered.contains("](large.png)"));
    assert!(rendered.contains("```md\n![code](code.png)\n```"));
}

#[test]
fn local_html_links_offer_source_but_explicit_source_links_do_not_repeat_it() {
    for path in ["slides.html", "slides.HTM"] {
        assert!(
            super::clickable_images(&format!("[slides]({path})"))
                .contains(&format!("[Edit source](<{path}#L1>)"))
        );
    }
    assert_eq!(
        super::clickable_images("[source](slides.html#L1)"),
        "[source](slides.html#L1)"
    );
    assert_eq!(
        super::clickable_images("[web](https://example.com/slides.html)"),
        "[web](https://example.com/slides.html)"
    );
}

#[test]
fn recently_used_markdown_state_survives_virtualization() {
    let mut cache = RecentCache::new(2);
    let mut parses = 0;
    let (first, first_hit) = cache.get_or_insert_with("final-row", || {
        parses += 1;
        "parsed state"
    });
    let first = *first;
    let _other = cache.get_or_insert_with("other-row", || "other state");
    let (restored, restored_hit) = cache.get_or_insert_with("final-row", || {
        parses += 1;
        "replacement state"
    });

    assert_eq!(first, *restored);
    assert!(!first_hit);
    assert!(restored_hit);
    assert_eq!(parses, 1);
}

#[gpui::test]
fn live_stream_keeps_the_last_parsed_reply_visible(cx: &mut gpui::TestAppContext) {
    use super::TranscriptMarkdownCache;

    cx.update(gpui_component::init);
    let cache = TranscriptMarkdownCache::default();
    let initial = format!(
        "[Report](https://example.com)\n\n{}",
        "paragraph\n\n".repeat(500)
    );
    let updated = format!("{initial}New streamed text.");
    let state = cx.update(|cx| cache.live_stream_state(7, 0, 1, &initial, cx));
    cx.run_until_parked();
    cx.update(|cx| {
        let before = state.read(cx).rendered_text();
        assert!(before.as_str().contains("paragraph"));
        let next = cache.live_stream_state(7, 0, 2, &updated, cx);
        assert_eq!(next.read(cx).rendered_text().as_str(), before.as_str());
        assert_eq!(next, state);
    });
    cx.run_until_parked();
    cx.update(|cx| {
        let rendered = state.read(cx).rendered_text();
        assert_eq!(rendered.source(), updated);
        assert!(rendered.as_str().trim_end().ends_with("New streamed text."));
        let replacement = cache.live_stream_state(7, 0, 3, "Different reply", cx);
        assert_ne!(replacement, state);
        assert_eq!(
            replacement.read(cx).rendered_text().as_str().trim_end(),
            "Different reply"
        );
    });
}

#[test]
fn captions_and_screenshots_on_separate_lines_form_separate_blocks() {
    use markdown::mdast::Node;
    let source = "Transcript:\n![Transcript](transcript.png)\n\nComposer:\n[![Composer](composer.png)](full.png)";
    let rendered = super::clickable_images(source);
    let root = markdown::to_mdast(&rendered, &markdown::ParseOptions::gfm()).unwrap();
    let children = root.children().unwrap();
    assert_eq!(
        children.len(),
        4,
        "each caption and screenshot is its own block"
    );
    for (index, label) in [(0, "Transcript:"), (2, "Composer:")] {
        let Node::Paragraph(paragraph) = &children[index] else {
            panic!("caption paragraph")
        };
        assert!(matches!(&paragraph.children[..], [Node::Text(text)] if text.value == label));
    }
    assert!(
        rendered.contains("](full.png)"),
        "keep the original image link target"
    );
    assert!(
        !rendered.contains("height="),
        "measure each screenshot's aspect ratio"
    );
}

#[test]
fn inline_images_and_list_images_keep_their_surrounding_structure() {
    let source = "Before ![icon](icon.png) after\n\n- Caption:\n  ![list](list.png)\n\n```md\nCaption:\n![example](example.png)\n```";
    let rendered = super::clickable_images(source);
    assert!(rendered.starts_with("Before [<img"));
    assert!(rendered.contains(">](<icon.png>) after"));
    assert!(rendered.contains("- Caption:\n  [<img"));
    assert!(rendered.ends_with("```md\nCaption:\n![example](example.png)\n```"));
}

#[test]
fn markdown_image_previews_shrink_large_images_without_enlarging_small_ones() {
    let directory = tempfile::tempdir().unwrap();
    for (width, height, preview_width, preview_height) in [
        (32, 16, 32, 16),
        (160, 80, 160, 80),
        (1, 1, 1, 1),
        (640, 160, 320, 80),
        (160, 960, 80, 480),
    ] {
        let path = directory.path().join(format!("{width}x{height}.png"));
        image::DynamicImage::new_rgb8(width, height)
            .save(&path)
            .unwrap();
        let source = format!("![preview]({})", path.display());
        let rendered = super::clickable_images(&source);
        assert!(
            rendered.contains(&format!(
                "width=\"{preview_width}\" height=\"{preview_height}\""
            )),
            "unexpected bounds for {width}x{height}: {rendered}"
        );
        assert!(rendered.contains(&format!("](<{}>)", path.display())));
    }
}

#[gpui::test]
fn wide_screenshot_preview_uses_its_aspect_ratio(cx: &mut gpui::TestAppContext) {
    use gpui::{
        AppContext as _, InteractiveElement as _, IntoElement, ParentElement as _, Render,
        Styled as _, div, px,
    };
    use gpui_component::text::{TextView, TextViewState};
    struct Screenshot {
        state: gpui::Entity<TextViewState>,
    }
    impl Render for Screenshot {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            div().size_full().flex().flex_col().items_start().child(
                div()
                    .w(px(400.))
                    .debug_selector(|| "screenshot-document".into())
                    .child(TextView::new(&self.state).image_source(|_| {
                        gpui::ImageSource::Custom(std::sync::Arc::new(|_, _| None))
                    })),
            )
        }
    }
    cx.update(gpui_component::init);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("wide.png");
    image::DynamicImage::new_rgb8(640, 160).save(&path).unwrap();
    let (_, cx) = cx.add_window_view(|_, cx| {
        let source = format!("Caption:\n![wide screenshot]({})", path.display());
        let rendered = super::clickable_images(&source);
        Screenshot {
            state: cx.new(|cx| TextViewState::markdown(&rendered, cx)),
        }
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));
    cx.update(|window, cx| window.draw(cx).clear(cx));
    let bounds = cx.debug_bounds("screenshot-document").unwrap();
    assert!(
        bounds.size.height >= px(100.),
        "the screenshot must remain visible"
    );
    assert!(
        bounds.size.height < px(160.),
        "a 4:1 screenshot should not reserve a 16:9 box: {bounds:?}"
    );
}
