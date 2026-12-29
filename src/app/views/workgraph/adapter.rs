use crate::app::ui::primitives::AppTooltip as _;
mod catalog;
mod create;
mod detail;

pub(super) use create::CreateStage;

use std::{path::PathBuf, rc::Rc};

use super::{
    components::{render_create_form, render_plan_list, render_session_goal},
    contract::{PlanData, PlanLoadState, PlanRow},
    core::{create_form_valid, plan_rows},
    layout::{BoardLayoutMode, board_layout},
};
use crate::{
    app::FarcasterApp,
    app::ui::assets::AppIcon,
    app::ui::primitives::{
        ButtonTone, FeedbackTone, ListRows, SearchField, VirtualList, button, feedback, icon_button,
    },
    app::ui::theme::theme,
};
use gpui::{
    AppContext as _, Context, Entity, FocusHandle, Focusable as _, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _, Subscription,
    Task, WeakEntity, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use workgraph::{link_session, load_selected_plan};

pub(crate) const WORKGRAPH_KEY_CONTEXT: &str = "PiWorkGraph";

pub(crate) struct WorkGraphBoardView {
    app: WeakEntity<FarcasterApp>,
    store: Result<crate::app::persistence::SharedStateStore, String>,
    project: PathBuf,
    state: PlanLoadState,
    nodes: VirtualList<(Option<u64>, String), PlanRow, String>,
    focus: FocusHandle,
    pub(super) selected: Option<u64>,
    plan: Option<u64>,
    all_plans: bool,
    catalog: catalog::CatalogState,
    create_stage: CreateStage,
    pub(super) active_session: Option<(String, String)>,
    session_goal: Option<crate::agents::SessionGoal>,
    search: Entity<InputState>,
    create_title: Entity<InputState>,
    create_detail: Entity<TextareaState>,
    refresh: Option<Task<()>>,
    editing: bool,
    _subscriptions: Vec<Subscription>,
}

impl WorkGraphBoardView {
    pub(crate) fn new(
        app: WeakEntity<FarcasterApp>,
        store: Result<crate::app::persistence::SharedStateStore, String>,
        project: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = read_plan(&store, &project, None, None);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let create_title =
            cx.new(|cx| InputState::new(window, cx).placeholder("What should be true?"));
        let create_detail = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(3, 6)
                .submit_on_enter(false)
        });
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |_, _, _: &InputEvent, _, cx| {
                cx.notify();
            }),
            cx.subscribe_in(
                &create_title,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { shift: false, .. } => {
                        this.submit_create_inputs(window, cx);
                    }
                    InputEvent::PressEnter { .. } | InputEvent::Blur | InputEvent::Focus => {}
                },
            ),
            cx.subscribe_in(&create_detail, window, |_, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ];
        Self {
            app,
            store,
            project,
            state,
            nodes: VirtualList::default(),
            focus: cx.focus_handle(),
            selected: None,
            plan: None,
            all_plans: false,
            catalog: catalog::CatalogState::default(),
            create_stage: CreateStage::Closed,
            active_session: None,
            session_goal: None,
            search,
            create_title,
            create_detail,
            refresh: None,
            editing: false,
            _subscriptions: subscriptions,
        }
    }

    fn set_state(&mut self, state: PlanLoadState) {
        self.catalog.invalidate();
        self.nodes.invalidate();
        self.state = state;
    }

    fn select_snapshot(&mut self) {
        let session = self.active_session.as_ref().map(|(id, _)| id.as_str());
        self.nodes = VirtualList::default();
        if let PlanLoadState::Ready(data) = &mut self.state
            && let Err(error) = data.select_plan(session, self.plan)
        {
            self.set_state(PlanLoadState::Failed(error));
        }
    }

    fn session_id(&self) -> Option<&str> {
        self.active_session.as_ref().map(|(id, _)| id.as_str())
    }

    pub(crate) fn refresh_for(
        &mut self,
        project: PathBuf,
        active_session: Option<(String, String)>,
        session_goal: Option<Option<crate::agents::SessionGoal>>,
        cx: &mut Context<Self>,
    ) {
        if self.project != project || self.active_session != active_session {
            self.plan = None;
            self.all_plans = false;
            self.selected = None;
            self.catalog = catalog::CatalogState::default();
            self.refresh = None;
            self.editing = false;
            self.active_session = active_session;
            if self.project == project && matches!(self.state, PlanLoadState::Ready(_)) {
                self.select_snapshot();
            } else {
                self.nodes = VirtualList::default();
                self.state = read_plan(&self.store, &project, self.session_id(), None);
            }
            self.session_goal = None;
        }
        self.project = project;
        if let Some(goal) = session_goal {
            self.session_goal = goal;
        }
        self.refresh(cx);
    }

    pub(crate) fn set_session_goal(
        &mut self,
        goal: Option<crate::agents::SessionGoal>,
        cx: &mut Context<Self>,
    ) {
        if self.session_goal != goal {
            self.session_goal = goal;
            cx.notify();
        }
    }

    fn refresh_sidebar_after_edit(&self, cx: &mut Context<Self>) {
        let _ = self.app.update(cx, |app, cx| {
            app.views
                .workgraph_sidebar
                .update(cx, |view, cx| view.invalidate_and_refresh(cx));
        });
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.editing {
            return;
        }
        let store = self.store.clone();
        let project = self.project.clone();
        let session_id = self.session_id().map(str::to_owned);
        let plan = self.plan;
        let load =
            cx.background_spawn(
                async move { read_plan(&store, &project, session_id.as_deref(), plan) },
            );
        self.refresh = Some(cx.spawn(async move |weak, cx| {
            let state = load.await;
            let _ = weak.update(cx, |this, cx| {
                this.set_state(state);
                if this.plan != plan {
                    // The user returned to the catalog while this read was in flight.
                    this.select_snapshot();
                }
                if let PlanLoadState::Ready(data) = &this.state
                    && let Some(selected) = this.selected
                    && !data.snapshot.as_ref().is_some_and(|snapshot| {
                        snapshot.nodes.iter().any(|node| node.number == selected)
                    })
                {
                    this.selected = None;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn select_node(&mut self, number: u64, cx: &mut Context<Self>) {
        if self.selected != Some(number) || self.create_stage.is_open() {
            self.selected = Some(number);
            self.create_stage = CreateStage::Closed;
            cx.notify();
        }
    }

    pub(super) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.selected.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub(crate) fn prepare_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.plan.take().is_some() || self.all_plans {
            self.select_snapshot();
        }
        self.all_plans = false;
        self.reset_navigation(window, cx);
    }

    fn reset_navigation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = None;
        self.create_stage = CreateStage::Closed;
        self.search.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
        });
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(crate) fn back_to_plans(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(&self.state, PlanLoadState::Ready(data) if self.showing_plans(data)) {
            return;
        }
        self.all_plans = true;
        self.plan = None;
        self.reset_navigation(window, cx);
    }

    fn showing_plans(&self, data: &PlanData) -> bool {
        self.all_plans || (self.plan.is_none() && data.session_link.is_none())
    }

    fn open_plan(&mut self, plan: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.plan = Some(plan);
        self.all_plans = false;
        self.reset_navigation(window, cx);
        self.select_snapshot();
        self.refresh(cx);
    }

    fn search_query(&self, cx: &gpui::App) -> String {
        self.search.read(cx).value().trim().to_lowercase()
    }

    fn node_rows(&self, data: &PlanData, cx: &Context<Self>) -> Rc<ListRows<PlanRow, String>> {
        let snapshot = data.snapshot.as_ref();
        let plan = snapshot.map(|snapshot| snapshot.plan.number);
        self.nodes
            .prepare((plan, self.search_query(cx)), |(_, query)| {
                let Some(snapshot) = snapshot else {
                    return Default::default();
                };
                let (rows, done) = plan_rows(snapshot, &data.graph, query);
                (
                    rows,
                    format!("{done} of {} completed", snapshot.nodes.len()),
                )
            })
    }

    pub(crate) fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.read(cx).focus_handle(cx).focus(window, cx);
    }

    pub(crate) fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let PlanLoadState::Ready(data) = &self.state else {
            return;
        };
        if self.showing_plans(data) {
            self.move_catalog_selection(delta, cx);
            return;
        }
        let rows = self.node_rows(data, cx);
        if let Some(row) = rows.adjacent(|row| Some(row.node.number) == self.selected, delta) {
            self.select_node(row.node.number, cx);
        }
    }

    pub(crate) fn dismiss_work_state(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.create_stage.is_open() {
            self.cancel_create(window, cx);
            return true;
        }
        if !self.search.read(cx).value().is_empty() {
            self.search.update(cx, |input, cx| {
                input.set_value(String::new(), window, cx);
            });
            return true;
        }
        if self.selected.take().is_some() {
            cx.notify();
            return true;
        }
        if self.catalog.selected.take().is_some() {
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn link_active_session(&mut self, walk: u64, cx: &mut Context<Self>) {
        if self.editing {
            return;
        }
        let Some((session_id, session_path)) = self.active_session.clone() else {
            return;
        };
        let store = self.store.clone();
        let project = self.project.clone();
        let edit = cx.background_spawn(async move {
            store?.with(|store| {
                store.with_connection(|connection| {
                    link_session(connection, project, walk, session_id, session_path)
                })
            })
        });
        self.editing = true;
        self.refresh = Some(cx.spawn(async move |weak, cx| {
            let (state, changed) = match edit.await {
                Ok(data) => (PlanLoadState::Ready(Box::new(data)), true),
                Err(error) => (PlanLoadState::Failed(error), false),
            };
            let _ = weak.update(cx, |this, cx| {
                this.editing = false;
                this.set_state(state);
                if changed {
                    this.refresh_sidebar_after_edit(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl WorkGraphBoardView {
    fn render_state(&self, layout: BoardLayoutMode, cx: &mut Context<Self>) -> gpui::AnyElement {
        let entity = cx.entity();
        let notice = match &self.state {
            PlanLoadState::Ready(data) => return self.render_ready(data, entity, layout, cx),
            PlanLoadState::Failed(error) => render_load_error(error, entity),
        };
        div()
            .p(theme().space.md)
            .pr(theme().size(56.0))
            .child(notice)
            .into_any_element()
    }

    fn render_ready(
        &self,
        data: &PlanData,
        entity: Entity<Self>,
        layout: BoardLayoutMode,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let has_plan = !self.showing_plans(data) && data.snapshot.is_some();
        if self.create_stage.is_open() {
            let can_submit = create_form_valid(
                has_plan,
                self.create_title.read(cx).value().as_ref(),
                self.create_detail.read(cx).value().as_ref(),
            );
            return render_create_form(
                &self.create_title,
                &self.create_detail,
                self.create_stage,
                can_submit,
                entity,
            )
            .into_any_element();
        }

        if self.showing_plans(data) {
            return self.render_catalog(data, layout, cx);
        }
        let rows = self.node_rows(data, cx);
        let progress = has_plan.then(|| rows.summary.clone());
        let plan_title = data
            .snapshot
            .as_ref()
            .map_or("Project plan", |snapshot| snapshot.plan.title.as_str());
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(render_board_header(
                plan_title,
                progress,
                has_plan,
                layout == BoardLayoutMode::Wide || self.selected.is_none(),
                &self.search,
                entity.clone(),
            ))
            .when_some(self.session_goal.as_ref(), |board, goal| {
                board.child(render_session_goal(goal, false))
            })
            .child(self.render_board_body(data, rows, has_plan, entity, layout))
            .into_any_element()
    }

    fn render_board_body(
        &self,
        data: &PlanData,
        rows: Rc<ListRows<PlanRow, String>>,
        has_plan: bool,
        entity: Entity<Self>,
        layout: BoardLayoutMode,
    ) -> impl IntoElement {
        let split = layout == BoardLayoutMode::Wide && has_plan && self.selected.is_some();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .when(split || self.selected.is_none(), |body| {
                body.child(if has_plan {
                    render_plan_list(rows, self.selected, entity.clone()).into_any_element()
                } else {
                    render_empty_plan(entity.clone()).into_any_element()
                })
            })
            .when(split || self.selected.is_some(), |body| {
                body.child(self.render_detail(entity, data, layout, false))
            })
    }
}

fn render_load_error(error: &str, entity: Entity<WorkGraphBoardView>) -> gpui::AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(theme().space.sm)
        .child(feedback(
            "workgraph-error",
            error.to_owned(),
            FeedbackTone::Error,
        ))
        .child(button(
            "workgraph-retry",
            "Try again",
            ButtonTone::Neutral,
            true,
            move |_, cx| entity.update(cx, |this, cx| this.refresh(cx)),
        ))
        .into_any_element()
}

fn render_board_header(
    plan_title: &str,
    progress: Option<String>,
    has_plan: bool,
    show_list: bool,
    search: &Entity<InputState>,
    entity: Entity<WorkGraphBoardView>,
) -> impl IntoElement {
    let refresh = entity.clone();
    let detail_refresh = entity.clone();
    let plans = entity.clone();
    div()
        .flex_none()
        .px(crate::app::ui::grid::dialog_inset())
        .pt(theme().space.md)
        .pb(theme().space.sm)
        .gap(theme().space.sm)
        .flex()
        .flex_col()
        .child(
            div()
                .h(theme().controls.icon_button)
                .pr(theme().controls.icon_button + theme().space.sm)
                .flex()
                .items_center()
                .gap(theme().space.sm)
                .when(has_plan, |title| {
                    title.child(icon_button(
                        "workgraph-all-plans-back",
                        AppIcon::ArrowLeft,
                        if show_list {
                            "Back to all plans"
                        } else {
                            "Back to plan"
                        },
                        ButtonTone::Quiet,
                        move |window, cx| {
                            plans.update(cx, |this, cx| {
                                if show_list {
                                    this.back_to_plans(window, cx);
                                } else {
                                    this.clear_selection(cx);
                                }
                            });
                        },
                    ))
                })
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_size(theme().type_scale.reading)
                        .font_weight(FontWeight::SEMIBOLD)
                        .app_tooltip(plan_title.to_owned())
                        .child(plan_title.to_owned()),
                )
                .when_some(progress, |title, progress| {
                    title.child(
                        div()
                            .debug_selector(|| "workgraph-progress".into())
                            .flex_none()
                            .text_size(theme().type_scale.caption)
                            .text_color(theme().colors.muted)
                            .child(progress),
                    )
                })
                .when(!show_list, |title| {
                    title.child(icon_button(
                        "workgraph-refresh",
                        AppIcon::ArrowsClockwise,
                        "Refresh plan",
                        ButtonTone::Quiet,
                        move |_, cx| {
                            detail_refresh.update(cx, |this, cx| this.refresh(cx));
                        },
                    ))
                }),
        )
        .when(show_list, |header| {
            header.child(
                div()
                    .flex()
                    .items_center()
                    .gap(theme().space.sm)
                    .child(
                        div().flex_1().min_w_0().child(
                            SearchField::new("workgraph-search", search)
                                .accessible_label("Search plans and tasks"),
                        ),
                    )
                    .child(icon_button(
                        "workgraph-refresh",
                        AppIcon::ArrowsClockwise,
                        "Refresh plan",
                        ButtonTone::Quiet,
                        move |_, cx| refresh.update(cx, |this, cx| this.refresh(cx)),
                    ))
                    .child(button(
                        "workgraph-create-open",
                        if has_plan { "Add node" } else { "New plan" },
                        ButtonTone::Neutral,
                        true,
                        move |window, cx| {
                            entity.update(cx, |this, cx| this.start_create(window, cx));
                        },
                    )),
            )
        })
}

fn render_empty_plan(entity: Entity<WorkGraphBoardView>) -> impl IntoElement {
    div()
        .id("workgraph-empty")
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(theme().space.sm)
        .child(button(
            "workgraph-empty-create",
            "New plan",
            ButtonTone::Accent,
            true,
            move |window, cx| {
                entity.update(cx, |this, cx| this.start_create(window, cx));
            },
        ))
}

impl Render for WorkGraphBoardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = board_layout(f32::from(window.viewport_size().width));
        div()
            .size_full()
            .track_focus(&self.focus)
            .key_context(WORKGRAPH_KEY_CONTEXT)
            .min_h_0()
            .rounded(crate::app::ui::primitives::surface_radius())
            .overflow_hidden()
            .bg(theme().colors.panel)
            .child(self.render_state(layout, cx))
    }
}

fn read_plan(
    store: &Result<crate::app::persistence::SharedStateStore, String>,
    project: &std::path::Path,
    session: Option<&str>,
    plan: Option<u64>,
) -> PlanLoadState {
    let store = match store {
        Ok(store) => store,
        Err(error) => return PlanLoadState::Failed(error.clone()),
    };
    match store.with(|store| {
        store.with_connection(|connection| {
            load_selected_plan(connection, project.to_path_buf(), session, plan)
        })
    }) {
        Ok(data) => PlanLoadState::Ready(Box::new(data)),
        Err(error) => PlanLoadState::Failed(error),
    }
}

#[cfg(test)]
#[path = "adapter_tests.rs"]
mod tests;
