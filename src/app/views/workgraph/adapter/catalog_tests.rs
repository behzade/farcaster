use super::*;
use crate::app::views::workgraph::contract::PlanLoadState;
use gpui::{VisualTestContext, point, px, size};
use workgraph::{Edge, Node, Plan, ProjectGraph};

// One large plan and 999 single-task plans.
fn project() -> PlanData {
    let plans = (1..=1000)
        .map(|number| Plan {
            project: "/project".into(),
            number,
            title: format!("Plan {number}"),
            root_node: number,
            version: 1,
            created_at: 0,
            updated_at: number as i64,
        })
        .collect::<Vec<_>>();
    let nodes = (1..=1999)
        .map(|number| Node {
            plan_number: if number <= 1000 { number } else { 1 },
            number,
            title: format!("Task {number}"),
            acceptance: format!("Verify result {number}"),
            files: Vec::new(),
            completion: Default::default(),
            version: 1,
            created_at: 0,
            updated_at: 0,
        })
        .collect();
    let mut data = PlanData {
        graph: ProjectGraph {
            plans: plans.clone(),
            nodes,
            ..Default::default()
        },
        plans,
        ..Default::default()
    };
    data.select_plan(None, None).unwrap();
    data
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn scroll(cx: &mut VisualTestContext, position: gpui::Point<gpui::Pixels>, delta: f32) {
    cx.simulate_event(gpui::ScrollEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(delta))),
        source: gpui::ScrollSource::Pointer,
        ..Default::default()
    });
    draw(cx);
}

#[gpui::test]
fn large_project_scrolls_and_selects_across_all_three_lists(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::large_project_scrolls_and_selects_across_all_three_lists"
        ),
        cx,
        |cx, app, _, _| {
            cx.simulate_resize(size(px(1240.), px(820.)));
            let board = cx.update(|window, cx| {
                app.update(cx, |app, cx| app.open_workgraph_surface(window, cx));
                app.read(cx).views.workgraph.clone()
            });
            cx.run_until_parked();
            let load = |cx: &mut VisualTestContext, data| {
                cx.update(|_, cx| {
                    board.update(cx, |view, cx| {
                        view.set_state(PlanLoadState::Ready(Box::new(data)));
                        view.all_plans = true;
                        cx.notify();
                    })
                });
                draw(cx);
            };
            load(cx, project());
            let first = cx.debug_bounds("workgraph-plan-1000").unwrap();
            assert!(cx.debug_bounds("workgraph-plan-1").is_none());
            scroll(cx, first.center(), -100_000.);
            let last = cx.debug_bounds("workgraph-plan-1").unwrap();
            cx.simulate_click(last.center(), Default::default());
            draw(cx);
            assert_eq!(cx.update(|_, cx| board.read(cx).catalog.selected), Some(1));

            let first = cx.debug_bounds("catalog-task-1").unwrap();
            assert!(cx.debug_bounds("catalog-task-1999").is_none());
            scroll(cx, first.center(), -28.);
            let moved = cx.debug_bounds("catalog-task-1").unwrap();
            assert_eq!(
                first.top() - moved.top(),
                px(28.),
                "only the inner list should scroll"
            );
            scroll(cx, first.center(), -100_000.);
            assert!(cx.debug_bounds("catalog-task-1999").is_some());
            cx.update(|window, cx| {
                board.update(cx, |view, cx| {
                    view.open_plan(1, window, cx);
                    view.refresh = None;
                })
            });
            draw(cx);
            let first = cx.debug_bounds("workgraph-node-1").unwrap();
            assert!(cx.debug_bounds("workgraph-node-1999").is_none());
            scroll(cx, first.center(), -100_000.);
            assert!(cx.debug_bounds("workgraph-node-1999").is_some());
            cx.update(|_, cx| board.update(cx, |view, cx| view.move_selection(1, cx)));
            draw(cx);
            assert!(cx.debug_bounds("workgraph-node-1").is_some());
            assert_eq!(cx.update(|_, cx| board.read(cx).selected), Some(1));

            cx.update(|window, cx| board.update(cx, |view, cx| view.back_to_plans(window, cx)));
            cx.update(|_, cx| board.update(cx, |view, cx| view.move_selection(1, cx)));
            draw(cx);
            assert!(cx.debug_bounds("workgraph-plan-1000").is_some());
            cx.update(|window, cx| {
                board.update(cx, |view, cx| {
                    view.search.update(cx, |input, cx| {
                        input.set_value("  VERIFY result 754  ", window, cx)
                    });
                    view.move_selection(1, cx);
                })
            });
            draw(cx);
            assert_eq!(
                cx.update(|_, cx| board.read(cx).catalog.selected),
                Some(754)
            );
            assert!(cx.debug_bounds("workgraph-plan-754").is_some());
            let mut update = project();
            update.graph.nodes[753].acceptance.clear();
            load(cx, update);
            assert!(cx.debug_bounds("workgraph-plan-754").is_none());
        },
    );
}

#[test]
fn filters_keep_counts_and_cross_plan_blockers() {
    let mut data = project();
    data.graph.edges.push(Edge {
        plan_number: 1,
        from: 1,
        to: 2,
    });
    let catalog = Catalog::new(&data);
    let mut filter = CatalogFilter::default();
    let (rows, _) = catalog.rows(&data, filter, "");
    assert_eq!(catalog.counts[&WorkStatus::Ready], 999);
    assert_eq!(rows[0].summary.number, 2);
    assert_eq!(rows[0].dependency.as_deref(), Some("Waiting on #1 Task 1"));
    filter.recent = true;
    assert_eq!(catalog.rows(&data, filter, "").0[0].summary.number, 1000);
    filter.status = Some(WorkStatus::Blocked);
    assert_eq!(catalog.rows(&data, filter, "").0.len(), 1);
}
