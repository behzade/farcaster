use super::*;
use gpui::KeyUpEvent;

fn recording_for(duration: Duration, cx: &mut gpui::App) -> VoiceCapture {
    VoiceCapture::Recording(Recording::new(
        Instant::now() - duration,
        async_channel::bounded(1).1,
        cx,
    ))
}

fn active_input(app: &mut FarcasterApp) -> &mut Input {
    app.workspace
        .voice
        .input
        .as_mut()
        .expect("active voice input")
}

fn input(project: &Path, target: &str) -> Input {
    Input {
        id: "recording".into(),
        attachments: AttachmentSelection::default(),
        destination: CodeDestination {
            target: target.into(),
            session: None,
            label: "Current chat".into(),
            harness: None,
        },
        project: project.into(),
        context: None,
        capturing_context: false,
        transcript: None,
        recorder: hex::Dictation::stub(),
        capture: VoiceCapture::Starting,
        in_composer: false,
    }
}

#[gpui::test]
fn chat_voice_arms_and_sends_without_editor_context(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::chat_voice_arms_and_sends_without_editor_context"
        ),
        cx,
        |cx, app, runtime, project| {
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.workspace.surface = AppSurface::Chat;
                    app.workspace.voice.available = true;
                    app.chat_composer_focus(cx).focus(window, cx);
                    assert!(app.workspace.editor.view.is_none());
                });
                window.draw(cx).clear(cx);
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let event = gpui::ModifiersChangedEvent {
                        modifiers: shortcut::modifier_binding(app.voice_shortcut()).unwrap(),
                        ..Default::default()
                    };
                    app.voice_modifiers_changed(&event, window, cx);
                    assert!(
                        app.workspace.voice.input.is_some(),
                        "start without a timer tick"
                    );
                    app.release_voice_shortcut(cx);
                    assert!(
                        app.workspace.voice.input.is_none(),
                        "discard the short capture"
                    );
                });
            });
            default_shortcut(cx, app, false);
            while runtime.try_recv_command().is_some() {}
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let target = app.composer.sessions.current_target().to_owned();
                    app.workspace.voice.input = Some(Input {
                        transcript: Some("  What changed?  ".into()),
                        ..input(&project, &target)
                    });
                    app.submit_voice_if_ready(window, cx);
                    assert!(app.workspace.voice.input.is_none());
                    assert!(app.workspace.code_tasks.notice_message().is_none());
                    let crate::runtime::RuntimeCommand::SendToSession {
                        target: sent_target,
                        message,
                        submission_id,
                        ..
                    } = runtime.try_recv_command().expect("voice submission")
                    else {
                        panic!("expected SendToSession")
                    };
                    assert_eq!(sent_target, target);
                    assert_eq!(message, "What changed?");
                    assert_eq!(
                        app.workspace.voice.pending.get(&submission_id),
                        Some(&target)
                    );
                    let session = project.join("thread");
                    app.workspace.voice.submission_result(
                        Some(&submission_id),
                        true,
                        Some(&session),
                    );
                    app.speak_voice_reply(
                        "A brief answer.",
                        Some(&(session.clone(), project.into())),
                        cx,
                    );
                    assert!(app.workspace.voice.speech.is_none());
                    assert!(!app.workspace.voice.replies.contains(&session));
                })
            });
        },
    );
}

