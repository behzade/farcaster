use std::ffi::CString;

use gpui::{Context, EntityId, SharedString, Window};

use super::{AppSurface, FarcasterApp, invisible};

pub(in crate::app) struct CommandReview {
    pub text: SharedString,
    buffer: String,
}

impl CommandReview {
    pub(super) fn belongs_to_chat(&self, app: &FarcasterApp) -> bool {
        !app.workspace_switch_blocked()
            && !app.awaiting_selection_snapshot()
            && app.composer.sessions.current_buffer() == self.buffer
    }
}

impl FarcasterApp {
    pub(in crate::app) fn review_terminal_command(
        &mut self,
        text: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            return;
        }
        if text
            .chars()
            .any(|c| invisible(c) || (c.is_control() && !matches!(c, '\n' | '\t')))
        {
            self.notify_workspace_error(
                "Run in terminal",
                "Select a command without hidden control characters.".into(),
                cx,
            );
            return;
        }
        // OSC 7501 can't prove the shell prompt is empty. Keep the command
        // out of the terminal until the user picks a pane.
        let review = CommandReview {
            text: text.trim_end_matches('\n').to_owned().into(),
            buffer: self.composer.sessions.current_buffer().to_owned(),
        };
        self.open_project_terminal(self.workspace_project(), Some(review), window, cx);
    }

    fn can_run_reviewed_command(&self) -> bool {
        let project = self.workspace_project();
        self.workspace.surface == AppSurface::Terminal
            && self.workspace.terminal.project.as_ref() == Some(&project)
            && self.project.repository.allows_execution_in(&project)
            && self
                .workspace
                .terminal
                .review
                .as_ref()
                .is_some_and(|review| review.belongs_to_chat(self))
    }

    pub(in crate::app) fn split_terminal_for_command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.can_run_reviewed_command()
            && self.workspace.terminal.panes().len() == 1
            && self.spawn_terminal(&self.workspace_project(), window, cx)
        {
            self.request_active_surface_focus(None);
            cx.notify();
        }
    }

    pub(in crate::app) fn run_reviewed_command(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_run_reviewed_command() {
            return;
        }
        let Some(pane) = self.workspace.terminal.pane(id) else {
            return;
        };
        if pane.busy() || !pane.view.read(cx).is_alive() {
            return;
        }
        let view = pane.view.clone();
        let Some(review) = self.workspace.terminal.review.take() else {
            return;
        };
        let text = CString::new(review.text.as_bytes()).expect("validated terminal command");
        view.update(cx, |terminal, cx| {
            terminal.focus(window, cx);
            terminal.send_text(&text);
            terminal.send_enter();
        });
        cx.notify();
    }
}
