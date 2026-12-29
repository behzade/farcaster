use super::*;
use gpui::{AppContext as _, Context, EntityInputHandler as _, Focusable as _, Render};
use gpui_component::input::{InputEvent, TextDecoration};

struct InputHarness {
    input: Entity<EditorState>,
    presentation: ComposerPresentation,
    decorations: TextDecorationCollection,
    submissions: usize,
    _subscription: gpui::Subscription,
}

impl Render for InputHarness {
    fn render(&mut self, _: &mut gpui::Window, _: &mut Context<Self>) -> impl IntoElement {
        composer_editor(&self.input, composer_line_height() * 8)
    }
}

#[gpui::test]
fn composer_remains_plain_text_and_restores_highlights_after_draft_replacement(
    cx: &mut gpui::TestAppContext,
) {
    cx.update(gpui_component::init);
    let (view, cx) = cx.add_window_view(|window, cx| {
        let input = cx.new(|cx| crate::app::bootstrap::composer_input(window, cx));
        input.read(cx).focus_handle(cx).focus(window, cx);
        let decorations = input.update(cx, |input, cx| {
            input.create_decorations_collection(Vec::new(), cx)
        });
        let subscription = cx.subscribe(&input, |this: &mut InputHarness, _, event, _| {
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                this.submissions += 1;
            }
        });
        InputHarness {
            input,
            presentation: ComposerPresentation::default(),
            decorations,
            submissions: 0,
            _subscription: subscription,
        }
    });
    cx.simulate_input("  /skill فارسی");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("(");
    cx.update(|window, cx| {
        view.update(cx, |view, cx| {
            assert_eq!(view.input.read(cx).value().as_ref(), "  /skill فارسی\n(");
            assert_eq!(view.submissions, 0);
            let skill = 2..8;
            let expected = std::slice::from_ref(&skill);
            let decorations = vec![TextDecoration::new(
                skill.clone(),
                gpui::HighlightStyle {
                    color: Some(theme().colors.skill.into()),
                    ..Default::default()
                },
            )];
            let value = view.input.read(cx).value();
            view.presentation
                .update_highlights(&view.decorations, &value, decorations.clone(), cx);
            assert_eq!(view.decorations.get_ranges(cx), expected);
            view.input
                .update(cx, |input, cx| input.set_value(value.clone(), window, cx));
            view.presentation
                .update_highlights(&view.decorations, &value, decorations.clone(), cx);
            assert_eq!(view.decorations.get_ranges(cx), expected);
            ComposerPresentation::default().update_highlights(
                &view.decorations,
                &value,
                Vec::new(),
                cx,
            );
            assert!(view.decorations.get_ranges(cx).is_empty());
            view.presentation
                .update_highlights(&view.decorations, &value, decorations, cx);
            assert_eq!(view.decorations.get_ranges(cx), expected);
            view.input.update(cx, |input, cx| {
                input.set_selected_range(skill, cx);
                input.replace_text_in_range(None, "سلام", window, cx);
            });
            assert_eq!(view.input.read(cx).value().as_ref(), "  سلام فارسی\n(");
        })
    });
    cx.simulate_keystrokes(&crate::app::ui::keybindings::application_key("z"));
    cx.update(|_, cx| {
        assert_eq!(
            view.read(cx).input.read(cx).value().as_ref(),
            "  /skill فارسی\n("
        )
    });
    cx.simulate_keystrokes("enter");
    cx.update(|_, cx| assert_eq!(view.read(cx).submissions, 1));
}

