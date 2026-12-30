use gpui::{Context, Entity, FocusHandle, Focusable as _, Subscription, Window};
use gpui_component::input::TextareaState;

use super::neovim::CodeContext;
use crate::app::{AppSurface, FarcasterApp, ui::primitives::create_submit_textarea};
use crate::runtime::TaskSettings;

#[path = "code_destinations.rs"]
mod destinations;
pub(in crate::app) use destinations::CodeDestination;
use destinations::DestinationPicker;

fn fenced_selection(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{text}\n{fence}")
}

fn quoted_selection(text: &str) -> String {
    text.lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

impl CodeContext {
    pub fn location(&self) -> String {
        if self.mode == "n" {
            format!("{}:{}:{}", self.path, self.cursor_line, self.cursor_column)
        } else {
            let mut endpoints = [
                (self.anchor_line, self.anchor_column),
                (self.cursor_line, self.cursor_column),
            ];
            endpoints.sort();
            format!(
                "{}:{}:{}–{}:{}",
                self.path, endpoints[0].0, endpoints[0].1, endpoints[1].0, endpoints[1].1
            )
        }
    }

    pub fn prompt(&self, instruction: &str) -> String {
        format!(
            "{}\n\n{}\n{}",
            instruction.trim(),
            self.location(),
            fenced_selection(&self.text)
        )
    }
}

pub(in crate::app) struct SendToChat {
    pub focus: FocusHandle,
    pub input: Entity<TextareaState>,
    pub context: CodeContext,
    pub settings: TaskSettings,
    destination: Option<usize>,
    pub picker: Option<DestinationPicker>,
    pub error: Option<String>,
    destinations: Vec<CodeDestination>,
    buffer: String,
    return_focus: Option<FocusHandle>,
    _subscription: Subscription,
}

impl SendToChat {
    pub(in crate::app) fn destination(&self) -> Option<&CodeDestination> {
        self.destination.map(|index| &self.destinations[index])
    }
}

impl FarcasterApp {
    pub(in crate::app) fn quote_in_reply(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.surface == AppSurface::Chat && !text.trim().is_empty() {
            self.insert_chat_block(quoted_selection(text), window, cx);
        }
    }

    pub(in crate::app) fn add_selection_to_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.surface == AppSurface::Chat {
            if let Some(text) = self.transcript_selected_text(window, cx) {
                self.quote_in_reply(&text, window, cx);
            }
            return;
        }
        if let Some(view) = self.workspace.terminal.view() {
            self.add_terminal_selection(view.entity_id(), window, cx);
        }
    }

    pub(in crate::app) fn add_terminal_selection(
        &mut self,
        id: gpui::EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.surface != AppSurface::Terminal
            || self.workspace.terminal.project.as_ref() != Some(&self.workspace_project())
        {
            return;
        }
        let selection = self
            .workspace
            .terminal
            .pane(id)
            .and_then(|pane| pane.view.read(cx).selected_text());
        let Some(text) = selection.filter(|text| !text.trim().is_empty()) else {
            self.notify_workspace_error(
                "Add to chat",
                "Select some terminal output first.".into(),
                cx,
            );
            return;
        };
        self.insert_chat_block(
            fenced_selection(text.strip_suffix('\n').unwrap_or(&text)),
            window,
            cx,
        );
    }

    fn insert_chat_block(&mut self, block: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace_switch_blocked()
            || self.awaiting_selection_snapshot()
            || self.extensions.active.dialog.is_some()
        {
            self.notify_workspace_error(
                "Add to chat",
                "The chat composer is unavailable.".into(),
                cx,
            );
            return;
        }
        self.show_chat_surface(window, cx);
        self.composer.input.update(cx, |input, cx| {
            let value = input.value();
            let before = &value[..input.cursor()];
            let gap = if before.is_empty() || before.ends_with("\n\n") {
                ""
            } else if before.ends_with('\n') {
                "\n"
            } else {
                "\n\n"
            };
            input.insert(format!("{gap}{block}\n\n"), window, cx);
        });
        self.capture_composer_session(cx);
        self.notify_composer(cx);
    }

    pub(super) fn current_code_destination(&self) -> Option<CodeDestination> {
        if self.awaiting_selection_snapshot() {
            return None;
        }
        let target = self.composer.sessions.current_target();
        let buffer = self.composer.sessions.current_buffer();
        let session = if let Some(path) = crate::sessions::session_path(target) {
            let row =
                crate::app::composer::sessions::catalog_row_for_buffer(buffer, &self.sessions.all);
            let harness = crate::sessions::composer_buffer_parts(buffer)
                .map(|(harness, _)| harness)
                .or_else(|| row.map(|row| row.harness));
            let destination = row
                .filter(|row| !row.id.is_empty() && row.id != path.to_string_lossy())
                .map(|row| row.target())
                .or_else(|| {
                    (self.snapshot.selected_session.as_deref() == Some(path)
                        && self.snapshot.harness == harness)
                        .then(|| self.snapshot.session_target())
                        .flatten()
                })
                .or_else(|| row.map(|row| row.target()))?;
            Some(destination)
        } else {
            None
        };
        Some(CodeDestination {
            target: target.to_owned(),
            harness: session
                .as_ref()
                .map(|session| session.harness)
                .or_else(|| self.active_harness()),
            session,
            label: "Current chat".into(),
        })
    }

    pub(in crate::app) fn open_send_to_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_code_prompt(false, window, cx);
    }

    pub(in crate::app) fn start_task_from_code(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.capture_code_prompt(true, window, cx);
    }

    fn capture_code_prompt(
        &mut self,
        start_task: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.route_overlay_action(window, cx, move |app, window, cx| {
            app.capture_code_prompt(start_task, window, cx)
        }) {
            return;
        }
        if self.workspace.surface != AppSurface::Editor
            || self.native_workspace_covered_by_overlay()
            || self.workspace.send_to_chat_capture.is_some()
        {
            return;
        }
        let Some(editor) = self
            .workspace
            .editor
            .view
            .clone()
            .filter(|_| self.workspace.editor.ready)
        else {
            return;
        };
        let Some(current) = self.current_code_destination() else {
            return;
        };
        let settings = TaskSettings {
            project: self.workspace_project(),
            harness: current.harness,
            model: self.snapshot.session_identity().model.cloned(),
            effort: self.snapshot.session_identity().effort.map(str::to_owned),
            access_mode: self.snapshot.access_mode_for_new_session(),
        };
        let buffer = self.composer.sessions.current_buffer().to_owned();
        let generation = self.workspace.editor.request_generation;
        let return_focus = window.focused(cx);
        let capture = editor.update(cx, |editor, cx| editor.capture_code(cx));
        self.workspace.send_to_chat_capture = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = capture.await;
            let _ = weak.update_in(cx, |this, window, cx| {
                this.workspace.send_to_chat_capture = None;
                if this.awaiting_selection_snapshot()
                    || this.composer.sessions.current_buffer() != buffer
                    || this.workspace.editor.request_generation != generation
                    || this.workspace.editor.view.as_ref() != Some(&editor)
                    || this.workspace.surface != AppSurface::Editor
                    || this.native_workspace_covered_by_overlay()
                    || window.focused(cx) != return_focus
                {
                    return;
                }
                let context = match result {
                    Ok(context) => context,
                    Err(error) => {
                        this.notify_workspace_error(
                            if start_task {
                                "Start task"
                            } else {
                                "Send to chat"
                            },
                            error,
                            cx,
                        );
                        return;
                    }
                };
                let (input, subscription) = create_submit_textarea(
                    window,
                    cx,
                    |input| {
                        input.auto_grow(1, 8).placeholder(if start_task {
                            "What should the agent do?"
                        } else {
                            "Message…"
                        })
                    },
                    FarcasterApp::confirm_send_to_chat,
                );
                let input_focus = input.read(cx).focus_handle(cx);
                let destinations =
                    destinations::choices(&settings.project, current, &this.sessions.all);
                this.workspace.send_to_chat = Some(SendToChat {
                    focus: cx.focus_handle(),
                    input,
                    context,
                    settings,
                    destination: (!start_task).then_some(0),
                    destinations,
                    picker: None,
                    error: None,
                    buffer,
                    return_focus,
                    _subscription: subscription,
                });
                this.cover_native_workspace_surface(cx);
                this.focus_overlay(&input_focus, window, cx);
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn close_send_to_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .workspace
            .send_to_chat
            .as_ref()
            .is_some_and(|dialog| dialog.picker.is_some())
        {
            self.close_code_destination_picker(window, cx);
            return;
        }
        let Some(dialog) = self.workspace.send_to_chat.take() else {
            return;
        };
        self.restore_overlay_focus(dialog.return_focus, &dialog.focus, window, cx);
        self.restore_active_native_workspace_surface(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn confirm_send_to_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = self.workspace.send_to_chat.as_mut() else {
            return;
        };
        dialog.error = None;
        if dialog.picker.is_some() {
            return;
        }
        if dialog.buffer != self.composer.sessions.current_buffer() {
            self.send_to_chat_error(
                "Return to the original session to use this code capture.".into(),
                cx,
            );
            return;
        }
        let instruction = dialog.input.read(cx).value();
        if instruction.trim().is_empty() {
            return;
        }
        let prompt = dialog.context.prompt(&instruction);
        if let Some(destination) = dialog.destination().cloned() {
            let project = dialog.settings.project.clone();
            let _ =
                self.submit_to_chat(destination, project, prompt, Default::default(), window, cx);
        } else {
            let settings = dialog.settings.clone();
            self.submit_agent_task(settings, prompt, window, cx);
        }
    }

    pub(super) fn send_to_chat_error(&mut self, message: String, cx: &mut Context<Self>) {
        if let Some(dialog) = self.workspace.send_to_chat.as_mut() {
            dialog.error = Some(message);
            cx.notify();
        } else {
            self.notify_workspace_error("Send to chat", message, cx);
        }
    }
}

#[cfg(test)]
#[path = "send_to_chat_tests.rs"]
mod tests;
