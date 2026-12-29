use crate::app::ui::primitives::SelectionStyle as _;
use gpui::{
    Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use workgraph::{ProjectGraph, TaskIndex, WorkStatus};

use super::{WorkGraphBoardView, caption, status_label};
use crate::app::views::workgraph::components::{detail_action, detail_section};
use crate::app::{
    ui::{
        assets::AppIcon,
        primitives::{ButtonTone, button, icon_button},
        theme::theme,
    },
    views::workgraph::{
        contract::PlanData,
        layout::{BoardLayoutMode, DETAIL_WIDTH},
    },
};

pub(super) struct TaskRow {
    number: u64,
    title: String,
    status: WorkStatus,
}

impl WorkGraphBoardView {
    pub(super) fn render_catalog_detail(
        &self,
        data: &PlanData,
        plan: &super::CatalogRow,
        layout: BoardLayoutMode,
        entity: Entity<Self>,
    ) -> impl IntoElement {
        let graph = &data.graph;
        let row = &plan.summary;
        let number = row.number;
        let index = &self.catalog.index(data).tasks;
        let tasks = self.catalog.tasks.prepare(number, |_| {
            let items = graph
                .nodes
                .iter()
                .filter(|node| node.plan_number == number)
                .map(|node| TaskRow {
                    number: node.number,
                    title: node.title.clone(),
                    status: index.work_status(node.number),
                })
                .collect();
            (items, ())
        });
        let open = entity.clone();
        let back = entity.clone();
        let task = self
            .catalog
            .task
            .and_then(|task| {
                graph
                    .nodes
                    .iter()
                    .find(|node| node.number == task && node.plan_number == number)
            })
            .or_else(|| graph.nodes.iter().find(|node| node.plan_number == number));
        let selected = task.map(|task| task.number);
        let owner = entity.clone();
        let narrow = layout == BoardLayoutMode::Narrow;
        div()
            .id("plan-overview-detail")
            .w(px(DETAIL_WIDTH))
            .flex_none()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .when(narrow, |detail| detail.w_full())
            .bg(theme().colors.canvas)
            .rounded_br(crate::app::ui::primitives::surface_radius())
            .when(narrow, |detail| {
                detail.rounded_bl(crate::app::ui::primitives::surface_radius())
            })
            .p(theme().size(24.0))
            .flex()
            .flex_col()
            .gap(theme().size(20.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme().space.sm)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_start()
                            .justify_between()
                            .gap(theme().space.sm)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(theme().type_scale.reading)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(plan.title.clone()),
                            )
                            .child(icon_button(
                                "catalog-detail-back",
                                if narrow {
                                    AppIcon::ArrowLeft
                                } else {
                                    AppIcon::X
                                },
                                "Close details",
                                ButtonTone::Quiet,
                                move |_, cx| {
                                    back.update(cx, |this, cx| {
                                        this.catalog.selected = None;
                                        this.catalog.task = None;
                                        cx.notify();
                                    })
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(theme().space.sm)
                            .child(status_label(row.status))
                            .child(caption(format!(
                                "{} of {} tasks done · {} blocked",
                                row.done, row.total, row.blocked
                            ))),
                    )
                    .child(div().pt(theme().space.xs).child(detail_action(button(
                        "catalog-open-plan",
                        "Open plan",
                        ButtonTone::Neutral,
                        true,
                        move |window, cx| {
                            open.update(cx, |this, cx| this.open_plan(number, window, cx))
                        },
                    )))),
            )
            .child(
                detail_section("Tasks").flex_none().child(
                    tasks
                        .render(move |task| task_row(task, selected, owner.clone()))
                        .h(theme()
                            .size(240.)
                            .min(theme().size(72.) * tasks.items.len()))
                        .id("catalog-detail-tasks"),
                ),
            )
            .when_some(task, |detail, task| {
                let state = graph.task_state(task.number);
                detail
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(task.title.clone()),
                    )
                    .when(!task.acceptance.is_empty(), |detail| {
                        detail.child(
                            detail_section("Acceptance").child(
                                div()
                                    .text_size(theme().type_scale.body_small)
                                    .child(task.acceptance.clone()),
                            ),
                        )
                    })
                    .when_some(
                        state.as_ref().and_then(|state| state.completion.as_ref()),
                        |detail, completion| {
                            detail.child(
                                detail_section("Outcome")
                                    .child(
                                        div()
                                            .text_size(theme().type_scale.body_small)
                                            .child(completion.outcome.note.clone()),
                                    )
                                    .child(caption(completion.outcome.evidence.reference.clone())),
                            )
                        },
                    )
                    .when_some(
                        state.as_ref().and_then(|state| state.owner.as_ref()),
                        |detail, owner| {
                            detail.child(caption(format!("Owner: {}", owner.session_id)))
                        },
                    )
                    .when(
                        graph.edges.iter().any(|edge| edge.to == task.number),
                        |detail| {
                            detail.child(detail_section("Depends on").child(render_relations(
                                graph,
                                index,
                                task.number,
                                true,
                                entity.clone(),
                            )))
                        },
                    )
                    .when(
                        graph.edges.iter().any(|edge| edge.from == task.number),
                        |detail| {
                            detail.child(
                                detail_section(
                                    if index.work_status(task.number) == WorkStatus::Done {
                                        "Enables"
                                    } else {
                                        "Next tasks"
                                    },
                                )
                                .child(render_relations(
                                    graph,
                                    index,
                                    task.number,
                                    false,
                                    entity.clone(),
                                )),
                            )
                        },
                    )
            })
            .when(
                graph
                    .sessions
                    .iter()
                    .any(|session| session.plan_number == number),
                |detail| {
                    detail.child(
                        detail_section("Linked sessions").children(
                            graph
                                .sessions
                                .iter()
                                .filter(|session| session.plan_number == number)
                                .map(|session| caption(session.session_id.clone())),
                        ),
                    )
                },
            )
    }
}

fn task_row(
    node: &TaskRow,
    selected: Option<u64>,
    entity: Entity<WorkGraphBoardView>,
) -> gpui::Stateful<Div> {
    let task = node.number;
    let is_selected = selected == Some(task);
    div()
        .id(format!("catalog-task-{task}"))
        .debug_selector(move || format!("catalog-task-{task}"))
        .role(gpui::Role::Button)
        .aria_label(format!("Inspect task {}", node.title))
        .flex_none()
        .cursor_pointer()
        .aria_selected(is_selected)
        .rounded(theme().size(6.0))
        .p(theme().space.sm)
        .bg(theme().colors.panel)
        .selection_style(is_selected)
        .hover(|style| style.bg(theme().colors.highlight))
        .on_click(move |_, _, cx| {
            entity.update(cx, |this, cx| {
                this.catalog.task = Some(task);
                cx.notify();
            })
        })
        .flex()
        .flex_col()
        .gap(theme().size(3.0))
        .child(
            div()
                .text_size(theme().type_scale.body_small)
                .child(format!("#{task} {}", node.title)),
        )
        .child(status_label(node.status))
}

fn render_relations(
    graph: &ProjectGraph,
    index: &TaskIndex,
    task: u64,
    incoming: bool,
    entity: Entity<WorkGraphBoardView>,
) -> Div {
    let nodes = graph
        .edges
        .iter()
        .filter_map(|edge| {
            let number = if incoming && edge.to == task {
                edge.from
            } else if !incoming && edge.from == task {
                edge.to
            } else {
                return None;
            };
            graph.nodes.iter().find(|node| node.number == number)
        })
        .collect::<Vec<_>>();
    div()
        .flex()
        .flex_col()
        .gap(theme().space.xs)
        .children(nodes.into_iter().map(|node| {
            let entity = entity.clone();
            let number = node.number;
            let plan = node.plan_number;
            button(
                format!("catalog-relation-{incoming}-{number}"),
                format!(
                    "#{} {} · {}",
                    number,
                    node.title,
                    index.work_status(number).label()
                ),
                ButtonTone::Neutral,
                true,
                move |window, cx| {
                    entity.update(cx, |this, cx| {
                        this.catalog.filter.status = None;
                        this.catalog.filter.hide_done = false;
                        this.catalog.selected = Some(plan);
                        this.catalog.task = Some(number);
                        this.search
                            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
                        cx.notify();
                    })
                },
            )
            .justify_start()
        }))
}
