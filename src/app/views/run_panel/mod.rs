use crate::app::ui::primitives::SelectionStyle as _;
pub(in crate::app) mod agents;
mod background_jobs;
mod controls;
pub(crate) use crate::app::ui::change_tree;
pub(in crate::app) use controls::RunPanels;
#[cfg(test)]
mod expanded_tests;
#[cfg(test)]
mod order_tests;
mod performance;
mod repository;
mod repository_controls;
mod repository_presentation;
mod resize;
pub(super) mod review;
#[cfg(test)]
mod tests;
pub(in crate::app::views) mod worker_list;

use gpui::{
    FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, ScrollAnchor,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, WeakEntity, div,
    prelude::FluentBuilder as _, uniform_list,
};

pub(super) use resize::clamped_run_panel_width;

use self::{
    agents::{AgentSection, agent_section},
    background_jobs::background_job_row,
    performance::render_performance,
};
use super::super::{FarcasterApp, RunPanelView};
use crate::{
    agent_activity::{AgentActivity, WorkerActivityKey},
    app::ui::primitives::{ButtonTone, activates_button, button, panel, section_heading},
    app::ui::theme::theme,
    sessions::{SessionCatalog, SessionKey, SessionSummary},
};

pub(crate) struct RepositoryView<'a> {
    pub(crate) count: usize,
    pub(crate) state: &'a change_tree::ChangeTreeState,
    pub(crate) search: &'a gpui::Entity<gpui_component::input::InputState>,
    pub(crate) query: &'a str,
    pub(crate) scroll: &'a ScrollHandle,
}

pub(super) struct WorkerListView<'a> {
    pub scroll: &'a ScrollHandle,
    pub anchor: &'a ScrollAnchor,
    pub expanded: bool,
    pub prepared: &'a worker_list::WorkerCache,
    pub list: &'a gpui::UniformListScrollHandle,
    pub rows: &'a std::cell::RefCell<worker_list::WorkerKeys>,
    pub main_focus: &'a gpui::FocusHandle,
    pub reveal_selected: bool,
}

pub(in crate::app) const RECENT_WORKERS: usize = 3;

fn run_panel_agent_rows<'a>(
    sessions: &'a SessionCatalog,
    activities: &std::collections::HashMap<WorkerActivityKey, AgentActivity>,
    root: Option<&'a SessionSummary>,
) -> Vec<(AgentActivity, usize, &'a SessionSummary, AgentSection)> {
    let Some(root) = root else {
        return Vec::new();
    };
    sessions
        .descendants(root)
        .into_iter()
        .filter_map(|(session, depth)| {
            let activity = activities
                .get(&session.activity_key())
                .cloned()
                .unwrap_or_else(|| AgentActivity::limited_fallback(session));
            let section = agent_section(activity.lifecycle, activity.limited, session.is_running);
            (section != AgentSection::Hidden).then_some((activity, depth, session, section))
        })
        .collect()
}

fn ordered_worker_rows<'a>(
    sessions: &'a SessionCatalog,
    activities: &std::collections::HashMap<WorkerActivityKey, AgentActivity>,
    root: Option<&'a SessionSummary>,
) -> Vec<(AgentActivity, usize, &'a SessionSummary, AgentSection)> {
    let mut workers = run_panel_agent_rows(sessions, activities, root);
    workers.sort_by(|(_, _, left, _), (_, _, right, _)| {
        (right.created_at, &right.id).cmp(&(left.created_at, &left.id))
    });
    workers
}

pub(in crate::app) fn worker_navigation_rows<'a>(
    sessions: &'a SessionCatalog,
    activities: &std::collections::HashMap<WorkerActivityKey, AgentActivity>,
    root: Option<&'a SessionSummary>,
) -> Vec<&'a SessionSummary> {
    let Some(root) = root else {
        return Vec::new();
    };
    std::iter::once(root)
        .chain(
            ordered_worker_rows(sessions, activities, Some(root))
                .into_iter()
                .map(|(_, _, session, _)| session),
        )
        .collect()
}

#[cfg(test)]
pub(crate) fn live_run_panel_agent_rows<'a>(
    sessions: &'a SessionCatalog,
    activities: &std::collections::HashMap<WorkerActivityKey, AgentActivity>,
    selected: Option<&std::path::Path>,
) -> Vec<(AgentActivity, usize, &'a SessionSummary, AgentSection)> {
    run_panel_agent_rows(sessions, activities, sessions.root_for_path(selected))
}