#[gpui::test]
fn composer_paste_preserves_markdown_code_and_selection(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::composer_paste_preserves_markdown_code_and_selection"
        ),
        cx,
        |cx, app, _, _| {
            let samples = [
                "upstream/ghostty/    # unchanged files\npatches/ghostty/     # our changes\nshim/               # C adapters\nsrc/                # Rust code",
                "fn collect<T: Clone>(items: &[T]) -> Vec<Option<T>> {\n\titems.iter().cloned().map(Some).collect()\n}",
                "# Heading\n\n```rust\nlet x: Vec<T> = vec![];\n```\n\n**bold** & <tag> فارسی",
            ];
            let input = cx.update(|window, cx| {
                window.activate_window();
                let input = app.read(cx).composer.input.clone();
                input.read(cx).focus_handle(cx).focus(window, cx);
                input
            });
            for sample in samples {
                cx.update(|window, cx| {
                    input.update(cx, |input, cx| {
                        input.set_value("before REPLACE after", window, cx);
                        input.set_selected_range(7..14, cx);
                    });
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(sample.to_owned()));
                    window.draw(cx).clear(cx);
                });
                cx.simulate_keystrokes(&crate::app::ui::keybindings::application_key("v"));
                cx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                    assert_eq!(
                        input.read(cx).value().as_ref(),
                        format!("before {sample} after")
                    );
                    assert!(app.read(cx).current_composer_files().is_empty());
                });
                cx.simulate_keystrokes(&crate::app::ui::keybindings::application_key("z"));
                cx.update(|_, cx| {
                    assert_eq!(input.read(cx).value().as_ref(), "before REPLACE after");
                });
            }
        },
    );
}

#[gpui::test]
fn composer_grows_with_wrapping_and_caps_at_eight_rows(cx: &mut gpui::TestAppContext) {
    let cx = cx.add_empty_window();
    cx.update(|window, _| {
        let line_height = composer_line_height();
        assert_eq!(
            composer_height(&"".into(), Some(px(100.)), window),
            line_height
        );
        assert_eq!(
            composer_height(&"one\ntwo\nthree".into(), Some(px(100.)), window),
            line_height * 3
        );
        let text = "word ".repeat(20).into();
        assert!(
            composer_height(&text, Some(px(100.)), window)
                > composer_height(&text, Some(px(800.)), window)
        );
        assert_eq!(
            composer_height(&"line\n".repeat(100).into(), Some(px(100.)), window),
            line_height * 8
        );
    });
}

#[gpui::test]
fn typing_through_wrapping_keeps_composer_position_and_text_scroll_stable(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::typing_through_wrapping_keeps_composer_position_and_text_scroll_stable"
        ),
        cx,
        |cx, app, _, _| {
            cx.simulate_resize(gpui::size(px(1_600.), px(900.)));
            cx.update(|window, cx| {
                window.activate_window();
                app.update(cx, |app, cx| {
                    app.composer.focus.focus(window, cx);
                    cx.notify();
                });
                window.draw(cx).clear(cx);
            });
            cx.update(|window, cx| window.draw(cx).clear(cx));
            let frame = cx.debug_bounds("composer-frame").expect("composer frame");
            let input = cx.update(|_, cx| app.read(cx).composer.input.clone());
            // Text can wrap within the minimum height before the frame grows.
            let line = composer_line_height();
            let t = theme();
            let overhead = (t.border + t.space.sm) * 2. + t.space.xs + t.controls.icon_button;
            assert_eq!(frame.size.height, t.layout.composer_min);
            let chars = 300;
            for i in 0..chars {
                cx.simulate_input("w");
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let current = cx.debug_bounds("composer-frame").expect("composer frame");
                cx.update(|_, cx| {
                    let input = input.read(cx);
                    assert_eq!(
                        current.center(),
                        frame.center(),
                        "typing character {i} moved composer"
                    );
                    assert_eq!(current.size.width, frame.size.width);
                    let text = input.range_to_bounds(&(0..i + 1)).expect("rendered text");
                    assert_eq!(
                        current.size.height,
                        (editor_height(text.size.height) + overhead).max(t.layout.composer_min),
                        "composer did not grow with the text at character {i}"
                    );
                    assert_eq!(
                        input.scroll_offset(),
                        point(px(0.), px(0.)),
                        "typing character {i} scrolled short text"
                    );
                });
            }
            cx.update(|_, cx| {
                let input = input.read(cx);
                assert_eq!(input.value().len(), chars);
                assert!(
                    input
                        .range_to_bounds(&(0..chars))
                        .is_some_and(|text| text.size.height > line)
                );
            });
        },
    );
}

