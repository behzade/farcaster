use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{Context, Entity, EntityId, FocusHandle, RenderImage, Subscription, Window};
use gpui_libghostty::{
    ProgramRecord, ProgramState, ProgramStatus, TerminalConfiguration, TerminalOptions,
};

use super::{AppSurface, FarcasterApp};
use crate::app::{
    infrastructure::shell_environment::terminal_login_shell_command,
    project::trust::PendingTrustAction,
};

mod command;
pub(in crate::app) use command::CommandReview;

#[expect(
    deprecated,
    reason = "gpui-libghostty uses GPUI's deprecated scroll API"
)]
mod ghostty_adapter {
    gpui_libghostty::bind_gpui!(gpui);
}

pub(in crate::app) use ghostty_adapter::Terminal;

#[derive(Default)]
pub(in crate::app) struct TerminalState {
    pub(super) project: Option<PathBuf>,
    by_project: HashMap<PathBuf, ProjectTerminals>,
    pub review: Option<CommandReview>,
}

impl TerminalState {
    fn current(&self) -> Option<&ProjectTerminals> {
        self.by_project.get(self.project.as_ref()?)
    }

    pub fn panes(&self) -> &[TerminalPane] {
        self.current().map_or(&[], |group| &group.panes)
    }

    pub(super) fn pane(&self, id: EntityId) -> Option<&TerminalPane> {
        self.panes().iter().find(|pane| pane.view.entity_id() == id)
    }

    pub(super) fn panes_mut(&mut self) -> &mut [TerminalPane] {
        let Some(project) = &self.project else {
            return &mut [];
        };
        self.by_project
            .get_mut(project)
            .map_or(&mut [], |group| &mut group.panes)
    }

    pub fn view(&self) -> Option<&Entity<Terminal>> {
        let group = self.current()?;
        let pane = group
            .panes
            .iter()
            .find(|pane| Some(pane.view.entity_id()) == group.active)
            .or_else(|| group.panes.first())?;
        Some(&pane.view)
    }

    pub fn status(&self, project: &Path) -> Option<&TerminalStatus> {
        self.by_project
            .get(project)?
            .panes
            .iter()
            .filter_map(|pane| pane.status.as_ref())
            .max_by_key(|status| priority(status.state))
    }
}

#[derive(Default)]
struct ProjectTerminals {
    panes: Vec<TerminalPane>,
    active: Option<EntityId>,
}

pub(in crate::app) struct TerminalPane {
    pub view: Entity<Terminal>,
    pub focus: FocusHandle,
    pub status: Option<TerminalStatus>,
    pub snapshot: Option<Arc<RenderImage>>,
    _subscriptions: [Subscription; 2],
}

