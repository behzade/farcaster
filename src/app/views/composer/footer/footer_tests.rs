use super::*;

#[gpui::test]
fn stop_preserves_the_next_message_while_steer_is_available(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::stop_preserves_the_next_message_while_steer_is_available"
        ),
        cx,
        |cx, app, runtime, project| {
            let target = cx.update(|window, cx| {
                let target = app.update(cx, |app, cx| {
                    let path = project.join("running.jsonl");
                    let backend = crate::agents::Backend::Codex;
                    app.sessions.selected_draft = None;
                    app.switch_composer_target(
                        crate::sessions::session_buffer(backend, &path),
                        window,
                        cx,
                    );
                    let snapshot = std::sync::Arc::make_mut(&mut app.snapshot);
                    snapshot.selected_session = Some(path);
                    snapshot.harness = Some(backend);
                    std::sync::Arc::make_mut(&mut snapshot.conversation).running = true;
                    app.composer
                        .input
                        .update(cx, |input, cx| input.set_value("next turn", window, cx));
                    app.notify_composer(cx);
                    app.composer.sessions.current_buffer().to_owned()
                });
                window.draw(cx).clear(cx);
                target
            });
            let stop = cx.debug_bounds("composer-stop").expect("Stop");
            let steer = cx.debug_bounds("composer-primary-action").expect("Steer");
            assert!(stop.right() < steer.left());
            cx.simulate_click(stop.center(), Default::default());
            assert_eq!(
                runtime.try_recv_signal(),
                Some((target, RuntimeSignal::Abort))
            );
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx).composer.input.read(cx).value().as_ref(),
                    "next turn"
                );
            });
            // Until the runtime reports completion the arrow must still steer.
            cx.simulate_click(steer.center(), Default::default());
            let prompts = std::iter::from_fn(|| runtime.try_recv_command())
                .filter_map(|command| match command {
                    crate::runtime::RuntimeCommand::Prompt { message, mode, .. } => {
                        Some((message, mode))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                prompts,
                [("next turn".into(), crate::protocol::PromptMode::Steer)]
            );
            assert!(runtime.try_recv_signal().is_none());
        },
    );
}

#[gpui::test]
fn draft_directory_picker_appears_when_a_plain_folder_becomes_a_checkout(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::draft_directory_picker_appears_when_a_plain_folder_becomes_a_checkout"
        ),
        cx,
        |cx, app, _, project| {
            crate::app::project::trust::apply(project, crate::projects::TrustChoice::TrustProject)
                .unwrap();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.new_session(project.into(), window, cx));
            });
            cx.run_until_parked();
            assert!(cx.debug_bounds("draft-directory").is_none());
            assert!(
                std::process::Command::new("git")
                    .args(["init", "--quiet"])
                    .current_dir(project)
                    .status()
                    .unwrap()
                    .success()
            );
            cx.update(|_, cx| app.update(cx, |app, cx| app.refresh_project_launch(cx)));
            cx.run_until_parked();
            assert!(cx.debug_bounds("draft-directory").is_some());
        },
    );
}

#[test]
fn context_hides_missing_usage_but_preserves_reported_zero() {
    let mut usage = ComposerUsage::default();
    assert_eq!(context_value(&usage), None);

    usage.context_percent = Some(0.0);
    assert_eq!(context_value(&usage), Some("0%".into()));

    usage.context_used = Some(0);
    usage.context_total = Some(200_000);
    assert_eq!(context_value(&usage), Some("0 / 200000 tokens · 0%".into()));

    usage.context_percent = None;
    usage.context_used = None;
    assert_eq!(context_value(&usage), None);

    usage.context_used = Some(25_000);
    usage.context_total = None;
    assert_eq!(context_value(&usage), Some("25000 tokens".into()));
}