impl FarcasterApp {
    fn main_agent_row(
        root: &SessionSummary,
        selected: Option<&SessionKey>,
        focus: &gpui::FocusHandle,
        entity: WeakEntity<Self>,
        run_panel: WeakEntity<RunPanelView>,
    ) -> gpui::AnyElement {
        let root_key = root.catalog_key();
        let is_selected = selected == Some(&root_key);
        let key_root = root_key.clone();
        let app = entity.clone();
        let key_app = entity;
        let main_panel = run_panel.clone();
        let key_panel = run_panel;
        let control = agents::conversation_row("run-panel-main-agent", is_selected)
            .track_focus(focus)
            .aria_selected(is_selected)
            .h(theme().controls.icon_button)
            .flex_none()
            .ml(-theme().space.sm)
            .px(theme().space.sm)
            .py_0()
            .text_size(theme().type_scale.body_small)
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme().colors.muted)
            .line_height(theme().type_scale.line_body)
            .selection_style(is_selected)
            .debug_selector(|| "run-panel-main-agent".into())
            .aria_label("Show main agent transcript")
            .on_mouse_down(
                gpui::MouseButton::Left,
                crate::app::ui::primitives::preserve_pointer_focus,
            )
            .on_click(move |_, window, cx| {
                let _ = main_panel.update(cx, |view, cx| {
                    view.collapse_workers();
                    cx.notify();
                });
                let _ = app.update(cx, |this, cx| {
                    this.select_rail_session(root_key.clone(), window, cx);
                });
            })
            .on_key_down(move |event, window, cx| {
                if activates_button(event) {
                    cx.stop_propagation();
                    let _ = key_panel.update(cx, |view, cx| {
                        view.collapse_workers();
                        cx.notify();
                    });
                    let _ = key_app.update(cx, |this, cx| {
                        this.select_rail_session(key_root.clone(), window, cx);
                    });
                }
            })
            .child("Main agent");
        div()
            .debug_selector(|| "run-panel-main-heading".into())
            .h(crate::app::ui::grid::header_height())
            .flex_none()
            .flex()
            .items_center()
            .child(control)
            .into_any_element()
    }

    fn expanded_worker_list(
        &self,
        prepared: &worker_list::PreparedWorkers,
        selected: Option<&SessionKey>,
        entity: WeakEntity<Self>,
        view: &WorkerListView<'_>,
    ) -> gpui::AnyElement {
        let rows = prepared.visible.clone();
        let keys = prepared.keys.clone();
        let row_height =
            theme().type_scale.line_body * 2.0 + theme().space.xs * 2.0 + theme().space.sm;
        worker_list::reconcile(view.list, view.rows, &keys, row_height);
        if view.reveal_selected {
            let index = rows
                .iter()
                .position(|row| Some(&row.session_key) == selected);
            if let Some(index) = index {
                view.list
                    .scroll_to_item(index, gpui::ScrollStrategy::Nearest);
            }
        }
        let selected = selected.cloned();
        let anchor = view.anchor.clone();
        let count = keys.len();
        let render: worker_list::RenderRow = std::rc::Rc::new(move |index, cx| {
            let Some(row) = rows.get(index) else {
                return div().into_any_element();
            };
            let Some(app) = entity.upgrade() else {
                return div().into_any_element();
            };
            let row = app
                .read(cx)
                .agent_card(
                    row,
                    selected.as_ref() == Some(&row.session_key),
                    &anchor,
                    entity.clone(),
                )
                .unwrap_or_else(|| div().into_any_element());
            div()
                .h(row_height)
                .line_height(theme().type_scale.line_body)
                .child(row)
                .into_any_element()
        });
        let visible_render = render.clone();
        uniform_list("expanded-worker-rows", count, move |range, _, cx| {
            let count = range.len();
            let started = std::time::Instant::now();
            let rows = range
                .map(|index| visible_render(index, cx))
                .collect::<Vec<_>>();
            let elapsed = started.elapsed();
            if elapsed.as_millis() >= 16 {
                zlog::warn!(
                    "PERF operation=worker_rows.build count={} elapsed_ms={:.2}",
                    count,
                    elapsed.as_secs_f64() * 1000.0
                );
            }
            rows
        })
        .track_scroll(view.list)
        .with_decoration(worker_list::FocusedRow {
            handles: keys,
            render,
        })
        .size_full()
        .into_any_element()
    }

    pub(in crate::app) fn sidebar_worker_root(&self) -> Option<&SessionSummary> {
        self.sessions
            .all
            .root_for_row(self.sidebar_catalog_row(&self.sessions.all)?)
    }

    fn prepare_workers(
        &self,
        cache: &worker_list::WorkerCache,
    ) -> std::rc::Rc<worker_list::PreparedWorkers> {
        let root = self.sidebar_worker_root();
        let root_key = root.map(|session| session.catalog_key());
        let mut cache = cache.borrow_mut();
        if let Some(prepared) = cache.as_ref().filter(|cache| cache.root == root_key) {
            prepared.clone()
        } else {
            #[cfg(test)]
            worker_list::PREPARATIONS.with(|count| count.set(count.get() + 1));
            let started = std::time::Instant::now();
            let rows: Vec<_> = ordered_worker_rows(&self.sessions.all, &self.activity.agents, root)
                .into_iter()
                .map(|(activity, depth, session, _)| {
                    let activity_key = session.activity_key();
                    std::rc::Rc::new(worker_list::WorkerRow {
                        activity,
                        depth,
                        session: session.clone(),
                        focus: self.activity.row_focus.get(&activity_key).cloned(),
                        session_key: session.catalog_key(),
                    })
                })
                .collect();
            let (visible, keys) = rows
                .iter()
                .filter_map(|row| {
                    let focus = row.focus.as_ref()?;
                    let key = format!("session:{:?}", row.session_key);
                    Some((row.clone(), (key, focus.clone())))
                })
                .unzip();
            let older_by_key = rows
                .iter()
                .enumerate()
                .skip(RECENT_WORKERS)
                .map(|(i, row)| (row.session_key.clone(), i))
                .collect();
            let prepared = std::rc::Rc::new(worker_list::PreparedWorkers {
                root: root_key,
                needs_input: rows.iter().any(|row| {
                    row.activity.lifecycle == crate::agent_activity::AgentLifecycle::NeedsInput
                }),
                older_by_key,
                rows,
                visible: std::rc::Rc::new(visible),
                keys: std::rc::Rc::new(keys),
            });
            *cache = Some(prepared.clone());
            let elapsed = started.elapsed();
            if elapsed.as_millis() >= 16 {
                zlog::warn!(
                    "PERF operation=worker_rows.prepare elapsed_ms={:.2}",
                    elapsed.as_secs_f64() * 1000.0
                );
            }
            prepared
        }
    }

    fn render_agents(
        &self,
        entity: WeakEntity<Self>,
        run_panel: WeakEntity<RunPanelView>,
        worker_view: &WorkerListView<'_>,
    ) -> (Option<gpui::AnyElement>, gpui::Stateful<gpui::Div>) {
        let expanded = worker_view.expanded;
        let selected = self
            .sidebar_catalog_row(&self.sessions.all)
            .map(|row| row.catalog_key());
        let root = self.sidebar_worker_root();
        let root_key = root.map(|session| session.catalog_key());
        let prepared = self.prepare_workers(worker_view.prepared);
        let workers = &prepared.rows;
        let older_selected = selected
            .as_ref()
            .and_then(|key| prepared.older_by_key.get(key));
        let hidden_count = workers
            .len()
            .saturating_sub(RECENT_WORKERS + usize::from(older_selected.is_some()));
        let expand_panel = run_panel.clone();
        let conversation = if expanded {
            self.expanded_worker_list(&prepared, selected.as_ref(), entity.clone(), worker_view)
        } else {
            inspector_section()
                .children(
                    workers
                        .iter()
                        .take(RECENT_WORKERS)
                        .chain(older_selected.into_iter().map(|&index| &workers[index]))
                        .filter_map(|row| {
                            self.agent_card(
                                row,
                                selected.as_ref() == Some(&row.session_key),
                                worker_view.anchor,
                                entity.clone(),
                            )
                        }),
                )
                .when(hidden_count > 0, |section| {
                    section.child(
                        button(
                            "show-older-workers",
                            format!("Show more (+{hidden_count})"),
                            ButtonTone::Quiet,
                            true,
                            move |_, cx| {
                                if let Some(root) = root_key.clone() {
                                    let _ = expand_panel.update(cx, |view, cx| {
                                        view.expand_workers(root);
                                        cx.notify();
                                    });
                                }
                            },
                        )
                        .debug_selector(|| "show-more-workers".into()),
                    )
                })
                .into_any_element()
        };
        let main = root.map(|root| {
            Self::main_agent_row(
                root,
                selected.as_ref(),
                worker_view.main_focus,
                entity,
                run_panel,
            )
        });
        let activity = div()
            .id("run-panel-activity")
            .mx(-theme().space.xs)
            .px(theme().space.xs)
            .min_h_0()
            .when(expanded, |activity| activity.flex_1().overflow_y_hidden())
            .when(!expanded, |activity| {
                activity
                    .overflow_y_scroll()
                    .track_scroll(worker_view.scroll)
            })
            .flex()
            .flex_col()
            .gap(theme().space.md)
            .child(conversation);
        (main, activity)
    }

    fn render_background_activity(&self) -> gpui::Div {
        inspector_section()
            .when_some(
                self.lifecycle
                    .performance_monitor
                    .as_ref()
                    .filter(|monitor| monitor.is_detailed()),
                |run, monitor| run.child(render_performance(&monitor.summary)),
            )
            .when(!self.activity.background_jobs.is_empty(), |run| {
                run.child(section_heading(format!(
                    "Background jobs ({})",
                    self.activity.background_jobs.len()
                )))
                .children(self.activity.background_jobs.iter().map(background_job_row))
            })
    }

    pub(super) fn render_run_panel(
        &self,
        entity: WeakEntity<Self>,
        run_panel: WeakEntity<RunPanelView>,
        worker_view: &WorkerListView<'_>,
        browser: &RepositoryView<'_>,
    ) -> impl IntoElement {
        let expanded = worker_view.expanded;
        use controls::Section;
        let panels = &self.workspace.run_panels;
        if self.show_run_cards() {
            let cards = panels.visible_sections().map(|section| {
                let card = self.run_card(section, entity.clone());
                match section {
                    Section::Agents => {
                        let (main, activity) =
                            self.render_agents(entity.clone(), run_panel.clone(), worker_view);
                        card.when(expanded, |card| card.flex_1().min_h(theme().size(156.)))
                            .children(main)
                            .child(activity)
                    }
                    Section::Plan => card
                        .overflow_y_scroll()
                        .max_h(theme().size(460.0))
                        .child(self.views.workgraph_sidebar.clone()),
                    Section::Jobs => card
                        .overflow_y_scroll()
                        .max_h(theme().size(380.0))
                        .child(self.render_background_activity()),
                    Section::Changes => card
                        .flex_1()
                        .min_h(theme().size(180.0))
                        .max_h(theme().size(158. + 30. * browser.count.min(12) as f32))
                        .child(self.render_repository(entity.clone(), run_panel.clone(), browser)),
                }
            });
            return div()
                .size_full()
                .flex()
                .flex_col()
                .gap(theme().space.md)
                .children(cards)
                .into_any_element();
        }
        let (main, activity) = self.render_agents(entity.clone(), run_panel.clone(), worker_view);
        let activity = activity.when(!expanded, |activity| {
            activity
                .flex_none()
                .max_h(theme().size(320.0))
                .child(self.views.workgraph_sidebar.clone())
                .child(self.render_background_activity())
        });
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .pb(theme().space.md)
            .px(crate::app::ui::grid::inspector_inset())
            .child(
                div()
                    .debug_selector(|| "run-panel-top-row".into())
                    .h(crate::app::ui::grid::header_height())
                    .flex_none()
                    .on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                        window.start_window_move();
                    }),
            )
            .children(main)
            .child(activity.mt(theme().space.xs))
            .when(
                !expanded && self.project.repository.backend.is_some(),
                |run| run.child(self.render_repository(entity, run_panel, browser)),
            );
        panel()
            .size_full()
            .rounded_none()
            .border_0()
            .bg(theme().colors.composer)
            .child(body)
            .into_any_element()
    }
}

fn inspector_section() -> gpui::Div {
    div().flex().flex_col().gap(theme().space.sm)
}