impl TerminalPane {
    pub fn busy(&self) -> bool {
        self.status.as_ref().is_some_and(|status| status.busy)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::app) struct TerminalStatus {
    pub state: ProgramState,
    pub label: String,
    busy: bool,
}

fn priority(state: ProgramState) -> u8 {
    match state {
        ProgramState::Blocked => 5,
        ProgramState::Error => 4,
        ProgramState::Working => 3,
        ProgramState::Done => 2,
        ProgramState::Idle => 1,
    }
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

fn terminal_status(snapshot: &ProgramStatus) -> Option<TerminalStatus> {
    let record = snapshot
        .records()
        .max_by_key(|record| priority(record.state))?;
    Some(TerminalStatus {
        state: record.state,
        label: status_label(record, snapshot.app(&record.id)),
        busy: snapshot
            .records()
            .any(|r| matches!(r.state, ProgramState::Working | ProgramState::Blocked)),
    })
}

fn status_label(record: &ProgramRecord, app: Option<&str>) -> String {
    let mut label = match record.state {
        ProgramState::Blocked => match record.kind.as_deref() {
            Some("permission") => "Needs permission",
            Some("auth") => "Needs sign-in",
            _ => "Needs input",
        },
        ProgramState::Error => "Failed",
        ProgramState::Working => "Working",
        ProgramState::Done => "Done",
        ProgramState::Idle => "Idle",
    }
    .to_owned();
    if let Some(percent) = record.progress {
        label.push_str(&format!(" {percent}%"));
    }
    let title = if record.title.is_empty() {
        &record.id
    } else {
        &record.title
    };
    let app = app.filter(|app| *app != title).unwrap_or_default();
    for part in [app, title, &record.message] {
        if !part.is_empty() {
            label.push_str(" · ");
            label.extend(
                part.chars()
                    .filter(|c| !invisible(*c) && !c.is_control())
                    .take(100),
            );
        }
    }
    label
}

impl FarcasterApp {
    pub(in crate::app) fn show_terminal_surface(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.center_surface_switch_blocked() {
            return;
        }
        self.activate_terminal_for_project(self.workspace_project(), window, cx);
    }

    pub(in crate::app) fn activate_terminal_for_project(
        &mut self,
        project: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_project_terminal(project, None, window, cx);
    }

    pub(in crate::app) fn open_project_terminal(
        &mut self,
        project: PathBuf,
        review: Option<CommandReview>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(review) = &review
            && (self.workspace.surface != AppSurface::Chat || !review.belongs_to_chat(self))
        {
            return;
        }
        self.engage_current_draft();
        if !self.project.repository.allows_execution_in(&project) {
            self.request_project_trust_for_action(
                project.clone(),
                PendingTrustAction::Terminal { project, review },
                window,
                cx,
            );
            return;
        }

        let cached = self
            .workspace
            .terminal
            .by_project
            .get_mut(&project)
            .is_some_and(|group| {
                group.panes.retain(|pane| pane.view.read(cx).is_alive());
                !group.panes.is_empty()
            });
        if !cached && !self.spawn_terminal(&project, window, cx) {
            return;
        }

        self.hide_native_workspace_surfaces(cx);
        self.workspace.terminal.project = Some(project);
        self.workspace.terminal.review = review;
        self.reveal_native_center_surface(AppSurface::Terminal, window, cx);
    }

    fn spawn_terminal(
        &mut self,
        project: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(directory) = project.canonicalize().ok().filter(|dir| dir.is_dir()) else {
            self.notify_workspace_error(
                "Terminal",
                "The project folder is unavailable.".into(),
                cx,
            );
            return false;
        };
        let mut options = TerminalOptions::new(terminal_login_shell_command(), directory);
        options.configuration =
            TerminalConfiguration::Custom(crate::app::ui::theme::terminal_theme());
        let view = match Terminal::spawn(options, window, cx) {
            Ok(view) => view,
            Err(error) => {
                self.notify_workspace_error("Terminal", error, cx);
                return false;
            }
        };
        let owner = project.to_owned();
        let status = cx.subscribe(&view, move |app, view, report: &ProgramStatus, cx| {
            let Some(pane) = app
                .workspace
                .terminal
                .by_project
                .get_mut(&owner)
                .and_then(|group| group.panes.iter_mut().find(|pane| pane.view == view))
            else {
                return;
            };
            let next = terminal_status(report);
            if pane.status != next {
                pane.status = next;
                if app.workspace_project() == owner {
                    cx.notify();
                }
            }
        });
        let focus = cx.focus_handle();
        let id = view.entity_id();
        let owner = project.to_owned();
        let focused = cx.on_focus_in(&focus, window, move |app, _, cx| {
            if let Some(group) = app.workspace.terminal.by_project.get_mut(&owner)
                && group.active != Some(id)
            {
                group.active = Some(id);
                cx.notify();
            }
        });
        let monitored = view.downgrade();
        let group = self
            .workspace
            .terminal
            .by_project
            .entry(project.to_owned())
            .or_default();
        group.active = Some(id);
        group.panes.push(TerminalPane {
            view,
            focus,
            status: None,
            snapshot: None,
            _subscriptions: [status, focused],
        });
        let owner = project.to_owned();
        self.monitor_native_process(window, cx, move |app, window, cx| {
            let Some(view) = monitored.upgrade() else {
                return false;
            };
            if view.read(cx).is_alive() {
                return true;
            }
            app.remove_terminal(&owner, id, window, cx);
            false
        });
        true
    }

    pub(in crate::app) fn refresh_terminal_themes(&mut self, cx: &mut Context<Self>) {
        let theme = crate::app::ui::theme::terminal_theme();
        let mut failures = Vec::new();
        for (project, group) in &self.workspace.terminal.by_project {
            for pane in &group.panes {
                let terminal = &pane.view;
                if !terminal.read(cx).is_alive() {
                    continue;
                }
                if let Err(error) = terminal.update(cx, |terminal, cx| {
                    terminal.update_theme(theme)?;
                    cx.notify();
                    Ok::<_, String>(())
                }) {
                    failures.push(format!("{}: {error}", project.display()));
                }
            }
        }
        if !failures.is_empty() {
            self.notify_workspace_error("Terminal theme", failures.join("\n"), cx);
        }
        if self.workspace.native_surface_covered && self.workspace.surface == AppSurface::Terminal {
            self.set_terminal_hidden_rendering(true, cx);
        }
        self.refresh_covered_workspace_snapshot(cx);
    }

    fn remove_terminal(
        &mut self,
        project: &Path,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.workspace.terminal;
        let Some(group) = state.by_project.get_mut(project) else {
            return;
        };
        let Some(index) = group
            .panes
            .iter()
            .position(|pane| pane.view.entity_id() == id)
        else {
            return;
        };
        let mut pane = group.panes.remove(index);
        if let Some(snapshot) = pane.snapshot.take() {
            let _ = window.drop_image(snapshot);
        }
        pane.view
            .update(cx, |terminal, _| terminal.set_visible(false));
        if group.active == Some(id) {
            group.active = None;
        }
        let empty = group.panes.is_empty();
        if empty {
            state.by_project.remove(project);
        }
        if state.project.as_deref() == Some(project) {
            if empty {
                state.project = None;
                if self.workspace.surface == AppSurface::Terminal {
                    self.show_chat_surface(window, cx);
                }
            } else if self.workspace.surface == AppSurface::Terminal {
                self.request_active_surface_focus(None);
            }
        }
        cx.notify();
    }

    pub(in crate::app) fn set_terminal_hidden_rendering(
        &self,
        rendered: bool,
        cx: &mut Context<Self>,
    ) {
        for pane in self.workspace.terminal.panes() {
            pane.view
                .update(cx, |terminal, _| terminal.set_hidden_rendering(rendered));
        }
    }

    pub(in crate::app) fn hide_terminal(&self, cx: &mut Context<Self>) {
        for pane in self.workspace.terminal.panes() {
            pane.view
                .update(cx, |terminal, _| terminal.set_visible(false));
        }
    }

    pub(in crate::app) fn restore_terminal_visibility(&self, cx: &mut Context<Self>) {
        if self.workspace.surface == AppSurface::Terminal {
            for pane in self.workspace.terminal.panes() {
                pane.view
                    .update(cx, |terminal, _| terminal.set_visible(true));
            }
        }
    }

    pub(in crate::app) fn close_terminal_pane(
        &mut self,
        id: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = self.workspace.terminal.project.clone() {
            self.remove_terminal(&project, id, window, cx);
        }
    }

    pub(in crate::app) fn close_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.workspace.terminal.view() {
            self.close_terminal_pane(view.entity_id(), window, cx);
        } else {
            self.show_chat_surface(window, cx);
        }
    }
}

#[cfg(test)]
#[path = "terminal_tests.rs"]
mod tests;
