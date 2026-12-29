mod accounts;
mod app_state;
mod attachments;
mod composer;
pub(in crate::app) mod dialogs;
pub(in crate::app) mod native_overlay;
pub(in crate::app) mod notice_window;
mod notifications;
pub(crate) mod overlay_state;
mod regions;
mod root;
pub(in crate::app) mod run_panel;
mod session_rail;
pub(crate) mod transcript;
pub(super) mod usage;
pub(super) mod workgraph;
mod workspace;

pub(in crate::app) use app_state::{AppOverlays, AppViews};
pub(super) use regions::{
    ComposerView, InactiveSessionRailView, RunPanelView, SessionRailView, SessionReveal,
    TranscriptView, WorkGraphDetailView,
};
pub(in crate::app) use session_rail::{
    GroupTarget, SendAdvance, SessionRailKind, SessionStatusFilter,
};

use super::FarcasterApp;

fn project_label(
    app: Option<gpui::Entity<FarcasterApp>>,
    path: &std::path::Path,
    cx: &gpui::App,
) -> String {
    app.map_or_else(
        || crate::app::project::directory_label(path),
        |app| app.read(cx).project.label(path),
    )
}

pub(crate) const OVERLAY_KEY_CONTEXT: &str = "FarcasterOverlay";

pub(in crate::app) use regions::{DisplayQuery, DisplayRead};