#[gpui::test]
fn chat_voice_sends_only_original_attachments_and_recovers_a_rejected_send(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{
        app::composer::{ComposerImage, ComposerPaste},
        protocol::PromptImage,
        runtime::RuntimeCommand,
    };
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::chat_voice_sends_only_original_attachments_and_recovers_a_rejected_send"
        ),
        cx,
        |cx, app, runtime, project| {
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            while runtime.try_recv_command().is_some() {}
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.workspace.surface = AppSurface::Chat;
                    app.workspace.voice.available = true;
                    let buffer = app.composer.sessions.current_buffer().to_owned();
                    let image = || {
                        ComposerImage::from_prompt(PromptImage::new(
                            "AQID".into(),
                            "image/png".into(),
                        ))
                        .expect("test image")
                    };
                    let file = ComposerPaste {
                        path: project.join("voice.txt"),
                        content: "attached content".into(),
                        line_count: 1,
                    };
                    app.composer
                        .images
                        .insert(buffer.clone(), vec![image(), image()]);
                    app.composer
                        .pastes
                        .insert(buffer.clone(), vec![file.clone()]);
                    app.save_composer_attachments(&buffer);
                    app.composer.input.update(cx, |input, cx| {
                        input.set_value("unfinished draft", window, cx)
                    });
                    app.start_voice(window, cx);
                    // Replace a removed image with an identical new paste during transcription.
                    app.remove_composer_image(1, cx);
                    let later = image();
                    app.composer
                        .images
                        .get_mut(&buffer)
                        .expect("images kept in the original draft")
                        .push(later.clone());
                    active_input(app).transcript = Some("Describe this".into());
                    app.submit_voice_if_ready(window, cx);
                    let RuntimeCommand::SendToSession {
                        images,
                        message,
                        submission_id,
                        ..
                    } = runtime.try_recv_command().expect("voice submission")
                    else {
                        panic!("expected SendToSession")
                    };
                    assert_eq!(images, std::slice::from_ref(&later.prompt));
                    assert!(message.starts_with("Describe this\n\n"));
                    assert_eq!(message.matches("attached content").count(), 1);
                    assert_eq!(
                        app.composer.input.read(cx).value().as_ref(),
                        "unfinished draft"
                    );
                    assert_eq!(app.current_composer_images().len(), 1);
                    assert!(std::sync::Arc::ptr_eq(
                        &app.current_composer_images()[0].preview,
                        &later.preview
                    ));
                    assert!(app.current_composer_pastes().is_empty());
                    let pending = app
                        .composer
                        .pending_submissions
                        .get_mut(&submission_id)
                        .expect("pending voice submission");
                    assert_eq!(pending.text, "Describe this");
                    pending.result =
                        Some((crate::agents::PromptOutcome::RejectedBeforeAcceptance, None));
                    app.resolve_pending_submission(window, cx);
                    let text = app.composer.input.read(cx).value().to_string();
                    assert!(
                        text.starts_with("unfinished draft") && text.ends_with("Describe this")
                    );
                    assert!(!text.contains("attached content"));
                    assert_eq!(app.current_composer_images().len(), 2);
                    assert_eq!(app.current_composer_pastes(), &[file]);
                });
            });
        },
    );
}

#[gpui::test]
fn delayed_voice_uses_the_starting_chat_and_leaves_the_next_chat_alone(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{
        app::composer::ComposerImage,
        protocol::PromptImage,
        runtime::{RuntimeCommand, RuntimeEvent},
    };
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::delayed_voice_uses_the_starting_chat_and_leaves_the_next_chat_alone"
        ),
        cx,
        |cx, app, runtime, _| {
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            while runtime.try_recv_command().is_some() {}
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.workspace.surface = AppSurface::Chat;
                    app.workspace.voice.available = true;
                    let original = app.composer.sessions.current_buffer().to_owned();
                    let image = ComposerImage::from_prompt(PromptImage::new(
                        "AQID".into(),
                        "image/png".into(),
                    ))
                    .expect("test image");
                    app.composer
                        .images
                        .insert(original.clone(), vec![image.clone()]);
                    app.save_composer_attachments(&original);
                    app.start_voice(window, cx);
                    active_input(app).transcript = Some("  ".into());
                    app.submit_voice_if_ready(window, cx);
                    assert!(app.has_composer_images());
                    assert!(runtime.try_recv_command().is_none());
                    let other = crate::sessions::draft_target("other");
                    app.start_composer_voice(window, cx);
                    assert!(matches!(
                        app.workspace.voice.composer_voice(),
                        Some(VoiceCapture::Starting)
                    ));
                    app.switch_composer_target(other.clone(), window, cx);
                    assert!(app.workspace.voice.input.is_none());
                    app.switch_composer_target(original.clone(), window, cx);
                    app.start_composer_voice(window, cx);
                    active_input(app).capture = recording_for(MIN_RECORDING, cx);
                    app.submit_composer(
                        crate::app::composer::submissions::ComposerSubmit::FollowUp,
                        window,
                        cx,
                    );
                    assert!(runtime.try_recv_command().is_none());
                    assert!(app.has_composer_images());
                    app.send_composer_voice(cx);
                    assert!(matches!(
                        app.workspace.voice.composer_voice(),
                        Some(VoiceCapture::Transcribing)
                    ));
                    app.switch_composer_target(other.clone(), window, cx);
                    assert!(app.workspace.voice.composer_voice().is_none());
                    app.composer
                        .images
                        .insert(other.clone(), vec![image.clone()]);
                    app.save_composer_attachments(&other);
                    active_input(app).transcript = Some("What is here?".into());
                    app.submit_voice_if_ready(window, cx);
                    let RuntimeCommand::SendToSession {
                        target,
                        images,
                        submission_id,
                        ..
                    } = runtime.try_recv_command().expect("voice submission")
                    else {
                        panic!("expected SendToSession")
                    };
                    assert_eq!(target, original);
                    assert_eq!(images, [image.prompt]);
                    assert!(!app.composer.images.contains_key(&original));
                    assert_eq!(app.composer.sessions.attachments_for(&original).len(), 1);
                    runtime.send_event(RuntimeEvent::PromptResult {
                        submission_id: Some(submission_id),
                        target,
                        outcome: crate::agents::PromptOutcome::Accepted,
                        session: None,
                    });
                    app.drain_runtime(cx);
                    app.resolve_pending_submission(window, cx);
                    assert!(app.composer.sessions.attachments_for(&original).is_empty());
                    assert_eq!(app.composer.sessions.attachments_for(&other).len(), 1);
                    assert_eq!(app.current_composer_images().len(), 1);
                });
            });
        },
    );
}