#[gpui::test]
fn composer_text_attachments_and_controls_share_an_inset(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::composer_text_attachments_and_controls_share_an_inset"
        ),
        cx,
        |cx, app, _, _| {
            cx.simulate_resize(gpui::size(px(1_240.), px(820.)));
            for (text, attachment, running, context) in [
                ("", false, false, false),
                ("one", false, false, false),
                ("", false, true, false),
                ("one", false, true, false),
                ("one", false, false, true),
                ("", true, false, true),
                ("", true, true, true),
                ("one", true, false, true),
            ] {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.sessions.selected_draft = None;
                        app.workspace.voice.available = true;
                        std::sync::Arc::make_mut(
                            &mut std::sync::Arc::make_mut(&mut app.snapshot).conversation,
                        )
                        .running = running;
                        std::sync::Arc::make_mut(&mut app.snapshot).stats = if context {
                            serde_json::json!({"contextUsage": {"tokens": 25_000, "contextWindow": 200_000}})
                        } else {
                            serde_json::Value::Null
                        };
                        if attachment {
                            let file = crate::app::composer::ComposerFile::store(
                                "paste.txt", b"pasted text".as_slice(),
                            ).expect("test paste");
                            app.composer.files.insert(
                                app.composer.sessions.current_target().to_owned(),
                                vec![file],
                            );
                        }
                        app.composer
                            .input
                            .update(cx, |input, cx| input.set_value(text, window, cx));
                        app.notify_composer(cx);
                        cx.notify();
                    });
                    window.draw(cx).clear(cx);
                });
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let frame = cx.debug_bounds("composer-frame").expect("composer frame");
                let mic = cx.debug_bounds("composer-mic");
                let arrow = cx.debug_bounds("composer-primary-action");
                let stop = cx.debug_bounds("composer-stop");
                assert_eq!(mic.is_some(), text.is_empty());
                assert_eq!(arrow.is_some(), !text.is_empty() || attachment);
                assert_eq!(stop.is_some(), running);
                let primary = arrow.or(mic).expect("send or record");
                let runtime = cx
                    .debug_bounds("composer-runtime-content")
                    .expect("runtime controls");
                let (input, text_left) = cx.update(|_, cx| {
                    let input = app.read(cx).composer.input.read(cx);
                    (
                        input.input_bounds(),
                        input
                            .range_to_bounds(&(0..text.len()))
                            .map(|bounds| bounds.left()),
                    )
                });
                let left = frame.left() + theme().border + theme().space.md;
                assert_eq!(
                    input.left() + px(6.),
                    left,
                    "editor gutter and placeholder inset"
                );
                if let Some(text_left) = text_left {
                    assert_eq!(text_left, left, "rendered text inset");
                }
                let add = cx
                    .debug_bounds("composer-attach")
                    .expect("attachment control");
                assert!(cx.debug_bounds("composer-usage-trigger").is_none());
                let context_trigger = cx.debug_bounds("composer-context-trigger");
                assert_eq!(context_trigger.is_some(), context);
                assert!(
                    cx.debug_bounds("composer-status").is_none(),
                    "no extra status row without a mode"
                );
                if let Some(context) = context_trigger {
                    assert_eq!(context.top(), add.top(), "context shares the control row");
                    assert_eq!(
                        context.size, add.size,
                        "context uses the shared target size"
                    );
                    assert!(context.bottom() < frame.bottom());
                    assert!(
                        context.right() <= runtime.left(),
                        "context precedes model identity"
                    );
                }
                assert_eq!(
                    add.left() - frame.left(),
                    frame.bottom() - add.bottom(),
                    "attachment control has equal side and bottom insets"
                );
                assert_eq!(
                    add.left(),
                    frame.left() + theme().border + theme().space.sm,
                    "toolbar shares the frame inset"
                );
                assert_eq!(
                    frame.right() - primary.right(),
                    frame.bottom() - primary.bottom(),
                    "action control has equal side and bottom insets"
                );
                assert!(
                    runtime.left() >= add.right(),
                    "runtime follows the add control"
                );
                let settings = cx
                    .debug_bounds("composer-runtime-controls")
                    .expect("runtime settings group");
                let mut right = settings.right();
                let extra_mic = mic.filter(|_| attachment);
                for action in [extra_mic, stop, Some(primary)].into_iter().flatten() {
                    assert_eq!(action.top(), add.top(), "toolbar controls share a row");
                    assert_eq!(action.size, add.size, "action uses the shared control size");
                    assert_eq!(
                        action.left() - right,
                        theme().space.sm,
                        "no reserved button gaps"
                    );
                    right = action.right();
                }
                assert!(
                    settings.left() - add.right() >= theme().space.md,
                    "attachments stay separate from settings"
                );
                if attachment {
                    let card = cx
                        .debug_bounds("composer-attachment-card")
                        .expect("attachment card");
                    assert_eq!(card.left(), left, "attachment inset");
                    assert_eq!(card.top(), frame.top() + theme().border + theme().space.md);
                    assert_eq!(input.top() - card.bottom(), theme().space.md);
                } else {
                    assert_eq!(input.top(), frame.top() + theme().border + theme().space.md);
                    assert_eq!(frame.size.height, theme().layout.composer_min);
                    assert!(add.top() >= input.top() + composer_line_height());
                }
            }
            let context = cx
                .debug_bounds("composer-context-trigger")
                .expect("context control");
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let snapshot = std::sync::Arc::make_mut(&mut app.snapshot);
                    snapshot.stats = serde_json::Value::Null;
                    std::sync::Arc::make_mut(&mut snapshot.conversation).compacting = true;
                    app.notify_composer(cx);
                });
                window.draw(cx).clear(cx);
            });
            assert_eq!(cx.debug_bounds("composer-context-trigger"), Some(context));
            let hint = (0..64)
                .find_map(|_| {
                    cx.update(|window, cx| {
                        window.focus_next(cx);
                        window.draw(cx).clear(cx);
                    });
                    cx.debug_bounds("composer-compaction-focus-hint")
                })
                .expect("keyboard focus shows the compaction tooltip");
            assert!(hint.bottom() <= context.top());
            cx.simulate_click(context.center(), Default::default());
            cx.update(|window, cx| window.draw(cx).clear(cx));
            assert!(cx.debug_bounds("composer-usage-details").is_some());
        },
    );
}

