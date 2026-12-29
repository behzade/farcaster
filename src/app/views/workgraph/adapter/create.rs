use gpui::{AppContext as _, Context, Focusable as _, Window};

use super::WorkGraphBoardView;
use crate::app::views::workgraph::{contract::PlanLoadState, core::create_form_valid};
use workgraph::{add_node, create_plan};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::app::views::workgraph) enum CreateStage {
    Closed,
    Node,
    Plan,
}

impl CreateStage {
    pub(in crate::app::views::workgraph) const fn is_open(self) -> bool {
        !matches!(self, Self::Closed)
    }
}

impl WorkGraphBoardView {
    pub(crate) fn start_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.create_stage.is_open() {
            return;
        }
        self.create_title
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.create_detail
            .update(cx, |input, cx| input.set_value(String::new(), window, cx));
        self.create_stage = if matches!(&self.state, PlanLoadState::Ready(data) if !self.showing_plans(data) && data.snapshot.is_some())
        {
            CreateStage::Node
        } else {
            CreateStage::Plan
        };
        let focus = match self.create_stage {
            CreateStage::Node => self.create_title.read(cx).focus_handle(cx),
            CreateStage::Plan => self.create_detail.read(cx).focus_handle(cx),
            CreateStage::Closed => unreachable!("create stage just opened"),
        };
        cx.defer_in(window, move |_, window, cx| focus.focus(window, cx));
        cx.notify();
    }

    pub(in crate::app::views::workgraph) fn cancel_create(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.create_stage.is_open() {
            self.create_stage = CreateStage::Closed;
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(in crate::app::views::workgraph) fn submit_create_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing {
            return;
        }
        let title = self.create_title.read(cx).value().trim().to_owned();
        let detail = self.create_detail.read(cx).value().trim().to_owned();
        let has_plan = matches!(&self.state, PlanLoadState::Ready(data) if !self.showing_plans(data) && data.snapshot.is_some());
        if !create_form_valid(has_plan, &title, &detail) {
            return;
        }
        self.create_title.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
        });
        self.create_detail.update(cx, |input, cx| {
            input.set_value(String::new(), window, cx);
        });
        self.focus.focus(window, cx);
        self.submit_create(title, detail, cx);
    }

    fn submit_create(&mut self, title: String, detail: String, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let project = self.project.clone();
        let session_id = self.active_session.as_ref().map(|(id, _)| id.clone());
        let operation = match &self.state {
            PlanLoadState::Ready(data) => data
                .snapshot
                .as_ref()
                .filter(|_| !self.showing_plans(data))
                .map(|snapshot| {
                    let plan = snapshot.plan.number;
                    let after = self
                        .selected
                        .or_else(|| snapshot.walk.as_ref().and_then(|walk| walk.current_node));
                    let files = detail
                        .lines()
                        .map(str::trim)
                        .filter(|line| !line.is_empty())
                        .map(str::to_owned)
                        .collect::<Vec<_>>();
                    (plan, after, files)
                }),
            PlanLoadState::Failed(_) => return,
        };
        let edit = cx.background_spawn(async move {
            store?.with(|store| {
                store.with_connection(|connection| {
                    if let Some((plan, after, files)) = operation {
                        add_node(connection, project, plan, title, files, after, session_id)
                    } else {
                        create_plan(connection, project, title, detail)
                    }
                })
            })
        });
        self.editing = true;
        self.refresh = Some(cx.spawn(async move |weak, cx| {
            let result = edit.await;
            let _ = weak.update(cx, |this, cx| {
                this.editing = false;
                this.create_stage = CreateStage::Closed;
                match result {
                    Ok((data, number)) => {
                        this.plan = data.snapshot.as_ref().map(|snapshot| snapshot.plan.number);
                        this.all_plans = false;
                        this.set_state(PlanLoadState::Ready(Box::new(data)));
                        this.selected = Some(number);
                        this.refresh_sidebar_after_edit(cx);
                    }
                    Err(error) => this.set_state(PlanLoadState::Failed(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
