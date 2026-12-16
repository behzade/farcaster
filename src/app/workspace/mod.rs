use std::time::Duration;

use super::*;

mod app_state;
pub(in crate::app) use app_state::{
    EditorState, SettingsState, SettingsTab, TerminalState, WorkspaceState,
};

mod covered_refresh;

const NATIVE_PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(100);

pub(in crate::app) mod code_tasks;
pub(in crate::app) mod editor;
mod external_editor;
pub(in crate::app) mod files;
pub(in crate::app) mod font_settings;
mod harness_profiles;
pub(in crate::app) mod harness_sign_in;
mod html_preview;
pub(in crate::app) mod neovim;
mod neovim_adapter;
mod regions;
pub(in crate::app) mod review;
pub(in crate::app) mod runtime_picker;
pub(in crate::app) mod send_to_chat;
mod surfaces;
mod terminal;
pub(in crate::app) mod terminal_editor;
pub(in crate::app) mod theme_settings;
pub(in crate::app) mod voice;
mod vscode;
mod zed;
pub(in crate::app) use terminal::Terminal;
pub(in crate::app) mod worker_tasks;

pub(crate) use surfaces::{CycleWorkspaceBackward, CycleWorkspaceForward};

impl FarcasterApp {
    fn monitor_native_process(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        mut should_continue: impl FnMut(&mut Self, &mut Window, &mut Context<Self>) -> bool + 'static,
    ) {
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(NATIVE_PROCESS_POLL_INTERVAL)
                    .await;
                let keep_polling = weak
                    .update_in(cx, |this, window, cx| should_continue(this, window, cx))
                    .unwrap_or(false);
                if !keep_polling {
                    break;
                }
            }
        })
        .detach();
    }
}
