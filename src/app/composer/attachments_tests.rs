use super::super::files;
use super::*;
use crate::{
    agents::Backend,
    app::test_support::{PNG, image_attachment, isolated_test_output, with_offline_app},
    conversation::split_prompt_files,
    protocol::{PromptImage, PromptMode},
    runtime::{RuntimeCommand, TestRuntime},
    storage::{ComposerAttachment, ComposerRecord, StateStore},
};
use std::{fs, sync::Arc};

fn submitted_prompt(runtime: &TestRuntime) -> (String, String, Vec<PromptImage>) {
    std::iter::from_fn(|| runtime.try_recv_command())
        .find_map(|command| match command {
            RuntimeCommand::Prompt {
                submission_id,
                message,
                images,
                ..
            } => Some((submission_id, message, images)),
            _ => None,
        })
        .expect("submitted prompt")
}

#[test]
fn queued_links_and_draft_attachments_survive_restart() -> Result<(), Box<dyn std::error::Error>> {
    if isolated_test_output(
        concat!(
            module_path!(),
            "::queued_links_and_draft_attachments_survive_restart"
        ),
        &[],
    )
    .is_some()
    {
        return Ok(());
    }
    let data = crate::app::paths::data_dir()?;
    let database = data.join("state.sqlite3");
    let temp = tempfile::tempdir()?;
    let original = temp.path().join("my screenshot.png");
    let paste = temp.path().join("legacy.txt");
    fs::write(&original, PNG)?;
    fs::write(&paste, "first line\nsecond line")?;
    let target = format!("draft:{}", Backend::Codex);
    {
        let store = StateStore::open_at(&database)?;
        let mut files = [
            ComposerFile::import(&original)?,
            ComposerFile::store("pasted-text.txt", b"private text".as_slice())?,
            ComposerFile::store("trace.zip", &[0, 0xff][..])?,
        ];
        let prompt = files::prepare("Compare", None, &files)?;
        for backend in Backend::ALL {
            store.enqueue_prompt(
                &format!("draft:{backend}"),
                backend,
                temp.path(),
                None,
                PromptMode::Normal,
                &prompt.message,
                &prompt.images,
            )?;
        }
        assert!(!data.join("images").exists());
        files[1].inline = true;
        store.save_composer_session(&ComposerRecord {
            target: target.clone(),
            attachments: vec![
                ComposerAttachment::Image(PromptImage::new("AQID".into(), "image/png".into())),
                files[1].saved().expect("saved text"),
            ],
            ..Default::default()
        })?;
    }
    fs::remove_file(original)?;
    // Include a record as written by versions before files had a delivery choice.
    rusqlite::Connection::open(&database)?.execute(
        "UPDATE composer_sessions SET attachments_json =
         json_insert(attachments_json, '$[#]', json_object('type', 'text_file', 'path', ?1))",
        [paste.to_str().expect("test path")],
    )?;
    let store = StateStore::open_at(&database)?;
    let queued = store.queued_prompts()?;
    assert_eq!(queued.len(), Backend::ALL.len());
    for prompt in queued {
        assert!(prompt.images.is_empty());
        assert!(!prompt.message.contains("private text"));
        let (body, files) = split_prompt_files(&prompt.message);
        assert_eq!(body, "Compare");
        assert_eq!(files.len(), 3);
        assert_eq!(fs::read(&files[0].path)?, PNG);
        assert_eq!(fs::read_to_string(&files[1].path)?, "private text");
        assert_eq!(fs::read(&files[2].path)?, [0, 0xff]);
    }

    let record = store.load_composer_sessions()?.pop().expect("saved draft");
    let mut sessions = ComposerSessions::for_test(target.clone());
    sessions.set_attachments(&target, record.attachments);
    sessions.promote(&target, "session:attachments".into());
    let restored = &restore(&sessions)["session:attachments"];
    assert_eq!(
        restored[0].image().expect("legacy image").bytes(),
        &[1, 2, 3]
    );
    assert!(!restored[0].inline);
    assert!(restored[1].inline);
    assert_eq!(restored[2].path, paste);
    assert_eq!(restored[2].preview, Preview::Text { lines: 2 });
    assert!(!restored[2].inline);
    store.save_composer_session(&ComposerRecord {
        target,
        ..Default::default()
    })?;
    assert!(store.load_composer_sessions()?[0].attachments.is_empty());
    Ok(())
}

