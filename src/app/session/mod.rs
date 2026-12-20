use super::*;

mod app_state;
pub(in crate::app) use app_state::{ActivityState, SessionState};

pub(in crate::app) mod activity;
pub(super) mod archive;
pub(super) mod deletion;
pub(in crate::app) mod draft_store;
pub(in crate::app) mod drafts;
mod expiries;
pub(in crate::app) mod import;
pub(in crate::app) mod lifecycle;
#[cfg(test)]
mod local_display_tests;
mod ordering;
mod remembered;
pub(in crate::app) mod remembered_transcript;
pub(in crate::app) mod state_writer;
pub(in crate::app) mod status;
pub(in crate::app) mod store_migration;
#[cfg(test)]
#[path = "switch_perf_tests.rs"]
mod switch_perf_tests;
mod titles;

pub(in crate::app) const REFRESHING_SESSION_DETAILS: &str = "Refreshing session details…";
