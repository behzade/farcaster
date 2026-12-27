use super::*;
use gpui::{AppContext as _, Render, TestAppContext};

struct Preview(CommandDetail);

impl Render for Preview {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
        div().size_full().child(preview(&self.0, |_, _| {}))
    }
}

#[gpui::test]
fn short_content_fits_and_long_content_is_capped(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    for (lines, short) in [(5, true), (1000, false)] {
        let (_, cx) = cx.add_window_view(|window, cx| {
            let content = cx.new(|cx| {
                let text = "cargo test\n".repeat(lines);
                Preview(CommandDetail {
                    title: "Script",
                    markdown: format!("```\n{text}```").into(),
                    text: text.into(),
                    cwd: Some("/Users/example/project".into()),
                    focus: cx.focus_handle(),
                    return_focus: None,
                })
            });
            gpui_base::Root::new(content, window, cx)
        });
        let bounds = cx.debug_bounds("command-detail-surface").unwrap();
        let viewport = cx.update(|window, _| window.viewport_size());
        assert!(
            bounds.size.height <= viewport.height * 0.8 + gpui::px(1.0),
            "{bounds:?}"
        );
        if short {
            assert!(bounds.size.height < gpui::px(300.0), "{bounds:?}");
            assert!(bounds.size.height > gpui::px(100.0), "{bounds:?}");
        } else {
            assert!(bounds.size.height > viewport.height * 0.7, "{bounds:?}");
        }
    }
}

#[gpui::test]
fn git_reply_buttons_are_project_scoped(cx: &mut TestAppContext) {
    use crate::{
        agents::Backend,
        conversation::ConversationState,
        repository::GitPreview,
        runtime::{RuntimeEvent, RuntimeSnapshot},
    };
    use serde_json::json;
    use std::{process::Command, sync::Arc};

    crate::app::test_support::with_offline_app(
        concat!(module_path!(), "::git_reply_buttons_are_project_scoped"),
        cx,
        |cx, app, runtime, project| {
            let git = |args: &[&str]| {
                let output = Command::new("git")
                    .current_dir(project)
                    .args(["-c", "user.name=Test"])
                    .args(["-c", "user.email=test@example.invalid"])
                    .args(["-c", "commit.gpgSign=false"])
                    .args(["-c", "core.hooksPath=/dev/null"])
                    .args(args)
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{args:?} {output:?}");
                String::from_utf8(output.stdout).unwrap().trim().to_owned()
            };
            git(&["init", "-q"]);
            let file = project.join("example");
            std::fs::write(&file, "original\n").unwrap();
            git(&["add", "example"]);
            git(&["commit", "-qm", "fixture"]);
            let hash = git(&["rev-parse", "HEAD"]);
            git(&["commit", "--allow-empty", "-qm", "later"]);
            std::fs::write(&file, "staged\n").unwrap();
            git(&["add", "example"]);
            std::fs::write(&file, "working\n").unwrap();

            let text = format!(
                "Committed {}.\n::git-stage{{cwd={project:?}}}\n::git-commit{{cwd={project:?}}}",
                &hash[..8]
            );
            let conversation = ConversationState::from_history(
                Some(Backend::Codex),
                &[json!({"role":"assistant","content":[{"type":"text","text":text}]})],
            );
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
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.selected_draft = None;
                    app.drain_runtime(cx);
                    app.project.repository.execution_allowed = true;
                });
                window.draw(cx).clear(cx);
            });
            for (id, expected, excluded) in [
                ("git-staged-0", "+staged", "+working"),
                ("git-commit-0-0", hash.as_str(), "+staged"),
            ] {
                let bounds = cx.debug_bounds(id).expect(id);
                cx.simulate_click(bounds.center(), Default::default());
                cx.run_until_parked();
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        let dialog = app.overlays.command_detail.as_ref().expect("Git preview");
                        assert!(dialog.text.contains(expected) && !dialog.text.contains(excluded));
                        app.close_command_detail(window, cx);
                    });
                    window.draw(cx).clear(cx);
                });
            }
            let other = project.join("other");
            std::fs::create_dir(&other).unwrap();
            for (cwd, keep_trust) in [(other, true), (project.to_owned(), false)] {
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| {
                        app.open_git_preview(cwd, GitPreview::Staged, window, cx);
                        app.project.repository.execution_allowed = keep_trust;
                    });
                });
                cx.run_until_parked();
                cx.update(|_, cx| assert!(app.read(cx).overlays.command_detail.is_none()));
            }
        },
    );
}
