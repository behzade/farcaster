use crate::agents::Backend;
use farcaster_pairing::sessions::ProjectId;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, UNIX_EPOCH},
};

use gpui::{
    AppContext as _, Context, Entity, Focusable as _, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Styled as _, Subscription, WeakEntity, Window, div,
};
use gpui_component::{
    input::Backspace,
    list::{List, ListEvent, ListState as ComponentListState},
};

use super::FarcasterApp;
use crate::{
    app::ui::assets::AppIcon,
    app::ui::keybindings::application_key,
    app::ui::primitives::{
        AppIconSize, ButtonTone, PickerDelegate, PickerRow, icon_button, icon_button_with_size,
        modal,
    },
    app::ui::theme::theme,
    runtime::RuntimeCommand,
    sessions::{DraftSession, SessionKey, SessionSummary},
};

pub(crate) const PICKER_KEY_CONTEXT: &str = "Picker";

mod actions;
mod configuration;
mod history;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ProjectPickerIntent {
    Switch,
    NewSession,
    NewSessionInFolder(u64),
    ChangeDraft,
    MoveSession(Arc<[SessionSummary]>),
}

impl ProjectPickerIntent {
    fn opens_session(&self) -> bool {
        matches!(
            self,
            Self::Switch | Self::NewSession | Self::NewSessionInFolder(_)
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PickerScope {
    Actions,
    Projects(ProjectPickerIntent),
    Sessions,
    History,
    Sandbox,
    Harnesses,
    Providers,
    Models(String),
    Efforts(Box<crate::protocol::Model>),
    ArchivedSessions,
}

impl PickerScope {
    fn title(&self) -> String {
        match self {
            Self::Actions => "Actions".into(),
            Self::Projects(ProjectPickerIntent::MoveSession(_)) => "Move session".into(),
            Self::Projects(ProjectPickerIntent::Switch) => "Switch project".into(),
            Self::Projects(
                ProjectPickerIntent::NewSession | ProjectPickerIntent::NewSessionInFolder(_),
            ) => "New session in…".into(),
            Self::Projects(_) => "Choose project".into(),
            Self::Sessions => "Find session".into(),
            Self::History => "Search conversation history".into(),
            Self::Sandbox => "Sandbox".into(),
            Self::Harnesses => "Harnesses".into(),
            Self::Providers => "Providers".into(),
            Self::Models(provider) => format!("Models · {provider}"),
            Self::Efforts(model) => format!("Effort · {}", model.name),
            Self::ArchivedSessions => "Restore session".into(),
        }
    }

    fn placeholder(&self) -> &'static str {
        match self {
            Self::Actions => "Search actions…",
            Self::Projects(_) => "Search projects…",
            Self::Sessions => "Search sessions…",
            Self::History => "Search saved prompts and replies…",
            Self::Sandbox => "Search sandbox modes…",
            Self::Harnesses => "Search harnesses…",
            Self::Providers => "Search providers…",
            Self::Models(_) => "Search models…",
            Self::Efforts(_) => "Search model presets…",
            Self::ArchivedSessions => "Search archived sessions…",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum PickerCommand {
    Action(&'static str),
    OpenProjects(ProjectPickerIntent),
    OpenSessions,
    StartCodeTask,
    AddProject,
    OpenWorkGraph,
    OpenSettings,
    OpenProjectsPanel,
    OpenThemes,
    ImportSessions,
    NewSession {
        project: ProjectId,
        folder: Option<u64>,
    },
    SwitchProject(ProjectId),
    ChangeDraftProject(ProjectId),
    MoveSession {
        family: Arc<[SessionSummary]>,
        project: ProjectId,
    },
    SelectSession(SessionKey),
    ShowMessage(crate::storage::MessageHit),
    ResumeDraft {
        id: String,
        project: PathBuf,
    },
    OpenScope(PickerScope),
    SetSandbox(crate::runtime::HarnessAccessMode),
    SetHarness(Backend),
    SetHarnessProfile(Backend, String),
    RetryConfiguration,
    SetRuntime {
        model: Box<crate::protocol::Model>,
        effort: Option<String>,
    },
    RestoreSession(crate::sessions::SessionKey),
}

pub(in crate::app) struct PickerState {
    focus: gpui::FocusHandle,
    pub(in crate::app) scope: PickerScope,
    list: Entity<ComponentListState<PickerDelegate>>,
    commands: HashMap<String, PickerCommand>,
    query: Rc<RefCell<String>>,
    _subscription: Subscription,
    previous: Option<Box<PickerState>>,
}

impl PickerState {
    fn replace_rows(
        &self,
        rows: Vec<PickerRow>,
        window: &mut Window,
        cx: &mut Context<FarcasterApp>,
    ) {
        self.list.update(cx, |list, cx| {
            let selected = list.delegate_mut().replace_rows(rows);
            list.set_selected_index(selected, window, cx);
            cx.notify();
        });
    }

    fn pop_previous(&mut self) -> Option<Self> {
        self.previous.take().map(|previous| *previous)
    }

    fn has_ancestor(&self, scope: &PickerScope) -> bool {
        std::iter::successors(self.previous.as_deref(), |page| page.previous.as_deref())
            .any(|page| &page.scope == scope)
    }
}

impl FarcasterApp {
    pub(in crate::app) fn open_session_move_picker(
        &mut self,
        key: &SessionKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(family) = self.sessions.all.checked_family(key) else {
            self.sessions.error = Some("The session family is no longer available to move".into());
            self.notify_session_rail(cx);
            return;
        };
        self.open_picker(
            PickerScope::Projects(ProjectPickerIntent::MoveSession(family)),
            window,
            cx,
        );
    }

    pub(in crate::app) fn prompt_to_add_project(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let intent = self.navigation.picker.as_ref().and_then(|picker| {
            if let PickerScope::Projects(intent) = &picker.scope {
                Some(intent.clone())
            } else {
                None
            }
        });
        if intent.is_none() {
            self.close_picker(window, cx);
        }
        self.choose_project_folder(intent, window, cx);
    }

    pub(in crate::app) fn refresh_project_picker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.navigation.picker.as_ref() else {
            return;
        };
        let PickerScope::Projects(_) = &picker.scope else {
            return;
        };
        let (rows, commands) = self.picker_rows(picker.scope.clone());
        let picker = self.navigation.picker.as_mut().expect("picker is open");
        picker.commands = commands;
        picker.replace_rows(rows, window, cx);
    }

    pub(in crate::app) fn refresh_configuration_picker(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = self
            .navigation
            .picker
            .as_ref()
            .map(|picker| picker.scope.clone())
        else {
            return;
        };
        if !matches!(
            scope,
            PickerScope::Providers | PickerScope::Models(_) | PickerScope::Efforts(_)
        ) {
            return;
        }
        let (rows, commands) = self.picker_rows(scope);
        let picker = self.navigation.picker.as_mut().expect("picker is open");
        picker.commands = commands;
        let list = picker.list.clone();
        let selected = list.update(cx, |list, cx| {
            let selected = list.delegate_mut().replace_rows(rows);
            cx.notify();
            selected
        });
        cx.defer(move |cx| {
            if let Some(window_handle) = cx.active_window() {
                let _ = cx.update_window(window_handle, |_, window, cx| {
                    list.update(cx, |list, cx| list.set_selected_index(selected, window, cx));
                });
            }
        });
    }

    pub(in crate::app) fn picker_focus(&self, cx: &gpui::App) -> Option<gpui::FocusHandle> {
        self.navigation
            .picker
            .as_ref()
            .map(|picker| picker.list.read(cx).focus_handle(cx))
    }

    fn focus_picker(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(focus) = self.picker_focus(cx) {
            self.focus_overlay(&focus, window, cx);
        }
    }

    pub(in crate::app) fn open_picker(
        &mut self,
        scope: PickerScope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner_scope = scope.clone();
        if self.route_overlay_action(window, cx, move |app, window, cx| {
            app.open_picker(owner_scope, window, cx)
        }) {
            return;
        }
        if self.workspace.runtime_picker.open && self.workspace.runtime_picker.worker.is_some() {
            self.set_runtime_picker_open(false, window, cx);
        }
        if scope == PickerScope::Harnesses && self.editable_draft_harness().is_none() {
            return;
        }
        if self
            .navigation
            .picker
            .as_ref()
            .is_some_and(|picker| picker.scope != scope && picker.has_ancestor(&scope))
        {
            let mut page = self.navigation.picker.take().expect("picker has history");
            while page.scope != scope {
                page = page.pop_previous().expect("requested ancestor exists");
            }
            self.navigation.picker = Some(page);
            self.focus_picker(window, cx);
            cx.notify();
            return;
        }
        self.cover_native_workspace_surface(cx);
        if self.navigation.picker.is_none() {
            let sheet_open = self.overlays.view.sessions
                || self.overlays.view.run
                || self.overlays.view.keybindings
                || self.overlays.view.settings
                || self.overlays.view.projects;
            self.navigation.picker_return_focus = if sheet_open {
                self.overlays
                    .sheet_return_focus
                    .clone()
                    .or_else(|| Some(self.chat_composer_focus(cx)))
            } else {
                window.focused(cx)
            };
            if sheet_open {
                if self.overlays.view.settings {
                    self.close_sign_in_terminal(None, cx);
                }
                self.overlays.view.sessions = false;
                self.overlays.view.run = false;
                self.overlays.view.keybindings = false;
                self.overlays.view.settings = false;
                self.overlays.view.projects = false;
                self.overlays.view.pending_setup = false;
                self.overlays.sheet_return_focus = None;
            }
        }
        if matches!(scope, PickerScope::Projects(_)) {
            self.refresh_project_catalog(window, cx);
        }
        let (rows, commands) = self.picker_rows(scope.clone());
        let active_profile_id = (scope == PickerScope::Harnesses)
            .then(|| self.active_profile_id())
            .flatten();
        let selected = configuration::selected_row(
            &rows,
            &commands,
            &self.snapshot,
            (scope == PickerScope::Harnesses)
                .then(|| self.active_harness())
                .flatten(),
            active_profile_id.as_deref(),
        );
        let (mut delegate, handles) = PickerDelegate::new(rows);
        let history_query = (scope == PickerScope::History).then(|| {
            history::configure(&mut delegate, cx.entity().downgrade());
            self.navigation.search.read(cx).value()
        });
        let selected = delegate.preferred_index(selected);
        let confirmed_id = handles.confirmed_id;
        let query = handles.query;
        let list = cx.new(|cx| ComponentListState::new(delegate, window, cx).searchable(true));
        let subscription =
            cx.subscribe_in(
                &list,
                window,
                move |_this, _, event, window, cx| match event {
                    ListEvent::Confirm(_) => {
                        if let Some(id) = confirmed_id.borrow_mut().take() {
                            cx.defer_in(window, move |this, window, cx| {
                                this.execute_picker_row(&id, window, cx);
                            });
                        }
                        cx.stop_propagation();
                    }
                    ListEvent::Cancel => {
                        cx.defer_in(window, |this, window, cx| {
                            this.close_picker(window, cx);
                        });
                        cx.stop_propagation();
                    }
                    ListEvent::Select(_) => {}
                },
            );
        list.update(cx, |list, cx| {
            if let Some(query) = history_query {
                list.set_query(&query, window, cx);
            }
            list.set_selected_index(selected, window, cx);
            if let Some(selected) = selected {
                list.scroll_to_item(selected, gpui::ScrollStrategy::Center, window, cx);
            }
        });
        let previous = self
            .navigation
            .picker
            .take()
            .filter(|_| scope != PickerScope::Actions)
            .and_then(|page| {
                if page.scope == scope {
                    page.previous
                } else {
                    Some(Box::new(page))
                }
            });
        self.navigation.picker = Some(PickerState {
            focus: cx.focus_handle(),
            scope,
            list,
            commands,
            query,
            _subscription: subscription,
            previous,
        });
        self.focus_picker(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn close_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.navigation.picker.take() else {
            return;
        };
        let target = self.navigation.picker_return_focus.take();
        let focus = picker.list.read(cx).focus_handle(cx);
        self.restore_overlay_focus(target, &focus, window, cx);
        self.restore_active_native_workspace_surface(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn picker_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.navigation.picker.as_ref() else {
            return;
        };
        if !picker.query.borrow().is_empty() {
            window.dispatch_action(Box::new(Backspace), cx);
            cx.stop_propagation();
            return;
        }
        self.picker_navigate_back(window, cx);
    }

    pub(in crate::app) fn picker_navigate_back(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.navigation.picker.is_none() {
            return;
        }
        if let Some(previous) = self
            .navigation
            .picker
            .as_mut()
            .and_then(PickerState::pop_previous)
        {
            self.navigation.picker = Some(previous);
            self.focus_picker(window, cx);
            cx.notify();
        } else if matches!(
            self.navigation.picker.as_ref().map(|picker| &picker.scope),
            Some(PickerScope::Actions)
        ) {
            self.close_picker(window, cx);
        } else {
            self.open_picker(PickerScope::Actions, window, cx);
        }
        cx.stop_propagation();
    }

    pub(in crate::app) fn render_picker(
        &self,
        entity: WeakEntity<Self>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let picker = self.navigation.picker.as_ref()?;
        let list = picker.list.clone();
        let t = theme();
        let (picker_width, list_height) = if matches!(&picker.scope, PickerScope::Projects(intent) if intent.opens_session())
        {
            let count = list.read(cx).delegate().row_count().max(1);
            let height = t.size(36.) + t.controls.utility_row * count as f32;
            (t.size(416.), height.min(t.size(480.)))
        } else {
            (t.size(640.), t.size(480.))
        };
        let focus = picker.focus.clone();
        let back_label = picker
            .previous
            .as_ref()
            .map(|page| format!("Back to {}", page.scope.title()))
            .unwrap_or_else(|| "Back to Actions".into());
        let is_root = picker.scope == PickerScope::Actions;
        let back = entity.clone();
        let add = entity.clone();
        let add_project = matches!(picker.scope, PickerScope::Projects(_)).then(|| {
            icon_button_with_size(
                "picker-add-project",
                AppIcon::FolderPlus,
                "Add project",
                AppIconSize::Control,
                ButtonTone::Quiet,
                move |window, cx| {
                    let _ = add.update(cx, |app, cx| app.prompt_to_add_project(window, cx));
                },
            )
            .debug_selector(|| "picker-add-project".into())
        });
        let back_button = (!is_root).then(|| {
            icon_button(
                "picker-back",
                AppIcon::ArrowLeft,
                back_label,
                ButtonTone::Quiet,
                move |window, cx| {
                    let _ = back.update(cx, |app, cx| app.picker_navigate_back(window, cx));
                },
            )
        });
        let close_button = entity.clone();
        let close = entity;
        Some(
            modal(
                "command-picker",
                picker.scope.title(),
                &focus,
                PICKER_KEY_CONTEXT,
                move |window, cx| {
                    let _ = close.update(cx, |this, cx| this.close_picker(window, cx));
                },
                |surface| {
                    surface
                        .w(picker_width)
                        .max_w_full()
                        .overflow_hidden()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .px(theme().space.md)
                                        .py(theme().space.sm)
                                        .flex()
                                        .items_center()
                                        .gap(theme().space.sm)
                                        .children(back_button)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                                .child(picker.scope.title()),
                                        )
                                        .children(add_project)
                                        .child(icon_button(
                                            "picker-close",
                                            AppIcon::X,
                                            "Close picker",
                                            ButtonTone::Quiet,
                                            move |window, cx| {
                                                let _ = close_button.update(cx, |this, cx| {
                                                    this.close_picker(window, cx)
                                                });
                                            },
                                        )),
                                )
                                .child(
                                    List::new(&list)
                                        .search_placeholder(picker.scope.placeholder())
                                        .h(list_height)
                                        .max_h(list_height),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_wrap()
                                        .gap(theme().space.md)
                                        .px(theme().space.md)
                                        .py(theme().space.sm)
                                        .text_size(theme().type_scale.caption)
                                        .text_color(theme().colors.subtle)
                                        .child("↑ ↓ / Tab ⇧Tab Move")
                                        .child("Enter Choose")
                                        .children((!is_root).then_some("Alt+← Back"))
                                        .child("Esc Close"),
                                ),
                        )
                },
            )
            .into_any_element(),
        )
    }

    fn execute_picker_row(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = self
            .navigation
            .picker
            .as_ref()
            .and_then(|picker| picker.commands.get(id))
            .cloned()
        else {
            return;
        };
        match command {
            PickerCommand::RetryConfiguration => {
                if let Some(harness) = self.snapshot.harness {
                    self.send(
                        RuntimeCommand::LoadConfiguration {
                            harness,
                            project: self.snapshot.project.clone(),
                        },
                        cx,
                    );
                }
            }
            PickerCommand::StartCodeTask => {
                self.close_picker(window, cx);
                self.start_task_from_code(window, cx);
            }
            PickerCommand::Action(name) => {
                if let Some(command) = crate::app::ui::keybindings::registry()
                    .into_iter()
                    .find(|command| command.action.name() == name)
                {
                    self.close_picker(window, cx);
                    window.dispatch_action(command.action, cx);
                }
            }
            PickerCommand::OpenScope(PickerScope::Sandbox) => {
                window.dispatch_action(Box::new(crate::app::SetSandbox), cx);
            }
            PickerCommand::OpenScope(PickerScope::Providers) => {
                window.dispatch_action(Box::new(crate::app::SetRuntime), cx);
            }
            PickerCommand::OpenScope(PickerScope::ArchivedSessions) => {
                window.dispatch_action(Box::new(crate::app::RestoreSession), cx);
            }
            PickerCommand::OpenScope(scope) => self.open_picker(scope, window, cx),
            PickerCommand::SetHarness(harness) => {
                if self.editable_draft_harness().is_none()
                    || !crate::agents::backend_statuses()
                        .iter()
                        .any(|backend| backend.id == harness && backend.available)
                {
                    return;
                }
                self.close_picker(window, cx);
                self.change_draft_harness(harness, window, cx);
            }
            PickerCommand::SetHarnessProfile(harness, profile_id) => {
                if self.editable_draft_harness().is_none() {
                    return;
                }
                self.close_picker(window, cx);
                self.change_draft_harness_profile(harness, profile_id, window, cx);
            }
            PickerCommand::SetSandbox(mode) => {
                self.close_picker(window, cx);
                self.set_access_mode(mode, cx);
            }
            PickerCommand::SetRuntime { model, effort } => {
                if self.select_model_with_effort(&model, effort, true, window, cx) {
                    self.close_picker(window, cx);
                }
            }
            PickerCommand::RestoreSession(key) => {
                self.close_picker(window, cx);
                self.request_rail_archive(key, false, window, cx);
            }
            PickerCommand::OpenProjects(intent) => {
                self.open_picker(PickerScope::Projects(intent), window, cx);
            }
            PickerCommand::OpenSessions => {
                self.open_picker(PickerScope::Sessions, window, cx);
            }
            PickerCommand::AddProject => {
                window.dispatch_action(Box::new(crate::app::AddProject), cx);
            }
            PickerCommand::OpenWorkGraph => {
                self.close_picker(window, cx);
                self.open_workgraph_surface(window, cx);
            }
            PickerCommand::OpenProjectsPanel => self.open_projects(window, cx),
            PickerCommand::OpenSettings | PickerCommand::OpenThemes => {
                self.close_picker(window, cx);
                if command == PickerCommand::OpenThemes {
                    self.settings.tab = crate::app::workspace::SettingsTab::Appearance;
                    self.settings.themes.editing = false;
                }
                self.open_settings(window, cx);
            }
            PickerCommand::ImportSessions => {
                self.close_picker(window, cx);
                self.open_session_import(window, cx);
            }
            PickerCommand::NewSession { project, folder } => {
                if let Some(path) = self.local_checkout_path(project) {
                    self.close_picker(window, cx);
                    self.new_session_at_project(path, Some(project.0), folder, window, cx);
                }
            }
            PickerCommand::SwitchProject(project) => {
                self.close_picker(window, cx);
                self.switch_project(project, window, cx);
            }
            PickerCommand::ChangeDraftProject(project) => {
                if let Some(path) = self.local_checkout_path(project) {
                    self.close_picker(window, cx);
                    if self.project.pending_trust_command.is_none()
                        && self.editable_draft_project().as_ref() == Some(&path)
                        && let Some(expected) = self.project.remote_ids.get_mut(&path)
                        && *expected != project.0
                    {
                        // The path stayed the same, but the user selected its new repository.
                        // First send rechecks this ID before using the checkout.
                        *expected = project.0;
                        self.refresh_project_launch_for(Some(project.0), cx);
                        self.notify_composer(cx);
                    } else {
                        self.change_draft_project(path, window, cx);
                    }
                    self.composer.focus.focus(window, cx);
                }
            }
            PickerCommand::MoveSession { family, project } => {
                if let Some(target) = self.local_checkout_path(project) {
                    self.close_picker(window, cx);
                    self.move_session(family, target, window, cx);
                }
            }
            PickerCommand::ShowMessage(hit) => {
                self.close_picker(window, cx);
                self.open_message_hit(hit, window, cx);
            }
            PickerCommand::SelectSession(key) => {
                self.close_picker(window, cx);
                self.select_rail_session(key, window, cx);
            }
            PickerCommand::ResumeDraft { id, project } => {
                self.close_picker(window, cx);
                self.resume_draft_and_focus(id, project, window, cx);
            }
        }
    }

    fn open_project_sessions(&self) -> impl Iterator<Item = &SessionSummary> {
        self.sessions.all.roots().filter(|s| !s.archived)
    }

    fn open_project_drafts(&self) -> impl Iterator<Item = &DraftSession> {
        self.sessions
            .drafts
            .iter()
            .filter(|d| !d.archived && d.session_path.is_none())
    }

    fn project_session_counts(&self) -> HashMap<&Path, usize> {
        let mut counts = HashMap::new();
        let sessions = self.open_project_sessions().map(|s| s.project.as_path());
        let drafts = self.open_project_drafts().map(|d| d.project.as_path());
        for project in sessions.chain(drafts) {
            *counts.entry(project).or_default() += 1;
        }
        counts
    }

    fn switch_project(&mut self, project: ProjectId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(checkout) = self.project.catalog.local_checkout(project) else {
            return;
        };
        let belongs = |path: &Path| checkout.paths.iter().any(|p| path == Path::new(p));
        if (self.sessions.selected_draft.is_some() || self.sidebar_session_path().is_some())
            && belongs(&self.workspace_project())
        {
            return;
        }
        let session = self
            .open_project_sessions()
            .filter(|s| belongs(&s.project))
            .max_by_key(|s| s.modified)
            .map(|s| (s.modified, s.catalog_key()));
        let draft = self
            .open_project_drafts()
            .filter(|d| belongs(&d.project))
            .max_by_key(|d| d.created_ms)
            .filter(|d| {
                session.as_ref().is_none_or(|(time, _)| {
                    UNIX_EPOCH + Duration::from_millis(d.created_ms) > *time
                })
            })
            .map(|d| (d.id.clone(), d.project.clone()));

        let clear_project = self
            .sessions
            .project_filter
            .as_deref()
            .is_some_and(|p| !belongs(p));
        if clear_project {
            self.set_session_project_filter(None, cx);
        }
        self.clear_session_filter(window, cx);
        if let Some((id, path)) = draft {
            self.resume_draft_and_focus(id, path, window, cx);
        } else if let Some((_, key)) = session {
            self.select_rail_session(key, window, cx);
        } else if let Some(path) = self.local_checkout_path(project) {
            self.new_session_at_project(path, Some(project.0), None, window, cx);
        }
    }

    fn local_checkout_path(&self, project: ProjectId) -> Option<PathBuf> {
        let checkout = self.project.catalog.local_checkout(project)?;
        Some(local_checkout_target_path(checkout))
    }

    fn project_picker_rows(
        &self,
        intent: ProjectPickerIntent,
        commands: &mut HashMap<String, PickerCommand>,
    ) -> Vec<PickerRow> {
        let catalog = &self.project.catalog;
        let counts = intent
            .opens_session()
            .then(|| self.project_session_counts());
        let current = self.workspace_project();
        let source = match &intent {
            ProjectPickerIntent::MoveSession(family) => family
                .first()
                .map(|root| (root.project.as_path(), root.project.canonicalize().ok())),
            _ => None,
        };
        let active = (source.is_none()
            && (counts.is_some() || self.snapshot.selected_session.is_some()))
        .then_some(current.as_path());
        let order: HashMap<_, _> =
            ordered_projects(&self.project_catalog_paths(), &self.sessions.all, active)
                .into_iter()
                .enumerate()
                .map(|(index, path)| (path, index))
                .collect();
        let mut projects: Vec<_> = catalog.rows.iter().collect();
        projects.sort_by_cached_key(|project| {
            project
                .local_checkout()
                .map_or((true, usize::MAX), |checkout| {
                    let rank = checkout
                        .paths
                        .iter()
                        .filter_map(|path| order.get(std::path::Path::new(path)))
                        .copied()
                        .min()
                        .unwrap_or(usize::MAX);
                    (false, rank)
                })
        });
        let mut rows = Vec::new();
        if let Some(error) = &catalog.error {
            rows.push(
                PickerRow::new(
                    "projects-error",
                    AppIcon::WarningCircle,
                    "Could not load projects",
                    Some(error.clone()),
                    None,
                    "",
                )
                .disabled(true),
            );
        }
        for project in projects {
            let uid = project.uid;
            let id = format!("project:{:032x}", u128::from_be_bytes(uid.0));
            let row = if let Some(checkout) = project.local_checkout() {
                if source.as_ref().is_some_and(|(path, canonical)| {
                    let target = local_checkout_target_path(checkout);
                    *path == target || canonical.as_ref() == Some(&target)
                }) {
                    continue;
                }
                let command = match &intent {
                    ProjectPickerIntent::Switch => PickerCommand::SwitchProject(uid),
                    ProjectPickerIntent::NewSession => PickerCommand::NewSession {
                        project: uid,
                        folder: None,
                    },
                    ProjectPickerIntent::NewSessionInFolder(folder) => PickerCommand::NewSession {
                        project: uid,
                        folder: Some(*folder),
                    },
                    ProjectPickerIntent::ChangeDraft => PickerCommand::ChangeDraftProject(uid),
                    ProjectPickerIntent::MoveSession(family) => PickerCommand::MoveSession {
                        family: family.clone(),
                        project: uid,
                    },
                };
                let detail = counts.as_ref().map(|counts| {
                    if checkout.paths.iter().any(|p| Path::new(p) == current) {
                        return "Current project".to_owned();
                    }
                    let n: usize = checkout
                        .paths
                        .iter()
                        .filter_map(|p| counts.get(Path::new(p)))
                        .sum();
                    if n == 1 {
                        "1 session".to_owned()
                    } else {
                        format!("{n} sessions")
                    }
                });
                let row = picker_row(
                    commands,
                    &id,
                    command,
                    AppIcon::Folder,
                    &project.name,
                    detail,
                    None,
                    "project",
                );
                if intent == ProjectPickerIntent::Switch {
                    row
                } else {
                    row.removable_project(PathBuf::from(&checkout.default_path))
                }
            } else {
                let machines = project
                    .machines
                    .iter()
                    .map(|machine| machine.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                PickerRow::new(
                    id,
                    AppIcon::Folder,
                    &project.name,
                    Some(machines),
                    None,
                    "project",
                )
                .disabled(true)
            };
            rows.push(row);
        }
        if intent == ProjectPickerIntent::Switch {
            rows.push(picker_row(
                commands,
                "manage-projects",
                PickerCommand::OpenProjectsPanel,
                AppIcon::GearSix,
                "Manage projects",
                None,
                None,
                "checkouts",
            ));
        }
        rows
    }

    fn picker_rows(&self, scope: PickerScope) -> (Vec<PickerRow>, HashMap<String, PickerCommand>) {
        let mut commands = HashMap::new();
        let rows = match scope {
            PickerScope::Actions => return self.action_picker_rows(),
            PickerScope::Harnesses
            | PickerScope::Sandbox
            | PickerScope::Providers
            | PickerScope::Models(_)
            | PickerScope::Efforts(_)
            | PickerScope::ArchivedSessions => self.configuration_picker_rows(scope, &mut commands),
            PickerScope::Projects(intent) => self.project_picker_rows(intent, &mut commands),
            PickerScope::History => Vec::new(),
            PickerScope::Sessions => {
                let mut entries = self
                    .sessions
                    .all
                    .iter()
                    .filter(|session| session.parent_session.is_none())
                    .map(|session| {
                        (
                            session.modified,
                            session.title.clone(),
                            session.project.clone(),
                            Some((session.catalog_key(), session.search_text().to_owned())),
                            None,
                        )
                    })
                    .chain(
                        self.sessions
                            .drafts
                            .iter()
                            .filter(|draft| draft.session_path.is_none())
                            .map(|draft| {
                                (
                                    UNIX_EPOCH + Duration::from_millis(draft.created_ms),
                                    draft.title.clone().unwrap_or_else(|| "New session".into()),
                                    draft.project.clone(),
                                    None,
                                    Some(draft.id.clone()),
                                )
                            }),
                    )
                    .collect::<Vec<_>>();
                entries.sort_by_key(|entry| std::cmp::Reverse(entry.0));
                entries
                    .into_iter()
                    .enumerate()
                    .map(|(index, (_, title, project, session, draft_id))| {
                        let (command, keywords, icon) = if let Some((key, search)) = session {
                            (
                                PickerCommand::SelectSession(key),
                                search,
                                AppIcon::ChatCircle,
                            )
                        } else {
                            (
                                PickerCommand::ResumeDraft {
                                    id: draft_id.expect("draft entry has an id"),
                                    project: project.clone(),
                                },
                                "draft new session".into(),
                                AppIcon::ChatCircleDots,
                            )
                        };
                        picker_row(
                            &mut commands,
                            &format!("session:{index}"),
                            command,
                            icon,
                            &title,
                            Some(self.project.detail(&project)),
                            None,
                            &keywords,
                        )
                    })
                    .collect()
            }
        };
        (rows, commands)
    }
}

#[allow(clippy::too_many_arguments)]
fn picker_row(
    commands: &mut HashMap<String, PickerCommand>,
    id: &str,
    command: PickerCommand,
    icon: AppIcon,
    label: &str,
    detail: Option<String>,
    shortcut: Option<String>,
    keywords: &str,
) -> PickerRow {
    let opens_page = matches!(
        command,
        PickerCommand::OpenScope(_) | PickerCommand::OpenProjects(_) | PickerCommand::OpenSessions
    );
    commands.insert(id.to_owned(), command);
    PickerRow::new(id, icon, label, detail, shortcut, keywords).opens_page(opens_page)
}

fn ordered_projects(
    projects: &[PathBuf],
    sessions: &[SessionSummary],
    open_session_project: Option<&std::path::Path>,
) -> Vec<PathBuf> {
    let mut ordered = sort_projects_by_recency(projects, &project_recency(sessions));
    if let Some(project) = open_session_project
        && let Some(index) = ordered.iter().position(|candidate| candidate == project)
    {
        ordered[..=index].rotate_right(1);
    }
    ordered
}

pub(in crate::app) fn projects_by_recency(
    projects: &[PathBuf],
    sessions: &[SessionSummary],
) -> Vec<(PathBuf, Option<u64>)> {
    let recency = project_recency(sessions);
    sort_projects_by_recency(projects, &recency)
        .into_iter()
        .map(|path| {
            let updated_ms = recency
                .get(&path)
                .and_then(|time| time.as_millis().try_into().ok());
            (path, updated_ms)
        })
        .collect()
}

fn project_recency(sessions: &[SessionSummary]) -> HashMap<PathBuf, Duration> {
    let mut recency = HashMap::<PathBuf, Duration>::new();
    for session in sessions {
        let modified = session
            .modified
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO);
        recency
            .entry(session.project.clone())
            .and_modify(|current| *current = (*current).max(modified))
            .or_insert(modified);
    }
    recency
}

fn sort_projects_by_recency(
    projects: &[PathBuf],
    recency: &HashMap<PathBuf, Duration>,
) -> Vec<PathBuf> {
    let original_order = projects
        .iter()
        .enumerate()
        .map(|(index, project)| (project.clone(), index))
        .collect::<HashMap<_, _>>();
    let mut seen = HashSet::new();
    let mut ordered = projects
        .iter()
        .filter(|project| seen.insert((*project).clone()))
        .cloned()
        .collect::<Vec<_>>();
    ordered.sort_by(|left, right| {
        recency
            .get(right)
            .cmp(&recency.get(left))
            .then_with(|| original_order[left].cmp(&original_order[right]))
    });
    ordered
}

fn local_checkout_target_path(checkout: &farcaster_pairing::sessions::ProjectCheckouts) -> PathBuf {
    std::iter::once(&checkout.default_path)
        .chain(&checkout.paths)
        .map(PathBuf::from)
        .find(|path| path.is_dir())
        .unwrap_or_else(|| PathBuf::from(&checkout.default_path))
}

#[cfg(test)]
#[path = "picker_tests.rs"]
mod tests;
