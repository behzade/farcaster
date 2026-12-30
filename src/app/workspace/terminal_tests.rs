use super::*;

#[test]
fn named_status_identifies_the_app_and_task_without_control_characters() {
    let mut record = ProgramRecord {
        id: "build/test".into(),
        state: ProgramState::Blocked,
        title: String::new(),
        message: "Grant\u{202e} access?".into(),
        app: None,
        kind: Some("permission".into()),
        progress: Some(30),
    };
    assert_eq!(
        status_label(&record, Some("cargo")),
        "Needs permission 30% · cargo · build/test · Grant access?"
    );
    record.title = "cargo".into();
    record.message = String::new();
    record.kind = Some("auth".into());
    record.progress = None;
    assert_eq!(
        status_label(&record, Some("cargo")),
        "Needs sign-in · cargo"
    );
}

#[gpui::test]
fn command_review_rejects_controls_and_stale_chats(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::command_review_rejects_controls_and_stale_chats"
        ),
        cx,
        |cx, app, _, project| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.set_repository_project_execution(project.to_owned(), false, cx);
                    for invalid in ["  ", "a\0b", "a\u{202e}b", "ls\rpwd", "\x1b[2J"] {
                        app.review_terminal_command(invalid.into(), window, cx);
                    }
                    assert!(!app.overlays.view.project_trust);
                    app.review_terminal_command("pwd\nls".into(), window, cx);
                    assert_eq!(app.project.trust_project.as_deref(), Some(project));
                    app.switch_composer_target("different".into(), window, cx);
                    app.save_project_trust(crate::projects::TrustChoice::TrustProject, window, cx);
                    assert!(app.workspace.terminal.review.is_none());
                    assert!(app.workspace.terminal.panes().is_empty());
                    assert_eq!(app.workspace.surface, AppSurface::Chat);
                });
            });
        },
    );
}