#[gpui::test]
fn composer_clicks_focus_blank_space_and_keep_visible_text_in_place(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::composer_clicks_focus_blank_space_and_keep_visible_text_in_place"
        ),
        cx,
        |cx, app, _, _| {
            cx.simulate_resize(gpui::size(px(900.), px(700.)));
            let draw = |cx: &mut gpui::VisualTestContext| {
                cx.update(|window, cx| window.draw(cx).clear(cx));
            };
            let input = cx.update(|window, cx| {
                let input = app.read(cx).composer.input.clone();
                input.update(cx, |input, cx| {
                    input.set_value("one\ntwo\nthree", window, cx);
                    input.set_selected_range(0..0, cx);
                });
                input
            });
            draw(cx);
            draw(cx);
            cx.update(|window, cx| {
                let input = input.read(cx);
                assert_eq!(input.line_height(), Some(theme().type_scale.line_composer));
                let text = "one";
                let expected = window.text_system().shape_line(
                    text.into(),
                    theme().type_scale.reading,
                    &[gpui::TextRun {
                        len: text.len(),
                        font: gpui::font(UI_FONT_FAMILY),
                        color: theme().colors.text.into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                );
                assert!(
                    (input.range_to_bounds(&(0..3)).unwrap().size.width - expected.width).abs()
                        < px(0.01)
                );
            });
            for draft in [true, false] {
                if !draft {
                    app.update(cx, |app, cx| {
                        app.sessions.selected_draft = None;
                        app.notify_composer(cx);
                        cx.notify();
                    });
                    draw(cx);
                }
                let bounds = cx.update(|_, cx| input.read(cx).input_bounds());
                for position in [
                    point(bounds.right() - px(20.), bounds.top() + px(10.)),
                    point(bounds.left() - px(10.), bounds.top() + px(10.)),
                ] {
                    cx.update(|window, cx| window.blur(cx));
                    draw(cx);
                    cx.simulate_click(position, Default::default());
                    cx.update(|window, cx| {
                        assert!(
                            input.read(cx).focus_handle(cx).is_focused(window),
                            "blank click at {position:?}, draft={draft} must focus composer"
                        );
                    });
                }
            }
            let bounds = cx.update(|_, cx| input.read(cx).input_bounds());
            cx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: bounds.center(),
                delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-1_000.))),
                ..Default::default()
            });
            draw(cx);
            cx.update(|_, cx| {
                assert_eq!(
                    input.read(cx).scroll_offset().y,
                    px(0.),
                    "short text must not scroll into empty editor rows"
                );
            });
            cx.update(|window, cx| {
                input.update(cx, |input, cx| {
                    input.set_value("word\n".repeat(12), window, cx);
                    input.set_selected_range(0..0, cx);
                    input.set_scroll_offset(point(px(0.), px(0.)), cx);
                });
            });
            draw(cx);
            draw(cx);
            let (bounds, line_height) = cx.update(|_, cx| {
                let input = input.read(cx);
                assert_eq!(input.scroll_offset().y, px(0.));
                assert_eq!(
                    input.input_bounds().size.height,
                    input.line_height().unwrap() * 8.
                );
                (input.input_bounds(), input.line_height().unwrap())
            });
            cx.simulate_click(
                bounds.origin + point(px(8.), line_height * 7.5),
                Default::default(),
            );
            draw(cx);
            cx.update(|window, cx| {
                let input = input.read(cx);
                assert_eq!(input.cursor_position().line, 7);
                assert!(input.focus_handle(cx).is_focused(window));
                assert_eq!(
                    input.scroll_offset().y,
                    px(0.),
                    "clicking visible text must not scroll it"
                );
            });
        },
    );
}

