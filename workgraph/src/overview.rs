use std::collections::HashMap;

use crate::ProjectGraph;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum WorkStatus {
    Active,
    Blocked,
    Ready,
    Done,
}

impl WorkStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Active => "In progress",
            Self::Blocked => "Blocked",
            Self::Ready => "Ready",
            Self::Done => "Done",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanOverview {
    pub number: u64,
    pub status: WorkStatus,
    pub total: usize,
    pub done: usize,
    pub blocked: usize,
    pub updated_at: i64,
}

pub struct TaskIndex {
    tasks: HashMap<u64, TaskOverview>,
}

impl TaskIndex {
    pub fn work_status(&self, task: u64) -> WorkStatus {
        self.tasks
            .get(&task)
            .map_or(WorkStatus::Ready, TaskOverview::status)
    }

    pub fn is_claimed(&self, task: u64) -> bool {
        self.tasks
            .get(&task)
            .is_some_and(|task| task.claimed_at.is_some())
    }
}

#[derive(Default)]
struct TaskOverview {
    completed_at: Option<i64>,
    claimed_at: Option<i64>,
    walking: bool,
    blocked: bool,
}

impl TaskOverview {
    fn status(&self) -> WorkStatus {
        if self.completed_at.is_some() {
            WorkStatus::Done
        } else if self.blocked {
            WorkStatus::Blocked
        } else if self.claimed_at.is_some() || self.walking {
            WorkStatus::Active
        } else {
            WorkStatus::Ready
        }
    }
}

impl ProjectGraph {
    /// For multiple lookups, reuse one [TaskIndex] from [Self::task_index].
    pub fn work_status(&self, task: u64) -> WorkStatus {
        self.task_index().work_status(task)
    }

    pub fn task_index(&self) -> TaskIndex {
        let mut tasks = HashMap::<_, TaskOverview>::with_capacity(self.nodes.len());
        // Match task_state: the latest legacy step is a fallback for an explicit completion.
        for step in &self.steps {
            let task = tasks.entry(step.node_number).or_default();
            task.completed_at = task.completed_at.max(Some(step.completed_at));
        }
        for state in &self.tasks {
            let task = tasks.entry(state.task).or_default();
            task.claimed_at = state.owner.as_ref().map(|owner| owner.claimed_at);
            if let Some(completion) = &state.completion {
                task.completed_at = Some(completion.completed_at);
            }
        }
        for walk in &self.walks {
            if walk.head_step.is_some()
                && let Some(number) = walk.current_node
            {
                tasks.entry(number).or_default().walking = true;
            }
        }
        for edge in &self.edges {
            if tasks
                .get(&edge.from)
                .is_none_or(|task| task.completed_at.is_none())
            {
                tasks.entry(edge.to).or_default().blocked = true;
            }
        }
        TaskIndex { tasks }
    }

    pub fn plan_overviews(&self) -> Vec<PlanOverview> {
        self.overview().0
    }

    /// Index tasks once for plan summaries and individual status lookups.
    pub fn overview(&self) -> (Vec<PlanOverview>, TaskIndex) {
        let index = self.task_index();
        let mut plans = self
            .plans
            .iter()
            .map(|plan| PlanOverview {
                number: plan.number,
                status: WorkStatus::Ready,
                total: 0,
                done: 0,
                blocked: 0,
                updated_at: plan.updated_at,
            })
            .collect::<Vec<_>>();
        let mut by_number = plans
            .iter_mut()
            .map(|row| (row.number, row))
            .collect::<HashMap<_, _>>();
        for node in &self.nodes {
            let Some(row) = by_number.get_mut(&node.plan_number) else {
                continue;
            };
            row.total += 1;
            row.updated_at = row.updated_at.max(node.updated_at);
            if let Some(task) = index.tasks.get(&node.number) {
                match task.status() {
                    WorkStatus::Done => row.done += 1,
                    WorkStatus::Blocked => row.blocked += 1,
                    WorkStatus::Active => row.status = WorkStatus::Active,
                    WorkStatus::Ready => {}
                }
                if let Some(time) = task.claimed_at.max(task.completed_at) {
                    row.updated_at = row.updated_at.max(time);
                }
            }
        }
        for walk in &self.walks {
            if let Some(row) = by_number.get_mut(&walk.plan_number) {
                row.updated_at = row.updated_at.max(walk.updated_at);
            }
        }
        for row in &mut plans {
            if row.total > 0 && row.done == row.total {
                row.status = WorkStatus::Done;
            } else if row.done > 0 && row.done + row.blocked < row.total {
                row.status = WorkStatus::Active;
            } else if row.blocked > 0 && row.done + row.blocked == row.total {
                row.status = WorkStatus::Blocked;
            }
        }
        (plans, index)
    }
}

#[cfg(test)]
#[path = "overview_tests.rs"]
mod tests;