#[gpui::test]
fn unavailable_or_disabled_voice_preserves_the_navigation_prefix(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::unavailable_or_disabled_voice_preserves_the_navigation_prefix"
        ),
        cx,
        |cx, app, _, _| {
            cx.run_until_parked();
            for (available, enabled) in [(false, true), (true, false)] {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.workspace.voice.available = available;
                        app.settings.voice_enabled = enabled;
                        app.navigation.chat.activation.clear();
                        app.chat_composer_focus(cx).focus(window, cx);
                        assert!(!app.voice_key_down(
                            &gpui::Keystroke::parse("ctrl-'").unwrap(),
                            window,
                            cx,
                        ));
                        assert!(app.workspace.voice.key_down.is_none());
                    });
                    window.draw(cx).clear(cx);
                    window.dispatch_keystroke(gpui::Keystroke::parse("ctrl-g").unwrap(), cx);
                    assert!(!matches!(
                        app.read(cx).workspace.voice.gesture,
                        Gesture::Pressed { .. }
                    ));
                    assert!(app.read(cx).navigation.chat.activation.hint().is_none());
                });
                cx.simulate_event(KeyUpEvent {
                    keystroke: gpui::Keystroke::parse("g").unwrap(),
                });
                cx.update(|_, cx| {
                    assert!(app.read(cx).navigation.chat.activation.hint().is_some());
                });
            }
        },
    );
}

#[gpui::test]
fn editor_voice_waits_for_capture_before_submitting(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::editor_voice_waits_for_capture_before_submitting"
        ),
        cx,
        |cx, app, runtime, project| {
            while runtime.try_recv_command().is_some() {}
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.workspace.voice.input = Some(Input {
                        capturing_context: true,
                        transcript: Some("Explain this".into()),
                        ..input(&project, app.composer.sessions.current_target())
                    });
                    app.submit_voice_if_ready(window, cx);
                    assert!(runtime.try_recv_command().is_none());
                    let input = app.workspace.voice.input.as_mut().unwrap();
                    input.context = Some(CodeContext {
                        path: "/project/main.rs".into(),
                        cursor_line: 7,
                        cursor_column: 2,
                        anchor_line: 7,
                        anchor_column: 2,
                        mode: "n".into(),
                        text: "unsaved()".into(),
                        modified: true,
                    });
                    input.capturing_context = false;
                    app.submit_voice_if_ready(window, cx);
                    let crate::runtime::RuntimeCommand::SendToSession { message, .. } =
                        runtime.try_recv_command().expect("voice submission")
                    else {
                        panic!("expected SendToSession")
                    };
                    assert_eq!(
                        message,
                        "Explain this\n\n/project/main.rs:7:2\n```\nunsaved()\n```"
                    );
                })
            });
        },
    );
}