#[test]
fn expanded_prompt_keeps_inline_text_out_of_the_display() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("界.txt");
    fs::write(&path, "private text")?;
    let mut file = ComposerFile::from_path(path)?;
    file.inline = true;
    let prompt = files::prepare("Check", Some("$check"), &[file])?;
    assert!(prompt.message.contains("private text"));
    let display = prompt.display.expect("prompt expansion display");
    assert!(!display.contains("private text"));
    let (body, cards) = split_prompt_files(&display);
    assert_eq!(body, "$check");
    assert_eq!(cards[0].name, "界.txt");
    Ok(())
}

#[test]
fn unreadable_legacy_image_stays_visible_and_blocks_incomplete_send() {
    let legacy = ComposerAttachment::Image(PromptImage::from_file(
        "/missing/draft-image".into(),
        "image/png".into(),
    ));
    let file = ComposerFile::restore(&legacy);
    assert!(matches!(file.preview, Preview::Missing { .. }));
    assert_eq!(file.saved(), Some(legacy));
    assert!(files::prepare("Check this", None, &[file]).is_err());
}

#[test]
fn only_pastes_longer_than_1000_characters_become_files() {
    assert!(long_paste(&"é".repeat(1000)).is_none());
    assert!(long_paste(&format!("{}\n", "x".repeat(999))).is_none());
    assert_eq!(
        long_paste(&format!("{}\r\nz", "é".repeat(1000))),
        Some(format!("{}\nz", "é".repeat(1000)))
    );
}

#[gpui::test]
fn pasting_an_image_and_long_text_uses_the_visible_delivery_controls(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::Focusable as _;
    with_offline_app(
        concat!(
            module_path!(),
            "::pasting_an_image_and_long_text_uses_the_visible_delivery_controls"
        ),
        cx,
        |cx, app, runtime, _| {
            cx.simulate_resize(gpui::size(gpui::px(1240.), gpui::px(820.)));
            let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, PNG.to_vec());
            cx.update(|window, cx| {
                window.activate_window();
                app.update(cx, |app, cx| {
                    Arc::make_mut(&mut app.snapshot).harness = Some(Backend::Codex);
                    app.composer
                        .input
                        .read(cx)
                        .focus_handle(cx)
                        .focus(window, cx);
                });
                cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
                window.draw(cx).clear(cx);
            });
            let paste = crate::app::ui::keybindings::application_key("v");
            cx.simulate_keystrokes(&paste);
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let file = &app.read(cx).current_composer_files()[0];
                assert!(file.image().is_some() && !file.inline);
            });
            let toggle = cx
                .debug_bounds("composer-file-delivery")
                .expect("image delivery button");
            cx.simulate_click(toggle.center(), Default::default());
            cx.run_until_parked();
            cx.update(|window, cx| {
                let app = app.read(cx);
                assert!(app.current_composer_files()[0].inline);
                assert!(app.composer.input.read(cx).value().is_empty());
                app.composer
                    .input
                    .read(cx)
                    .focus_handle(cx)
                    .focus(window, cx);
                cx.write_to_clipboard(gpui::ClipboardItem::new_string("界\r\n".repeat(501)));
                window.draw(cx).clear(cx);
            });
            cx.simulate_keystrokes(&paste);
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert!(app.composer.input.read(cx).value().is_empty());
            });
            let send = cx
                .debug_bounds("composer-primary-action")
                .expect("send button");
            cx.simulate_click(send.center(), Default::default());
            cx.run_until_parked();
            let (_, message, images) = submitted_prompt(runtime);
            assert_eq!(images.len(), 1);
            assert_eq!(images[0].bytes().expect("read inline image"), PNG);
            assert!(!message.contains('界'));
            let (body, files) = split_prompt_files(&message);
            assert!(body.is_empty());
            assert_eq!(files.len(), 1);
            assert_eq!(
                fs::read_to_string(&files[0].path).expect("read linked paste"),
                "界\n".repeat(501)
            );
        },
    );
}

