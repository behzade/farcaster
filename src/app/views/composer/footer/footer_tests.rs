use super::*;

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
