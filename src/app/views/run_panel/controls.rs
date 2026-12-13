use std::time::Duration;

use gpui::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, Task, WeakEntity, div,
    prelude::FluentBuilder as _,
};

use crate::app::{
    FarcasterApp,
    ui::{
        assets::AppIcon,
        layout::{LayoutMode, shows_right_inline},
        primitives::{
            AppIconSize, activates_button, app_icon, on_press_control, preserve_pointer_focus,
        },
        theme::theme,
    },
};

const PREVIEW_DELAY: Duration = Duration::from_millis(450);
const LEAVE_GRACE: Duration = Duration::from_millis(230);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Agents,
    Plan,
    Jobs,
    Changes,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Self::Agents => "Agents",
            Self::Plan => "Plan",
            Self::Jobs => "Background activity",
            Self::Changes => "Changes",
        }
    }

    fn icon(self) -> AppIcon {
        match self {
            Self::Agents => AppIcon::Robot,
            Self::Plan => AppIcon::ListChecks,
            Self::Jobs => AppIcon::TerminalWindow,
            Self::Changes => AppIcon::GitBranch,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HoverTarget {
    Control(Section),
    Card(Section),
}

struct Indicator {
    section: Section,
    count: String,
    attention: bool,
}

#[derive(Default)]
pub(in crate::app) struct RunPanels {
    indicators: Vec<Indicator>,
    expanded: Vec<Section>,
    preview: Option<Section>,
    held: bool,
    suppress_hover: Option<Section>,
    hovered: Option<HoverTarget>,
    delay: Option<Task<()>>,
}

impl RunPanels {
    pub(in crate::app) fn previewing(&self) -> bool {
        self.preview.is_some()
    }

    pub(in crate::app::views) fn has_expanded(&self) -> bool {
        self.expanded.iter().any(|&section| self.available(section))
    }

    fn available(&self, section: Section) -> bool {
        self.indicators.iter().any(|item| item.section == section)
    }

    fn visible(&self, section: Section) -> bool {
        self.preview == Some(section) || self.expanded.contains(&section)
    }

    pub(super) fn visible_sections(&self) -> impl Iterator<Item = Section> + '_ {
        self.indicators
            .iter()
            .map(|item| item.section)
            .filter(|&section| self.visible(section))
    }

    pub(in crate::app) fn dismiss(&mut self) {
        self.delay = None;
        self.preview = None;
        self.held = false;
        self.hovered = None;
    }
}

impl FarcasterApp {
    pub(in crate::app::views) fn show_run_cards(&self) -> bool {
        let panels = &self.workspace.run_panels;
        !self.overlays.view.run && (panels.previewing() || panels.has_expanded())
    }

    pub(in crate::app::views) fn inspecting_run(&self) -> bool {
        self.visible_review().is_some() || self.views.workgraph_inspector_issue.is_some()
    }

    pub(in crate::app::views) fn prepare_run_controls(&mut self, mode: LayoutMode, cx: &App) {
        self.workspace.run_panels.indicators.clear();
        if !shows_right_inline(mode) || self.inspecting_run() {
            self.workspace.run_panels.dismiss();
            return;
        }
        let workers = self.prepare_workers(&self.views.run_panel.read(cx).prepared_workers);
        let covered = self.native_workspace_covered_by_overlay();
        let panels = &mut self.workspace.run_panels;
        let mut add = |section, count, attention| {
            panels.indicators.push(Indicator {
                section,
                count,
                attention,
            })
        };
        if !workers.rows.is_empty() {
            add(
                Section::Agents,
                workers.rows.len().to_string(),
                workers.needs_input,
            );
        }
        if let Some(progress) = self.views.workgraph_sidebar.read(cx).progress() {
            add(Section::Plan, progress, false);
        }
        let jobs = self.activity.background_jobs.len();
        if jobs > 0
            || self
                .lifecycle
                .performance_monitor
                .as_ref()
                .is_some_and(|monitor| monitor.is_detailed())
        {
            add(Section::Jobs, jobs.to_string(), false);
        }
        let repository = &self.project.repository;
        if repository.backend.is_some() {
            let count = repository
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.changes.len().to_string())
                .unwrap_or_default();
            add(
                Section::Changes,
                count,
                repository.error.is_some() || repository.sync.error.is_some(),
            );
        }
        if covered
            || panels
                .preview
                .is_some_and(|section| !panels.available(section))
        {
            panels.dismiss();
        }
    }

    pub(in crate::app) fn dismiss_run_preview(&mut self, cx: &mut Context<Self>) {
        self.workspace.run_panels.dismiss();
        cx.notify();
    }

    fn toggle_run_section(&mut self, section: Section, cx: &mut Context<Self>) {
        let panels = &mut self.workspace.run_panels;
        panels.dismiss();
        if let Some(index) = panels.expanded.iter().position(|&item| item == section) {
            panels.expanded.swap_remove(index);
        } else {
            panels.expanded.push(section);
        }
        cx.notify();
    }

    fn hover_preview(&mut self, target: HoverTarget, inside: bool, cx: &mut Context<Self>) {
        let panels = &mut self.workspace.run_panels;
        let section = match target {
            HoverTarget::Control(section) if panels.suppress_hover == Some(section) => {
                if !inside {
                    panels.suppress_hover = None;
                }
                return;
            }
            HoverTarget::Control(section) if !panels.expanded.contains(&section) => section,
            HoverTarget::Control(_) => return,
            // Keep the preview open while crossing other cards to reach it.
            HoverTarget::Card(_) => {
                let Some(preview) = panels.preview else {
                    return;
                };
                preview
            }
        };
        if panels.held {
            return;
        }
        // GPUI may deliver enter on the destination before leave on the origin.
        if inside {
            panels.hovered = Some(target);
        } else if panels.hovered.take_if(|old| *old == target).is_none() {
            return;
        }
        let preview = inside.then_some(section);
        if panels.preview == preview {
            panels.delay = None;
            return;
        }
        let delay = if inside { PREVIEW_DELAY } else { LEAVE_GRACE };
        let wait = cx.background_executor().timer(delay);
        panels.delay = Some(cx.spawn(async move |app, cx| {
            wait.await;
            let _ = app.update(cx, |app, cx| {
                let panels = &mut app.workspace.run_panels;
                if !inside || panels.available(section) {
                    panels.preview = preview;
                    cx.notify();
                }
            });
        }));
    }

    pub(in crate::app::views) fn render_run_controls(
        &self,
        entity: WeakEntity<Self>,
    ) -> impl IntoElement {
        let panels = &self.workspace.run_panels;
        div()
            .id("run-controls")
            .debug_selector(|| "run-controls".into())
            .role(gpui::Role::Group)
            .aria_label("Session details")
            .flex()
            .flex_none()
            .items_center()
            .mx_auto()
            .px(theme().space.xs)
            .rounded_full()
            .bg(theme().colors.composer)
            .when(panels.indicators.is_empty(), |row| row.hidden())
            .children(
                panels
                    .indicators
                    .iter()
                    .map(|item| self.run_control(item, entity.clone())),
            )
    }

    fn run_control(&self, item: &Indicator, entity: WeakEntity<Self>) -> impl IntoElement {
        let section = item.section;
        let visible = self.workspace.run_panels.visible(section);
        let id = format!("run-control-{}", section.label());
        let hover = entity.clone();
        let release = entity.clone();
        let click = entity.clone();
        let attention = if item.attention {
            ", needs attention"
        } else {
            ""
        };
        let control = div()
            .id(id.clone())
            .role(gpui::Role::Button)
            .debug_selector(move || id.clone())
            .tab_index(0)
            .aria_label(format!("{} {}{attention}", section.label(), item.count))
            .aria_expanded(visible)
            .flex()
            .items_center()
            .gap(theme().space.xs)
            .px(theme().space.sm)
            .h(theme().controls.icon_button)
            .rounded_full()
            .text_size(theme().type_scale.caption)
            .text_color(theme().colors.muted)
            .cursor_pointer()
            .focus_visible(|c| {
                c.border(theme().border)
                    .border_color(theme().colors.focus_border)
            })
            .hover(|c| c.text_color(theme().colors.text))
            .when(visible, |c| c.text_color(theme().colors.accent))
            .child(app_icon(section.icon(), AppIconSize::Inline))
            .child(item.count.clone())
            .when(item.attention, |c| {
                c.child(
                    div()
                        .size(theme().size(6.))
                        .rounded_full()
                        .bg(theme().colors.warning),
                )
            })
            .on_mouse_down(gpui::MouseButton::Left, preserve_pointer_focus)
            .on_mouse_up(gpui::MouseButton::Left, move |_, _, cx| {
                // A release can generate another hover event under a stationary pointer.
                let _ = release.update(cx, |app, _| {
                    app.workspace.run_panels.suppress_hover = Some(section);
                });
            })
            .on_hover(move |inside, _, cx| {
                let _ = hover.update(cx, |app, cx| {
                    app.hover_preview(HoverTarget::Control(section), *inside, cx)
                });
            })
            .on_key_down(move |event, _, cx| {
                if activates_button(event) {
                    cx.stop_propagation();
                    let _ = entity.update(cx, |app, cx| app.toggle_run_section(section, cx));
                }
            });
        on_press_control(control, move |_, cx| {
            let _ = click.update(cx, |app, cx| app.toggle_run_section(section, cx));
        })
    }

    pub(super) fn run_card(
        &self,
        section: Section,
        entity: WeakEntity<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let id = format!("run-card-{}", section.label());
        let hover = entity.clone();
        let outside = entity.clone();
        crate::app::ui::primitives::floating_surface()
            .id(id.clone())
            .debug_selector(move || id.clone())
            .occlude()
            .bg(theme().colors.composer)
            .flex()
            .flex_col()
            .min_h_0()
            .px(theme().space.md)
            .py(theme().space.sm)
            .on_hover(move |inside, _, cx| {
                let _ = hover.update(cx, |app, cx| {
                    app.hover_preview(HoverTarget::Card(section), *inside, cx)
                });
            })
            .when(self.workspace.run_panels.preview == Some(section), |card| {
                card.capture_any_mouse_down(move |_, _, cx| {
                    let _ = entity.update(cx, |app, _| {
                        app.workspace.run_panels.held = true;
                        app.workspace.run_panels.delay = None;
                    });
                })
                .on_mouse_down_out(move |_, _, cx| {
                    let _ = outside.update(cx, |app, cx| app.dismiss_run_preview(cx));
                })
            })
    }
}