#[gpui::test]
fn completion_popup_keeps_composer_size_and_tab_and_enter_only_insert(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::completion_popup_keeps_composer_size_and_tab_and_enter_only_insert"
        ),
        cx,
        |cx, app, runtime, _| {
            cx.update(|window, cx| {
                window.activate_window();
                app.update(cx, |app, cx| {
                    app.set_surface(crate::app::AppSurface::Chat, cx);
                    std::sync::Arc::make_mut(&mut app.snapshot).commands =
                        vec![crate::protocol::SlashCommand {
                            name: "skill:review".into(),
                            description: None,
                            source: crate::protocol::SlashCommandSource::Skill,
                        }];
                    app.composer.focus.focus(window, cx);
                    cx.notify();
                });
                window.draw(cx).clear(cx);
            });
            cx.run_until_parked();
            let baseline = cx.debug_bounds("composer-frame").unwrap();
            for key in ["tab", "enter"] {
                cx.update(|window, cx| {
                    app.read(cx)
                        .composer
                        .input
                        .clone()
                        .update(cx, |input, cx| input.set_value("", window, cx));
                });
                cx.simulate_input("$rev");
                cx.update(|window, cx| {
                    window.draw(cx).clear(cx);
                });
                cx.run_until_parked();
                let frame = cx.debug_bounds("composer-frame").unwrap();
                let popup = cx.debug_bounds("composer-completions").expect("popup");
                assert_eq!(frame.size.height, baseline.size.height);
                assert!(
                    popup.top() > frame.top() && popup.bottom() <= frame.bottom(),
                    "popup belongs inside the composer below its input line"
                );
                while runtime.try_recv_command().is_some() {}
                cx.simulate_keystrokes(key);
                cx.update(|_, cx| {
                    assert_eq!(
                        app.read(cx).composer.input.read(cx).value().as_ref(),
                        "$review "
                    )
                });
                assert!(
                    runtime.try_recv_command().is_none(),
                    "completion must not send a prompt"
                );
            }
            cx.update(|window, cx| {
                app.read(cx)
                    .composer
                    .input
                    .clone()
                    .update(cx, |input, cx| input.set_value("", window, cx));
            });
            cx.simulate_input("$rev");
            cx.simulate_keystrokes("escape");
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                assert!(app.read(cx).views.composer.read(cx).completions_dismissed());
                assert_eq!(
                    app.read(cx).composer.input.read(cx).value().as_ref(),
                    "$rev"
                );
            });
            assert!(cx.debug_bounds("composer-completions").is_none());
            cx.simulate_input("i");
            cx.update(|_, cx| {
                assert!(!app.read(cx).views.composer.read(cx).completions_dismissed())
            });
        },
    );
}