#[test]
fn only_accepted_voice_submissions_enable_a_spoken_reply() {
    let mut voice = VoiceState::default();
    let path = Path::new("/project/thread");
    voice.pending.insert("voice".into(), "target".into());
    voice.submission_result(Some("typed"), true, Some(path));
    assert!(voice.replies.is_empty());
    assert!(voice.pending.contains_key("voice"));
    voice.submission_result(Some("voice"), true, Some(path));
    assert!(voice.replies.remove(path));
    assert!(!voice.replies.remove(path), "a reply is only spoken once");
}

#[test]
fn failed_or_stopped_submissions_do_not_speak_a_later_reply() {
    let mut voice = VoiceState::default();
    let path = Path::new("/project/thread");
    voice.pending.insert("voice".into(), "target".into());
    voice.submission_result(Some("voice"), false, Some(path));
    assert!(voice.replies.is_empty());
    assert!(voice.pending.is_empty());
    voice.pending.insert("voice".into(), "target".into());
    voice.pending.insert("other".into(), "other-target".into());
    voice.replies.insert(path.into());
    voice.stopped("target", Some(path));
    assert!(voice.replies.is_empty());
    assert_eq!(voice.pending.len(), 1);
}

fn prepare_voice_editor(cx: &mut gpui::VisualTestContext, app: &gpui::Entity<FarcasterApp>) {
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.update(|window, cx| {
        app.update(cx, |app, cx| {
            app.workspace.surface = AppSurface::Editor;
            app.workspace.voice.available = true;
            app.navigation.chat.focus.focus(window, cx);
            assert!(app.workspace.editor.view.is_none());
        });
    });
}

fn default_shortcut(
    cx: &mut gpui::VisualTestContext,
    app: &gpui::Entity<FarcasterApp>,
    down: bool,
) {
    let binding =
        cx.update(|_, cx| shortcut::modifier_binding(app.read(cx).voice_shortcut()).unwrap());
    modifiers(
        cx,
        if down {
            binding
        } else {
            gpui::Modifiers::default()
        },
    );
}

fn modifiers(cx: &mut gpui::VisualTestContext, modifiers: gpui::Modifiers) {
    cx.update(|window, cx| {
        window.draw(cx).clear(cx);
    });
    cx.simulate_event(gpui::ModifiersChangedEvent {
        modifiers,
        ..Default::default()
    });
}

fn chord(cx: &mut gpui::VisualTestContext, key: &str, down: bool) {
    let keystroke =
        cx.update(|_, cx| gpui::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap());
    if down {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.dispatch_keystroke(keystroke, cx);
        });
    } else {
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
    }
}

#[gpui::test]
fn holding_shortcut_shows_confirmed_recording_in_every_navbar(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::holding_shortcut_shows_confirmed_recording_in_every_navbar"
        ),
        cx,
        |cx, app, _, project| {
            prepare_voice_editor(cx, app);
            default_shortcut(cx, app, true);
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    assert!(matches!(
                        app.workspace.voice.gesture,
                        Gesture::Pressed { .. }
                    ));
                    assert!(app.navigation.chat.activation.hint().is_none());
                    app.workspace.voice.input = Some(input(&project, "current"));
                    cx.notify();
                });
                window.draw(cx).clear(cx);
            });
            assert!(cx.debug_bounds("voice-recording").is_none());
            for surface in [AppSurface::Chat, AppSurface::Editor, AppSurface::Terminal] {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        active_input(app).capture = recording_for(MIN_RECORDING, cx);
                        app.workspace.surface = surface;
                        cx.notify();
                    });
                    window.draw(cx).clear(cx);
                });
                let icon = cx.debug_bounds("voice-recording").expect("recording icon");
                let bar = cx.debug_bounds("workspace-bar").expect("navbar");
                assert!(icon.top() >= bar.top() && icon.bottom() <= bar.bottom());
                assert_eq!(icon.center().y, bar.center().y);
                assert!(cx.debug_bounds("workspace-session-title").unwrap().right() <= icon.left());
                assert!(icon.right() <= cx.debug_bounds("show-chat-surface").unwrap().left());
            }
            cx.run_until_parked();
            cx.executor()
                .advance_clock(MIN_RECORDING + Duration::from_millis(1));
            cx.run_until_parked();
            let (recorder, finished) = hex::Dictation::stub_with_finish();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    app.workspace.voice.input.as_mut().unwrap().recorder = recorder;
                })
            });
            default_shortcut(cx, app, false);
            assert!(finished(), "release finishes the recording");
            cx.update(|window, cx| {
                assert!(app.read(cx).workspace.voice.recording().is_none());
                window.draw(cx).clear(cx);
            });
            assert!(cx.debug_bounds("voice-recording").is_none());
        },
    );
}

