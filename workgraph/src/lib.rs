mod adapter;
mod application;
mod contract;
mod core;
mod overview;
mod project_store;
mod session_identity;
mod session_index;

pub use overview::{PlanOverview, TaskIndex, WorkStatus};
pub use session_identity::{delete_session_keys, merge_session_key, remap_session_keys};
pub use session_index::unreadable_projects;

pub use adapter::{SqliteAdapter, SqliteTransaction};
pub use application::{add_node, create_plan, link_session, load_plan, load_selected_plan};
pub use contract::{
    CompletionRequirement, Edge, EditAction, EditRequest, EditResult, Evidence, EvidenceKind,
    IdempotencyReceipt, Node, NodeDraft, Outcome, Plan, PlanSnapshot, ProjectGraph,
    ProjectSelection, SearchRequest, SearchResult, SessionLink, StoredProject, TaskCompletion,
    TaskOwner, TaskState, Walk, WalkStep,
};
pub use core::{
    Persistence, PersistenceError, TransactionMode, WorkGraph, WorkGraphError, WorkGraphTransaction,
};

#[cfg(test)]
mod adapter_tests;
#[cfg(test)]
mod application_tests;
#[cfg(test)]
mod core_tests;
