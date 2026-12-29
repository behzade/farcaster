use crate::app::ui::primitives::SelectionStyle as _;
mod detail;

use std::{
    cell::OnceCell,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    rc::Rc,
};

use gpui::{
    Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
};
use workgraph::{PlanOverview, TaskIndex, WorkStatus};

use super::{WorkGraphBoardView, render_board_header};
use crate::app::{
    ui::{
        primitives::{ButtonTone, ListRows, VirtualList, button},
        theme::theme,
    },
    views::workgraph::{contract::PlanData, layout::BoardLayoutMode},
};

#[derive(Default)]
pub(super) struct CatalogState {
    pub selected: Option<u64>,
    task: Option<u64>,
    filter: CatalogFilter,
    list: VirtualList<(CatalogFilter, String), CatalogRow, usize>,
    tasks: VirtualList<u64, detail::TaskRow>,
    data: OnceCell<Catalog>,
}

impl CatalogState {
    pub(super) fn invalidate(&mut self) {
        self.data.take();
        self.list.invalidate();
        self.tasks.invalidate();
    }

    fn index(&self, data: &PlanData) -> &Catalog {
        self.data.get_or_init(|| Catalog::new(data))
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
struct CatalogFilter {
    status: Option<WorkStatus>,
    recent: bool,
    hide_done: bool,
}

struct Catalog {
    plans: Vec<PlanOverview>,
    tasks: TaskIndex,
    counts: BTreeMap<WorkStatus, usize>,
    dependencies: HashMap<u64, SharedString>,
}

struct CatalogRow {
    summary: PlanOverview,
    title: String,
    dependency: Option<SharedString>,
}

impl Catalog {
    fn new(data: &PlanData) -> Self {
        let graph = &data.graph;
        let (plans, tasks) = graph.overview();
        let mut counts = BTreeMap::new();
        for row in &plans {
            *counts.entry(row.status).or_default() += 1;
        }
        let nodes = graph
            .nodes
            .iter()
            .map(|node| (node.number, node))
            .collect::<HashMap<_, _>>();
        let mut blockers = HashMap::<_, BTreeSet<_>>::new();
        for edge in &graph.edges {
            if tasks.work_status(edge.to) != WorkStatus::Done
                && tasks.work_status(edge.from) != WorkStatus::Done
                && let (Some(from), Some(to)) = (nodes.get(&edge.from), nodes.get(&edge.to))
            {
                blockers
                    .entry(to.plan_number)
                    .or_default()
                    .insert(format!("#{} {}", from.number, from.title));
            }
        }
        let dependencies = blockers
            .into_iter()
            .map(|(plan, items)| {
                let labels = items.into_iter().collect::<Vec<_>>().join(", ");
                (plan, format!("Waiting on {labels}").into())
            })
            .collect();
        Self {
            plans,
            tasks,
            counts,
            dependencies,
        }
    }

    fn rows(
        &self,
        data: &PlanData,
        filter: CatalogFilter,
        query: &str,
    ) -> (Vec<CatalogRow>, usize) {
        let mut matching_tasks = HashSet::new();
        if !query.is_empty() {
            for node in &data.graph.nodes {
                if format!("{} {}", node.title, node.acceptance)
                    .to_lowercase()
                    .contains(query)
                {
                    matching_tasks.insert(node.plan_number);
                }
            }
        }
        let mut matched = 0;
        let mut visible = Vec::new();
        for (plan, summary) in data.graph.plans.iter().zip(&self.plans) {
            if filter.status.is_some_and(|status| status != summary.status) {
                continue;
            }
            if !query.is_empty()
                && !matching_tasks.contains(&plan.number)
                && !format!("#{} {} {}", plan.number, plan.title, plan.project)
                    .to_lowercase()
                    .contains(query)
            {
                continue;
            }
            matched += 1;
            if filter.hide_done && filter.status.is_none() && summary.status == WorkStatus::Done {
                continue;
            }
            visible.push(CatalogRow {
                title: plan.title.clone(),
                dependency: self.dependencies.get(&plan.number).cloned(),
                summary: summary.clone(),
            });
        }
        visible.sort_unstable_by_key(|row| {
            (
                (!filter.recent).then_some(row.summary.status),
                Reverse(row.summary.updated_at),
                Reverse(row.summary.number),
            )
        });
        (visible, matched)
    }
}

fn status_label(status: WorkStatus) -> Div {
    div()
        .text_size(theme().type_scale.caption)
        .font_weight(FontWeight::MEDIUM)
        .text_color(match status {
            WorkStatus::Done => theme().colors.success,
            WorkStatus::Active => theme().colors.warning,
            WorkStatus::Blocked => theme().colors.error,
            WorkStatus::Ready => theme().colors.muted,
        })
        .child(if status == WorkStatus::Done {
            "✓ Done"
        } else {
            status.label()
        })
}

fn caption(text: impl Into<gpui::SharedString>) -> Div {
    div()
        .text_size(theme().type_scale.caption)
        .text_color(theme().colors.subtle)
        .child(text.into())
}

fn date_label(timestamp: i64) -> String {
    time::OffsetDateTime::from_unix_timestamp(timestamp.div_euclid(1000))
        .map(|date| {
            format!(
                "{}-{:02}-{:02}",
                date.year(),
                u8::from(date.month()),
                date.day()
            )
        })
        .unwrap_or_else(|_| "—".into())
}

impl WorkGraphBoardView {
    fn catalog_rows(&self, data: &PlanData, cx: &gpui::App) -> Rc<ListRows<CatalogRow, usize>> {
        let query = self.search_query(cx);
        self.catalog
            .list
            .prepare((self.catalog.filter, query), |(filter, query)| {
                self.catalog.index(data).rows(data, *filter, query)
            })
    }

    pub(super) fn move_catalog_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let super::PlanLoadState::Ready(data) = &self.state else {
            return;
        };
        let rows = self.catalog_rows(data, cx);
        if let Some(row) = rows.adjacent(
            |row| Some(row.summary.number) == self.catalog.selected,
            delta,
        ) {
            self.catalog.selected = Some(row.summary.number);
            self.catalog.task = None;
            cx.notify();
        }
    }

    pub(super) fn render_catalog(
        &self,
        data: &PlanData,
        layout: BoardLayoutMode,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let entity = cx.entity();
        let rows = self.catalog_rows(data, cx);
        let counts = &self.catalog.index(data).counts;
        let selected = self
            .catalog
            .selected
            .and_then(|number| rows.items.iter().find(|row| row.summary.number == number));
        let narrow_detail = layout == BoardLayoutMode::Narrow && selected.is_some();
        let sort = entity.clone();
        let collapse = entity.clone();
        let project = crate::app::views::project_label(self.app.upgrade(), &self.project, cx);
        let filters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme().size(2.0))
            .p(theme().size(2.0))
            .rounded(theme().size(6.0))
            .bg(theme().colors.canvas)
            .children(
                [
                    (None, "All"),
                    (Some(WorkStatus::Active), "Active"),
                    (Some(WorkStatus::Blocked), "Blocked"),
                    (Some(WorkStatus::Ready), "Ready"),
                    (Some(WorkStatus::Done), "Done"),
                ]
                .into_iter()
                .map(|(filter, label)| {
                    let count = filter.map_or(data.graph.plans.len(), |status| {
                        counts.get(&status).copied().unwrap_or_default()
                    });
                    let entity = entity.clone();
                    let selected = self.catalog.filter.status == filter;
                    button(
                        format!("plan-filter-{label}"),
                        format!("{label} {count}"),
                        if selected {
                            ButtonTone::Neutral
                        } else {
                            ButtonTone::Quiet
                        },
                        true,
                        move |_, cx| {
                            entity.update(cx, |this, cx| {
                                this.catalog.filter.status = filter;
                                this.catalog.selected = None;
                                this.catalog.task = None;
                                cx.notify();
                            })
                        },
                    )
                    .when(!selected, |btn| btn.text_color(theme().colors.muted))
                }),
            );
        let toolbar = div()
            .flex_none()
            .px(theme().space.md)
            .py(theme().space.sm)
            .flex()
            .flex_wrap()
            .items_center()
            .gap(theme().space.sm)
            .child(filters)
            .child(div().flex_1())
            .when(
                self.catalog.filter.status.is_none() && counts.contains_key(&WorkStatus::Done),
                |toolbar| {
                    toolbar.child(button(
                        "plans-toggle-done",
                        if self.catalog.filter.hide_done {
                            "Show completed"
                        } else {
                            "Hide completed"
                        },
                        ButtonTone::Neutral,
                        true,
                        move |_, cx| {
                            collapse.update(cx, |this, cx| {
                                this.catalog.filter.hide_done = !this.catalog.filter.hide_done;
                                if this.catalog.filter.hide_done {
                                    this.catalog.selected = None;
                                }
                                cx.notify();
                            })
                        },
                    ))
                },
            )
            .child(button(
                "plans-sort",
                if self.catalog.filter.recent {
                    "Sort: Recent"
                } else {
                    "Sort: Status"
                },
                ButtonTone::Neutral,
                true,
                move |_, cx| {
                    sort.update(cx, |this, cx| {
                        this.catalog.filter.recent = !this.catalog.filter.recent;
                        cx.notify();
                    })
                },
            ));
        let owner = entity.clone();
        let selection = self.catalog.selected;
        let list = div()
            .id("workgraph-all-plans")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .px(theme().space.md)
            .pb(theme().space.md)
            .gap(theme().space.xs)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(theme().space.sm)
                    .px(theme().space.sm)
                    .py(theme().space.xs)
                    .child(caption("Plan / dependencies").flex_1())
                    .child(caption("Status / progress").w(theme().size(120.0))),
            )
            .when(rows.summary == 0 && !data.plans.is_empty(), |list| {
                list.child(caption("No matching plans").py(theme().space.md))
            })
            .child(
                rows.render(move |item| Self::render_catalog_row(item, selection, owner.clone()))
                    .flex_1(),
            );
        div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(render_board_header(
                "All plans",
                None,
                false,
                true,
                &self.search,
                entity.clone(),
            ))
            .child(toolbar)
            .child(
                div()
                    .px(theme().space.md)
                    .pb(theme().space.sm)
                    .child(caption(format!("{project} · {} plans", rows.summary))),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .when(!narrow_detail, |body| body.child(list))
                    .when_some(selected, |body, row| {
                        body.child(self.render_catalog_detail(data, row, layout, entity.clone()))
                    }),
            )
            .into_any_element()
    }

    fn render_catalog_row(
        plan: &CatalogRow,
        selected: Option<u64>,
        entity: Entity<Self>,
    ) -> gpui::Stateful<Div> {
        let row = &plan.summary;
        let number = row.number;
        div()
            .id(format!("workgraph-plan-{number}"))
            .debug_selector(move || format!("workgraph-plan-{number}"))
            .role(gpui::Role::Button)
            .aria_label(format!("Inspect plan {}", plan.title))
            .flex_none()
            .cursor_pointer()
            .on_mouse_down(
                gpui::MouseButton::Left,
                crate::app::ui::primitives::preserve_pointer_focus,
            )
            .on_click(move |_, _, cx| {
                entity.update(cx, |this, cx| {
                    this.catalog.selected = Some(number);
                    this.catalog.task = None;
                    cx.notify();
                })
            })
            .aria_selected(selected == Some(number))
            .rounded(theme().size(6.0))
            .bg(theme().colors.panel)
            .selection_style(selected == Some(number))
            .hover(|style| style.bg(theme().colors.highlight))
            .px(theme().space.sm)
            .py(theme().space.sm)
            .flex()
            .items_start()
            .gap(theme().space.sm)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme().size(3.0))
                    .child(
                        div()
                            .text_size(theme().type_scale.body_small)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(plan.title.clone()),
                    )
                    .when_some(plan.dependency.clone(), |row, text| {
                        row.child(caption(text).line_clamp(2))
                    })
                    .child(caption(format!(
                        "#{} · Updated {}",
                        number,
                        date_label(row.updated_at)
                    ))),
            )
            .child(
                div()
                    .w(theme().size(120.0))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(theme().size(3.0))
                    .child(status_label(row.status))
                    .child(caption(format!("{} / {} done", row.done, row.total))),
            )
    }
}

#[cfg(test)]
#[path = "catalog_tests.rs"]
mod tests;