#[gpui::test]
fn recording_scrolls_live_peaks_and_keeps_the_clock_and_tabs_visible(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::recording_scrolls_live_peaks_and_keeps_the_clock_and_tabs_visible"
        ),
        cx,
        |cx, app, _, project| {
            let (send, levels) = async_channel::bounded(8);
            let recording = cx.update(|window, cx| {
                let recording =
                    Recording::new(Instant::now() - Duration::from_secs(65), levels, cx);
                app.update(cx, |app, cx| {
                    app.workspace.voice.gesture = Gesture::Locked;
                    app.workspace.voice.input = Some(Input {
                        capture: VoiceCapture::Recording(recording.clone()),
                        ..input(project, "current")
                    });
                    cx.notify();
                });
                window.draw(cx).clear(cx);
                recording
            });
            cx.run_until_parked();
            for peak in [0.7, 0.3] {
                send.try_send(0.1).expect("quiet sample");
                send.try_send(peak).expect("peak sample");
                cx.executor().advance_clock(Duration::from_millis(65));
                cx.run_until_parked();
            }
            cx.update(|_, cx| {
                let meter = recording.read(cx);
                assert!(meter.seconds >= 65);
                assert!(meter.levels.ends_with(&[0.7, 0.3]));
            });
            for width in [390., 540., 620., 960., 1180., 1600.] {
                cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(820.)));
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let mut bounds = |id: &'static str| cx.debug_bounds(id).expect(id);
                let clock = bounds("voice-duration");
                let wave = bounds("voice-waveform");
                let latest = bounds("voice-latest-level");
                assert!(
                    latest.left() >= wave.left() && latest.right() <= wave.right(),
                    "the newest peak must remain visible at {width}: {latest:?}, {wave:?}"
                );
                let meter = bounds("voice-recording");
                assert!(
                    clock.right() < wave.left() && wave.size.width > gpui::px(0.),
                    "width {width}, clock {clock:?}, waveform {wave:?}"
                );
                assert!(meter.left() >= bounds("workspace-navigation").right());
                assert!(meter.right() <= bounds("show-chat-surface").left());
                assert!(
                    bounds("show-terminal-surface").right()
                        <= bounds("workspace-project-tools").left()
                );
            }
            drop(recording);
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.cancel_voice(cx));
                window.draw(cx).clear(cx);
            });
            cx.run_until_parked();
            assert!(send.is_closed(), "cancel closes the meter subscription");
        },
    );
}

#[gpui::test]
fn finishing_voice_discards_unstarted_and_short_captures(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::finishing_voice_discards_unstarted_and_short_captures"
        ),
        cx,
        |cx, app, _, project| {
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    for (capture, keep) in [
                        (VoiceCapture::Starting, false),
                        (recording_for(Duration::ZERO, cx), false),
                        (recording_for(MIN_RECORDING, cx), true),
                    ] {
                        let (recorder, finished) = hex::Dictation::stub_with_finish();
                        app.workspace.voice.input = Some(Input {
                            recorder,
                            capture,
                            ..input(&project, "current")
                        });
                        app.finish_voice(cx);
                        assert_eq!(
                            finished(),
                            keep,
                            "short captures must never request transcription"
                        );
                        assert_eq!(app.workspace.voice.input.is_some(), keep);
                    }
                })
            });
        },
    );
}

