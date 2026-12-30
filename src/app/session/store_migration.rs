use gpui::{Context, FocusHandle, Window};

use super::FarcasterApp;
use crate::{
    agents::{self, AgentLaunchConfig, SessionStoreMigrationPreview, SessionStoreMigrationReport},
    runtime::RuntimeCommand,
};

pub(in crate::app) enum SessionStoreMigrationPhase {
    Preview,
    Copying,
    Completed(SessionStoreMigrationReport),
    Failed(String),
}

pub(in crate::app) struct SessionStoreMigrationDialog {
    pub(in crate::app) focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    pub(in crate::app) preview: SessionStoreMigrationPreview,
    pub(in crate::app) phase: SessionStoreMigrationPhase,
    pub(in crate::app) error: Option<String>,
}

impl SessionStoreMigrationDialog {
    pub(in crate::app) fn is_copying(&self) -> bool {
        matches!(self.phase, SessionStoreMigrationPhase::Copying)
    }
}

impl FarcasterApp {
    pub(in crate::app) fn check_session_store_migrations(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config = self.store_migration_launch_config();
        let handle = window.window_handle();
        let task = cx.spawn(async move |weak, cx| {
            let previews = cx
                .background_executor()
                .spawn(async move { agents::pending_session_store_migrations(&config) })
                .await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.apply_discovered_store_migrations(previews, window, cx);
                });
            });
        });
        self.sessions.store_migration_task = Some(task);
    }

    pub(in crate::app) fn apply_discovered_store_migrations(
        &mut self,
        previews: Vec<SessionStoreMigrationPreview>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sessions.available_store_migrations = previews;
        let next = self
            .sessions
            .available_store_migrations
            .iter()
            .find(|preview| {
                preview.copyable_sessions > 0
                    && !self
                        .sessions
                        .dismissed_store_migrations
                        .contains(preview.migration_id)
            })
            .cloned();
        if let Some(preview) = next
            && !self.native_workspace_modal_active()
        {
            self.open_session_store_migration(preview, window, cx);
        } else {
            cx.notify();
        }
    }

    pub(in crate::app) fn open_session_store_migration(
        &mut self,
        preview: SessionStoreMigrationPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cover_native_workspace_surface(cx);
        let dialog = SessionStoreMigrationDialog {
            focus: cx.focus_handle(),
            return_focus: window.focused(cx),
            preview,
            phase: SessionStoreMigrationPhase::Preview,
            error: None,
        };
        self.focus_overlay(&dialog.focus, window, cx);
        self.sessions.store_migration = Some(dialog);
        cx.notify();
    }

    pub(in crate::app) fn open_session_store_migration_from_settings(
        &mut self,
        preview: SessionStoreMigrationPreview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_sheet(window, cx);
        self.open_session_store_migration(preview, window, cx);
    }

    pub(in crate::app) fn close_session_store_migration(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .sessions
            .store_migration
            .as_ref()
            .is_some_and(SessionStoreMigrationDialog::is_copying)
        {
            return;
        }
        let Some(dialog) = self.sessions.store_migration.take() else {
            return;
        };
        self.restore_overlay_focus(dialog.return_focus, &dialog.focus, window, cx);
        self.restore_active_native_workspace_surface(window, cx);
        cx.notify();
    }

    pub(in crate::app) fn dismiss_session_store_migration(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(migration_id) = self
            .sessions
            .store_migration
            .as_ref()
            .and_then(|dialog| (!dialog.is_copying()).then_some(dialog.preview.migration_id))
        else {
            return;
        };
        if let Err(error) = crate::app::persistence::open()
            .and_then(|store| store.dismiss_session_store_migration(migration_id))
        {
            if let Some(dialog) = self.sessions.store_migration.as_mut() {
                dialog.error = Some(error);
            }
            cx.notify();
            return;
        }
        self.sessions
            .dismissed_store_migrations
            .insert(migration_id.to_owned());
        self.close_session_store_migration(window, cx);
    }

    pub(in crate::app) fn confirm_session_store_migration(&mut self, cx: &mut Context<Self>) {
        let Some(backend) = self.sessions.store_migration.as_mut().and_then(|dialog| {
            let can_run = match &dialog.phase {
                SessionStoreMigrationPhase::Preview | SessionStoreMigrationPhase::Failed(_) => true,
                SessionStoreMigrationPhase::Completed(report) => !report.failed_sessions.is_empty(),
                SessionStoreMigrationPhase::Copying => false,
            };
            if !can_run {
                return None;
            }
            dialog.phase = SessionStoreMigrationPhase::Copying;
            dialog.error = None;
            Some(dialog.preview.backend)
        }) else {
            return;
        };
        cx.notify();
        let config = self.store_migration_launch_config();
        let task = cx.spawn(async move |weak, cx| {
            let (result, remaining) = cx
                .background_executor()
                .spawn(async move {
                    let result = agents::run_session_store_migration(&config, backend);
                    let remaining = agents::pending_session_store_migrations(&config);
                    (result, remaining)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.finish_session_store_migration(result, remaining, cx);
            });
        });
        self.sessions.store_migration_task = Some(task);
    }

    pub(in crate::app) fn finish_session_store_migration(
        &mut self,
        result: Result<SessionStoreMigrationReport, String>,
        remaining: Vec<SessionStoreMigrationPreview>,
        cx: &mut Context<Self>,
    ) {
        self.sessions.available_store_migrations = remaining;
        match result {
            Ok(report) => {
                if report.copied_sessions > 0 {
                    self.send(RuntimeCommand::RefreshSessions, cx);
                }
                if report.failed_sessions.is_empty()
                    && crate::app::persistence::open()
                        .and_then(|store| {
                            store.dismiss_session_store_migration(report.migration_id)
                        })
                        .is_ok()
                {
                    self.sessions
                        .dismissed_store_migrations
                        .insert(report.migration_id.to_owned());
                }
                if let Some(dialog) = self.sessions.store_migration.as_mut() {
                    if let Some(updated) = self
                        .sessions
                        .available_store_migrations
                        .iter()
                        .find(|preview| preview.backend == report.backend)
                        .cloned()
                    {
                        dialog.preview = updated;
                    }
                    dialog.phase = SessionStoreMigrationPhase::Completed(report);
                    dialog.error = None;
                }
            }
            Err(error) => {
                if let Some(dialog) = self.sessions.store_migration.as_mut() {
                    dialog.phase = SessionStoreMigrationPhase::Failed(error);
                }
            }
        }
        cx.notify();
    }

    fn store_migration_launch_config(&self) -> AgentLaunchConfig {
        AgentLaunchConfig {
            profiles: self.settings.harness_profiles.clone(),
            ..AgentLaunchConfig::default()
        }
    }
}