#[gpui::test]
fn drop_copies_any_file_into_the_active_composer(cx: &mut gpui::TestAppContext) {
    with_offline_app(
        concat!(
            module_path!(),
            "::drop_copies_any_file_into_the_active_composer"
        ),
        cx,
        |cx, app, _, project| {
            let original = project.join("a.zip");
            let bytes = [0, 0xff, 0x7f];
            fs::write(&original, bytes).expect("write binary file");
            cx.update(|window, cx| {
                window.activate_window();
                window.draw(cx).clear(cx);
            });
            let position = cx
                .debug_bounds("composer-frame")
                .expect("composer bounds")
                .center();
            cx.simulate_event(gpui::FileDropEvent::Entered {
                position,
                paths: gpui::ExternalPaths([original.clone()].into_iter().collect()),
            });
            cx.simulate_event(gpui::FileDropEvent::Submit { position });
            cx.run_until_parked();
            let saved = cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    let file = &app.current_composer_files()[0];
                    assert!(!file.can_inline());
                    assert_eq!(file.name(), "a.zip");
                    let path = file.path.clone();
                    app.remove_composer_file(0, cx);
                    assert!(!app.has_composer_attachments());
                    path
                })
            });
            assert_ne!(saved, original);
            assert_eq!(fs::read(original).expect("original"), bytes);
            assert_eq!(fs::read(saved).expect("retained snapshot"), bytes);
        },
    );
}

#[gpui::test]
fn imports_follow_the_draft_and_ignore_removal_while_loading(cx: &mut gpui::TestAppContext) {
    with_offline_app(
        concat!(
            module_path!(),
            "::imports_follow_the_draft_and_ignore_removal_while_loading"
        ),
        cx,
        |cx, app, runtime, project| {
            let paths = ["first.txt", "second.txt"].map(|name| project.join(name));
            for path in &paths {
                fs::write(path, b"log contents").expect("write log");
            }
            let destination = "session:promoted";
            let selection = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let target = app.composer.sessions.current_buffer().to_owned();
                    app.import_files(Import::Paste("canceled".into()), window, cx);
                    app.import_files(Import::Paths(paths.into()), window, cx);
                    let selection = AttachmentSelection::current(app);
                    assert!(!app.can_submit());
                    app.submit("too soon".into(), PromptMode::Normal, window, cx);
                    assert!(
                        !std::iter::from_fn(|| runtime.try_recv_command())
                            .any(|command| matches!(command, RuntimeCommand::Prompt { .. }))
                    );
                    app.remove_composer_file(0, cx);
                    assert!(app.composer.sessions.attachments_for(&target).is_empty());
                    app.promote_composer_files(&target, destination);
                    selection
                })
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                app.update(cx, |app, _| {
                    assert!(app.current_composer_files().is_empty());
                    assert_eq!(app.composer.sessions.attachments_for(destination).len(), 2);
                    let files = selection.take(&mut app.composer, destination);
                    assert_eq!(
                        files.iter().map(ComposerFile::name).collect::<Vec<_>>(),
                        ["first.txt", "second.txt"]
                    );
                });
            });
        },
    );
}

#[gpui::test]
fn rejected_file_only_prompt_restores_the_original_selection(cx: &mut gpui::TestAppContext) {
    with_offline_app(
        concat!(
            module_path!(),
            "::rejected_file_only_prompt_restores_the_original_selection"
        ),
        cx,
        |cx, app, runtime, _| {
            let files = vec![
                image_attachment(),
                ComposerFile::store("log.txt", b"private text".as_slice()).expect("text"),
            ];
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let target = app.composer.sessions.current_buffer().to_owned();
                    Arc::make_mut(&mut app.snapshot).harness = Some(Backend::Codex);
                    app.composer.files.insert(target.clone(), files.clone());
                    app.save_composer_attachments(&target);
                    app.submit(String::new(), PromptMode::Normal, window, cx);
                    let (id, message, images) = submitted_prompt(runtime);
                    assert!(images.is_empty());
                    assert!(!message.contains("private text"));
                    let last = app
                        .snapshot
                        .conversation
                        .items
                        .last()
                        .expect("optimistic message");
                    assert!(last.images.is_empty() && last.text.is_empty());
                    assert_eq!(last.files.len(), 2);
                    assert_eq!(last.files[0].path, files[0].path);

                    app.composer
                        .pending_submissions
                        .get_mut(&id)
                        .expect("pending submission")
                        .result =
                        Some((crate::agents::PromptOutcome::RejectedBeforeAcceptance, None));
                    app.resolve_pending_submission(window, cx);
                    assert_eq!(app.current_composer_files(), files);
                    fs::remove_file(&files[1].path).expect("remove saved file");
                    assert!(files::prepare("Check", None, &files).is_err());
                    assert!(matches!(
                        restore(&app.composer.sessions)[&target][1].preview,
                        Preview::Missing { .. }
                    ));
                });
            });
        },
    );
}