#[gpui::test]
fn double_tap_locks_until_the_next_shortcut_press(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::double_tap_locks_until_the_next_shortcut_press"
        ),
        cx,
        |cx, app, _, project| {
            prepare_voice_editor(cx, app);
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    app.workspace.voice.gesture =
                        Gesture::Tapped(Instant::now() - DOUBLE_TAP - Duration::from_millis(1));
                })
            });
            default_shortcut(cx, app, true);
            default_shortcut(cx, app, false);
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    assert!(matches!(app.workspace.voice.gesture, Gesture::Tapped(_)));
                    app.workspace.voice.gesture = Gesture::Idle;
                })
            });
            for _ in 0..2 {
                default_shortcut(cx, app, true);
                default_shortcut(cx, app, false);
            }
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    assert!(matches!(app.workspace.voice.gesture, Gesture::Locked));
                    assert!(app.workspace.voice.key_down.is_none());
                    app.workspace.voice.input = Some(Input {
                        capture: recording_for(MIN_RECORDING, cx),
                        ..input(&project, "current")
                    });
                    assert!(app.workspace.voice.recording().is_some());
                })
            });
            let (recorder, finished) = hex::Dictation::stub_with_finish();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    app.workspace.voice.input.as_mut().unwrap().recorder = recorder;
                })
            });
            default_shortcut(cx, app, false);
            assert!(!finished(), "locked recording continues after release");
            default_shortcut(cx, app, true);
            assert!(finished(), "the next press finishes locked recording");
            cx.update(|_, cx| {
                assert!(app.read(cx).workspace.voice.recording().is_none());
                assert!(
                    app.read(cx).workspace.voice.input.is_some(),
                    "keep input while Hex transcribes"
                );
            });
            default_shortcut(cx, app, false);
            cx.run_until_parked();
            cx.executor()
                .advance_clock(MIN_RECORDING + Duration::from_millis(1));
            cx.run_until_parked();
            cx.update(|_, cx| {
                assert!(matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Idle
                ))
            });
        },
    );
}

#[gpui::test]
fn unrelated_keys_cancel_without_consuming_typing(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::unrelated_keys_cancel_without_consuming_typing"
        ),
        cx,
        |cx, app, runtime, project| {
            prepare_voice_editor(cx, app);
            default_shortcut(cx, app, true);
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    assert!(!app.voice_key_down(
                        &gpui::Keystroke::parse("shift-a").unwrap(),
                        window,
                        cx
                    ))
                })
            });
            chord(cx, "a", false);
            default_shortcut(cx, app, false);
            cx.run_until_parked();
            cx.executor()
                .advance_clock(MIN_RECORDING + Duration::from_millis(1));
            cx.run_until_parked();
            cx.update(|_, cx| assert!(app.read(cx).workspace.voice.input.is_none()));
            for (key, gesture) in [
                ("A", Gesture::Pressed { second_tap: false }),
                ("shift-a", Gesture::Holding),
                ("a", Gesture::Locked),
            ] {
                default_shortcut(cx, app, true);
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.workspace.voice.gesture = gesture;
                        app.workspace.voice.input = Some(Input {
                            capture: recording_for(MIN_RECORDING, cx),
                            ..input(&project, "current")
                        });
                        assert!(!app.voice_key_down(
                            &gpui::Keystroke::parse(key).unwrap(),
                            window,
                            cx
                        ));
                        assert!(app.workspace.voice.input.is_none());
                        assert!(app.workspace.voice.recording().is_none());
                        assert!(matches!(app.workspace.voice.gesture, Gesture::Used));
                    });
                    window.draw(cx).clear(cx);
                });
                chord(cx, if key == "A" { "A" } else { "a" }, false);
                default_shortcut(cx, app, false);
            }
            assert!(runtime.try_recv_signal().is_none());
            cx.update(|window, cx| {
                window.dispatch_keystroke(gpui::Keystroke::parse("ctrl-g").unwrap(), cx);
                assert!(!matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Pressed { .. }
                ));
            });
            cx.simulate_event(KeyUpEvent {
                keystroke: gpui::Keystroke::parse("g").unwrap(),
            });
            cx.update(|_, cx| assert!(app.read(cx).navigation.chat.activation.hint().is_some()));
        },
    );
}

#[gpui::test]
fn escape_still_steers_and_aborts_during_recording(cx: &mut gpui::TestAppContext) {
    use crate::runtime::RuntimeSignal;
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::escape_still_steers_and_aborts_during_recording"
        ),
        cx,
        |cx, app, runtime, project| {
            cx.run_until_parked();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.workspace.surface = AppSurface::Chat;
                    app.workspace.voice.available = true;
                    app.workspace.voice.gesture = Gesture::Locked;
                    app.workspace.voice.input = Some(Input {
                        capture: recording_for(MIN_RECORDING, cx),
                        ..input(&project, "current")
                    });
                    app.chat_composer_focus(cx).focus(window, cx);
                });
                window.draw(cx).clear(cx);
            });
            while runtime.try_recv_signal().is_some() {}
            let press = |cx: &mut gpui::VisualTestContext| {
                cx.update(|window, cx| {
                    window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx);
                    window.draw(cx).clear(cx);
                });
            };
            let signals = || {
                std::iter::from_fn(|| runtime.try_recv_signal())
                    .map(|(_, signal)| signal)
                    .collect::<Vec<_>>()
            };
            press(cx);
            assert_eq!(signals(), [RuntimeSignal::ApplySteering]);
            press(cx);
            assert_eq!(
                signals(),
                [RuntimeSignal::ApplySteering, RuntimeSignal::Abort]
            );
        },
    );
}

