pub(in crate::app) mod locations;
use super::*;

mod app_state;
pub(in crate::app) use app_state::ProjectState;
mod labels;
pub(in crate::app) use labels::{directory_label, distinct_labels};

mod catalog;
pub(in crate::app) use catalog::{CatalogProject, ProjectMachineCheckouts, checkout_catalog};
pub(in crate::app) mod git_status;
mod management;
mod panel;
pub(in crate::app) use panel::ProjectPanel;
pub(crate) mod registry;
pub(in crate::app) mod repository;
pub(in crate::app) mod trust;
