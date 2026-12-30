use gpui::{
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};
use gpui_component::{Icon, Sizable as _};

use super::shell::{SurfaceAction, header};
use crate::{
    agents::Backend,
    app::{
        AppSurface, FarcasterApp, PickerScope, ProjectPickerIntent,
        ui::{
            assets::AppIcon,
            grid::header_height,
            layout::{ChatColumn, WorkspaceLayout, narrow_toolbar},
            navigation::{Command, command_key},
            primitives::{AppTooltip as _, icon_control, on_button_press},
            theme::theme,
        },
        views::session_rail::draft_title,
        workspace::editor::effective_editor_choice,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum TabStyle {
    IconsAndLabels,
    ChatIcon,
    LabelsOnly,
    IconsOnly,
}

impl TabStyle {
    fn for_width(available: Pixels) -> Self {
        let t = theme();
        if available > t.size(445.) {
            Self::IconsAndLabels
        } else if available > t.size(362.) {
            Self::ChatIcon
        } else if available >= t.size(298.) {
            Self::LabelsOnly
        } else {
            Self::IconsOnly
        }
    }
}

impl FarcasterApp {
    fn workspace_session(&self) -> (Option<Backend>, String) {
        if let Some(session) = self.sidebar_catalog_row(&self.sessions.all) {
            return (Some(session.harness), session.title.clone());
        }
        if let Some(id) = self.sessions.selected_draft.as_deref()
            && let Some(draft) = self.sessions.drafts.iter().find(|draft| draft.id == id)
        {
            let text = self
                .composer
                .sessions
                .text_for(&crate::sessions::draft_target(id));
            return (draft.harness, draft_title(draft, text));
        }
        (self.snapshot.harness, "New session".into())
    }

    pub(in crate::app::views) fn render_workspace_bar(
        &self,
        entity: WeakEntity<Self>,
        layout: WorkspaceLayout,
    ) -> impl IntoElement {
        let t = theme();
        let navigation = layout.navigation_width();
        let tools = layout.tools_width();
        let inset = ChatColumn::for_window(layout.width).inset(layout.center_width());
        // A hidden sidebar moves its buttons into the conversation margins.
        let margin = |pane: Option<Pixels>, buttons: Pixels| {
            if pane.is_some() {
                inset
            } else {
                (inset - buttons).max(t.size(14.))
            }
        };
        let start = margin(layout.sessions, navigation);
        let end = margin(layout.details, tools);
        let available = layout.width - navigation - tools - start - end;
        let recording = self.workspace.voice.recording().filter(|_| {
            self.workspace.surface != AppSurface::Chat
                || self.workspace.voice.composer_voice().is_none()
        });
        let show_title = recording.is_none() || available >= t.size(245.);
        let meter_width = (available - t.size(if show_title { 175. } else { 108. }))
            .clamp(t.size(56.), t.size(144.));
        let style = TabStyle::for_width(if recording.is_some() {
            available - meter_width - t.size(12.)
        } else {
            available
        });
        let compact = style == TabStyle::IconsOnly;
        let project = self.workspace_project();
        let (harness, title) = self.workspace_session();
        let title_size = if narrow_toolbar(layout.width) {
            t.type_scale.body
        } else {
            t.size(15.)
        };
        let middle = header("workspace-bar", entity.clone())
            .flex_1()
            .min_w_0()
            .pl(start)
            .pr(end)
            .gap(if compact { t.space.xs } else { t.size(12.) })
            .when(show_title, |row| {
                row.child(session_identity(
                    entity.clone(),
                    self.project.label(&project),
                    title,
                    title_size,
                    compact,
                ))
            })
            .when_some(recording, |row, meter| {
                row.child(div().flex_none().w(meter_width).child(meter.clone()))
            })
            .child(self.render_surface_switcher(entity.clone(), &project, harness, style));

        div()
            .flex_none()
            .h(header_height())
            .flex()
            .when(layout.sessions.is_none(), |row| {
                row.child(self.session_navigation(entity.clone(), layout))
            })
            .child(middle)
            .when(layout.details.is_none(), |row| {
                row.child(self.project_tools(entity, layout))
            })
    }

    fn render_surface_switcher(
        &self,
        entity: WeakEntity<Self>,
        project: &std::path::Path,
        harness: Option<Backend>,
        style: TabStyle,
    ) -> impl IntoElement {
        let t = theme();
        let (modifier, chat_hint) = if cfg!(target_os = "macos") {
            ("Cmd", "Cmd+G in app views; Ctrl+G Ctrl+G anywhere")
        } else {
            ("Ctrl", "Ctrl+G Ctrl+G anywhere")
        };
        let icons_only = style == TabStyle::IconsOnly;
        let editor = effective_editor_choice(self.settings.editor_choice, project);
        let status = self.workspace.terminal.status(project);
        // Keep button widths stable when the selected label changes weight.
        let tab = |surface,
                   id: &'static str,
                   caption: &'static str,
                   label: String,
                   (brand, symbol),
                   (full_width, text_width),
                   action: SurfaceAction| {
            let entity = entity.clone();
            let active = self.workspace.surface == surface;
            let (width, icon) = match (style, surface) {
                (TabStyle::IconsOnly, _) => (34., Some((symbol, t.icons.control))),
                (TabStyle::IconsAndLabels, _) | (TabStyle::ChatIcon, AppSurface::Chat) => {
                    (full_width, Some((brand, t.size(17.))))
                }
                _ => (text_width, None),
            };
            on_button_press(
                icon_control(id, label)
                    .role(gpui::Role::Tab)
                    .debug_selector(move || id.into())
                    .aria_selected(active)
                    .w(t.size(width))
                    .rounded(t.size(5.))
                    .gap(t.size(6.))
                    .text_size(t.type_scale.body)
                    .text_color(t.colors.muted)
                    .font_weight(FontWeight::MEDIUM)
                    .hover(|control| control.bg(t.colors.highlight).text_color(t.colors.text))
                    .when(active, |tab| {
                        tab.bg(t.colors.highlight)
                            .text_color(t.colors.text)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when_some(icon, |tab, (icon, size)| {
                        tab.child(
                            Icon::new(icon)
                                .with_size(size)
                                .when(active, |icon| icon.text_color(t.colors.accent)),
                        )
                    })
                    .when(!icons_only, |tab| {
                        tab.child(div().min_w_0().truncate().child(caption))
                    })
                    .when_some(
                        status.filter(|_| surface == AppSurface::Terminal),
                        |tab, status| {
                            tab.relative().child(
                                div()
                                    .absolute()
                                    .right(t.size(2.))
                                    .top(t.size(2.))
                                    .size(t.size(7.))
                                    .rounded_full()
                                    .bg(super::terminal::status_color(status.state)),
                            )
                        },
                    ),
                move |window, cx| {
                    let _ = entity.update(cx, |app, cx| action(app, window, cx));
                },
            )
        };
        div()
            .id("workspace-surface-tabs")
            .role(gpui::Role::TabList)
            .aria_label("Workspace views")
            .h(header_height())
            .flex_none()
            .flex()
            .items_center()
            .mr(-t.size(if icons_only { 7. } else { 10. }))
            .when(!icons_only, |tabs| tabs.gap(t.size(2.)))
            .child(tab(
                AppSurface::Chat,
                "show-chat-surface",
                "Chat",
                format!(
                    "Chat composer · {} ({chat_hint})",
                    crate::agents::backend_display_name(harness)
                ),
                (AppIcon::for_harness(harness), AppIcon::ChatCircleDots),
                (71., 49.),
                Self::show_chat_surface,
            ))
            .child(tab(
                AppSurface::Editor,
                "show-editor-surface",
                "Editor",
                format!(
                    "Editor · {} ({modifier}+E in app views; {} anywhere)",
                    editor.label(),
                    command_key(Command::Editor)
                ),
                (AppIcon::for_editor(editor), AppIcon::Code),
                (78., 57.),
                Self::show_editor_surface,
            ))
            .child(tab(
                AppSurface::Terminal,
                "show-terminal-surface",
                "Terminal",
                format!(
                    "Terminal · {}Ghostty ({modifier}+T in app views; {} anywhere)",
                    status.map_or_else(String::new, |status| format!("{} · ", status.label)),
                    command_key(Command::Terminal)
                ),
                (AppIcon::Ghostty, AppIcon::TerminalWindow),
                (94., 72.),
                Self::show_terminal_surface,
            ))
    }
}

fn session_identity(
    entity: WeakEntity<FarcasterApp>,
    project: String,
    title: String,
    title_size: Pixels,
    compact: bool,
) -> gpui::Div {
    let t = theme();
    let line = t.size(20.);
    let (padding, project_share) = if compact {
        (t.size(2.), 0.43)
    } else {
        (t.size(5.), 0.36)
    };
    let title = gpui::SharedString::from(title);
    let picker = on_button_press(
        icon_control("open-projects", format!("Switch project · {project}"))
            .debug_selector(|| "open-projects".into())
            .w_auto()
            .min_w_0()
            .max_w(gpui::relative(project_share))
            .mx(-padding)
            .px(padding)
            .rounded(t.size(5.))
            .text_size(t.type_scale.body)
            .line_height(line)
            .text_color(t.colors.muted)
            .hover(|button| button.bg(t.colors.highlight).text_color(t.colors.text))
            .child(
                div()
                    .debug_selector(|| "workspace-project-name".into())
                    .min_w_0()
                    .truncate()
                    .child(project),
            ),
        move |window, cx| {
            let _ = entity.update(cx, |app, cx| {
                app.open_picker(
                    PickerScope::Projects(ProjectPickerIntent::Switch),
                    window,
                    cx,
                )
            });
        },
    );
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .gap(padding + t.size(2.))
        .child(picker)
        .child(
            div()
                .flex_none()
                .text_size(t.type_scale.body)
                .text_color(t.colors.subtle.opacity(0.78))
                .child("/"),
        )
        .child(
            div()
                .id("workspace-session-title")
                .role(gpui::Role::Label)
                .aria_value(title.clone())
                .debug_selector(|| "workspace-session-title".into())
                .min_w_0()
                .h(line)
                .line_height(line)
                .truncate()
                .text_size(title_size)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.colors.text)
                .app_tooltip(title.clone())
                .child(title),
        )
}