#[gpui::test]
fn voice_custom_shortcut_ignores_repeat_and_releases_without_modifiers(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::voice_custom_shortcut_ignores_repeat_and_releases_without_modifiers"
        ),
        cx,
        |cx, app, runtime, _| {
            prepare_voice_editor(cx, app);
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    assert_eq!(app.voice_shortcut(), shortcut::DEFAULT_SHORTCUT);
                    app.settings.voice_shortcut = Some("right-shift".into());
                    assert_eq!(app.voice_shortcut(), shortcut::DEFAULT_SHORTCUT);
                    app.settings.voice_shortcut = Some("ctrl-alt-v".into());
                });
            });
            chord(cx, "ctrl-.", true);
            chord(cx, ".", false);
            cx.update(|_, cx| {
                assert!(matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Idle
                ))
            });
            chord(cx, "ctrl-alt-v", true);
            let generation = cx.update(|_, cx| app.read(cx).workspace.voice.press);
            chord(cx, "ctrl-alt-v", true);
            cx.update(|_, cx| {
                assert_eq!(app.read(cx).workspace.voice.press, generation);
                assert!(matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Pressed { second_tap: false }
                ));
            });
            chord(cx, "v", false);
            cx.update(|_, cx| {
                assert!(matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Tapped(_)
                ))
            });
            assert!(
                runtime.try_recv_signal().is_none(),
                "old default must not abort"
            );
        },
    );
}

#[gpui::test]
fn modifier_shortcuts_finish_and_rearm_on_either_key(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::modifier_shortcuts_finish_and_rearm_on_either_key"
        ),
        cx,
        |cx, app, _, project| {
            prepare_voice_editor(cx, app);
            for key in ["ctrl-cmd", "ctrl-super", "cmd-alt", "ctrl-alt"] {
                let both = shortcut::modifier_binding(key).unwrap();
                let first_modifier = gpui::Modifiers {
                    control: both.control,
                    alt: !both.control,
                    ..Default::default()
                };
                let partner = gpui::Modifiers {
                    control: false,
                    alt: both.alt && !first_modifier.alt,
                    ..both
                };
                for first in [first_modifier, partner] {
                    for remaining in [first_modifier, partner] {
                        cx.update(|_, cx| {
                            app.update(cx, |app, _| {
                                app.settings.voice_shortcut = Some(key.into());
                                app.workspace.voice.gesture = Gesture::Idle;
                            })
                        });
                        modifiers(cx, first);
                        cx.update(|_, cx| {
                            assert!(matches!(
                                app.read(cx).workspace.voice.gesture,
                                Gesture::Idle
                            ))
                        });
                        modifiers(cx, both);
                        let generation = cx.update(|_, cx| app.read(cx).workspace.voice.press);
                        modifiers(cx, both);
                        cx.update(|_, cx| {
                            assert_eq!(app.read(cx).workspace.voice.press, generation)
                        });
                        cx.executor()
                            .advance_clock(MIN_RECORDING + Duration::from_millis(1));
                        cx.run_until_parked();
                        let (recorder, finished) = hex::Dictation::stub_with_finish();
                        cx.update(|_, cx| {
                            app.update(cx, |app, cx| {
                                assert!(matches!(app.workspace.voice.gesture, Gesture::Holding));
                                app.workspace.voice.input = Some(Input {
                                    recorder,
                                    capture: recording_for(MIN_RECORDING, cx),
                                    ..input(&project, "current")
                                });
                            })
                        });
                        modifiers(cx, remaining);
                        assert!(finished(), "{key}: lifting either modifier finishes");
                        modifiers(cx, both);
                        cx.update(|_, cx| {
                            assert_eq!(app.read(cx).workspace.voice.press, generation + 1)
                        });
                        modifiers(cx, gpui::Modifiers::default());
                        assert!(!finished(), "finish must be sent only once");
                    }
                }
            }
        },
    );
}

#[gpui::test]
fn modifier_shortcut_recovers_after_a_missing_or_changed_key_release(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::modifier_shortcut_recovers_after_a_missing_or_changed_key_release"
        ),
        cx,
        |cx, app, _, _| {
            prepare_voice_editor(cx, app);
            let both = shortcut::modifier_binding(shortcut::DEFAULT_SHORTCUT).unwrap();
            for (pressed, released) in [("cmd-c", None), ("!", Some("1")), ("ctrl-cmd-c", None)] {
                let held = if released.is_none() {
                    gpui::Modifiers {
                        platform: true,
                        control: pressed == "ctrl-cmd-c",
                        ..Default::default()
                    }
                } else {
                    gpui::Modifiers {
                        shift: true,
                        ..Default::default()
                    }
                };
                modifiers(cx, held);
                chord(cx, pressed, true);
                modifiers(
                    cx,
                    gpui::Modifiers {
                        control: cfg!(target_os = "macos") && held.control,
                        ..Default::default()
                    },
                );
                if let Some(key) = released {
                    chord(cx, key, false);
                }
                modifiers(cx, both);
                cx.update(|_, cx| {
                    assert!(
                        matches!(
                            app.read(cx).workspace.voice.gesture,
                            Gesture::Pressed { .. }
                        ),
                        "{pressed}: an old key must not block a new modifier gesture"
                    );
                });
                modifiers(cx, gpui::Modifiers::default());
            }
        },
    );
}

#[gpui::test]
fn modifier_shortcut_tracks_current_modifiers_and_cancels_on_focus_loss(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::modifier_shortcut_tracks_current_modifiers_and_cancels_on_focus_loss"
        ),
        cx,
        |cx, app, _, project| {
            prepare_voice_editor(cx, app);
            let both = shortcut::modifier_binding(shortcut::DEFAULT_SHORTCUT).unwrap();
            let extra = gpui::Modifiers {
                shift: true,
                ..both
            };
            chord(cx, "x", true);
            modifiers(cx, both);
            chord(cx, "x", false);
            cx.update(|_, cx| {
                assert!(matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Idle
                ))
            });
            modifiers(cx, gpui::Modifiers::default());
            modifiers(cx, extra);
            modifiers(cx, both);
            cx.update(|_, cx| {
                assert!(matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Pressed { .. }
                ))
            });
            modifiers(cx, gpui::Modifiers::default());
            modifiers(cx, both);
            let (recorder, finished) = hex::Dictation::stub_with_finish();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    app.workspace.voice.gesture = Gesture::Holding;
                    app.workspace.voice.input = Some(Input {
                        recorder,
                        ..input(&project, "current")
                    });
                })
            });
            modifiers(cx, extra);
            modifiers(cx, both);
            modifiers(cx, gpui::Modifiers::default());
            assert!(!finished());
            cx.update(|_, cx| assert!(app.read(cx).workspace.voice.input.is_none()));
            modifiers(cx, both);
            cx.deactivate_window();
            cx.executor()
                .advance_clock(MIN_RECORDING + Duration::from_millis(1));
            cx.run_until_parked();
            cx.update(|_, cx| assert!(app.read(cx).workspace.voice.input.is_none()));
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    app.workspace.voice.available = true;
                    app.workspace.voice.release_keys(both);
                })
            });
            modifiers(cx, both);
            cx.update(|_, cx| {
                assert!(!matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Pressed { .. } | Gesture::Holding
                ))
            });
            modifiers(cx, gpui::Modifiers::default());
            modifiers(cx, both);
            cx.update(|_, cx| {
                assert!(matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Pressed { .. }
                ))
            });
            modifiers(cx, gpui::Modifiers::default());
            cx.deactivate_window();
            cx.update(|window, _| window.activate_window());
            cx.run_until_parked();
            cx.update(|_, cx| app.update(cx, |app, _| app.workspace.voice.available = true));
            modifiers(cx, both);
            cx.update(|_, cx| {
                assert!(matches!(
                    app.read(cx).workspace.voice.gesture,
                    Gesture::Pressed { .. }
                ))
            });
        },
    );
}
