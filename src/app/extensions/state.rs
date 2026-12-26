use super::*;
use crate::app::*;
use crate::runtime::NotificationKind;

fn input_tag(id: u64) -> String {
    format!("{SYSTEM_NOTIFICATION_TAG}:input:{id:x}")
}

impl FarcasterApp {
    pub(in crate::app) fn notify_workspace_error(
        &mut self,
        source: &str,
        error: String,
        cx: &mut Context<Self>,
    ) {
        zlog::warn!("{source}: {error}");
        self.extensions.active.push_notification(
            format!("workspace:{source}"),
            format!("{source}: {error}"),
            crate::protocol::NotifyTone::Error,
        );
        self.sync_notification_expiries(cx);
        cx.notify();
    }

    pub(in crate::app) fn reset_session_ui(
        &mut self,
        generation: u64,
        preserve_submission: bool,
        cx: &mut Context<Self>,
    ) {
        self.runtime_generation = generation;
        if self.workspace.runtime_picker.worker.is_some() {
            self.workspace.runtime_picker = Default::default();
        }
        self.extensions.save_question_draft(cx);
        let state = self
            .extensions
            .parked
            .as_mut()
            .unwrap_or(&mut self.extensions.active);
        if let Some(session) = self.snapshot.selected_session.as_ref()
            && !state.question_progress.is_empty()
        {
            self.extensions.question_sessions.insert(
                session.clone(),
                std::mem::take(&mut state.question_progress),
            );
        }
        self.extensions.active.reset();
        self.extensions.parked = None;
        self.activity.background_jobs.clear();
        self.extensions.restored_dialog_id = None;
        self.extensions.dismissed_restored_dialog_id = None;
        self.extensions.notification_expiries.clear();
        self.extensions.pending_dialog_setup = false;
        self.extensions.pending_title = Some((generation, "Farcaster".into()));
        self.extensions.pending_editor_text = None;
        self.extensions.dialog_return_focus = None;
        self.overlays.view.sessions = false;
        self.overlays.view.run = false;
        self.overlays.sheet_return_focus = None;
        self.overlays.view.pending_setup = false;
        if !preserve_submission {
            self.reset_transcript_ui(cx);
        }
    }

    pub(in crate::app) fn sync_restored_dialog(&mut self) {
        let Some(request) = self.snapshot.pending_question.clone() else {
            self.clear_restored_dialog();
            return;
        };
        let Some(id) = request.dialog_id().map(str::to_owned) else {
            return;
        };
        if self.extensions.restored_dialog_id.as_deref() == Some(id.as_str()) {
            return;
        }
        self.clear_restored_dialog();
        if self.extensions.dismissed_restored_dialog_id.as_deref() == Some(id.as_str()) {
            return;
        }
        self.extensions.dismissed_restored_dialog_id = None;
        if self.extensions.active.dialog.is_some() {
            return;
        }
        if matches!(
            self.extensions.active.apply(request),
            ExtensionEffect::DialogOpened
        ) {
            self.extensions.restored_dialog_id = Some(id);
            self.extensions.pending_dialog_setup = true;
        }
    }

    pub(in crate::app) fn clear_restored_dialog(&mut self) {
        if let Some(id) = self.extensions.restored_dialog_id.take() {
            let _ = self.extensions.active.cancel(&id);
        }
    }

    pub(in crate::app) fn apply_extension_request(
        &mut self,
        request: ExtensionUiRequest,
        generation: u64,
        _cx: &mut Context<Self>,
    ) {
        let applied = self.extensions.active.apply(request);
        match applied {
            ExtensionEffect::DialogOpened => self.extensions.pending_dialog_setup = true,
            ExtensionEffect::SetTitle(title) => {
                self.extensions.pending_title = Some((generation, title))
            }
            ExtensionEffect::SetEditorText(text) => {
                self.extensions.pending_editor_text = Some((generation, text))
            }
            ExtensionEffect::PersistError(_) | ExtensionEffect::None => {}
            ExtensionEffect::Diagnostic(message) => {
                Arc::make_mut(&mut Arc::make_mut(&mut self.snapshot).conversation)
                    .diagnostics
                    .push(message)
            }
        }
    }

    pub(in crate::app) fn reset_transcript_ui(&mut self, cx: &mut Context<Self>) {
        let items = &self.snapshot.transcript_presentation().items;
        self.views.transcript.update(cx, |transcript, cx| {
            transcript.reset(items);
            cx.notify();
        });
    }

    pub(crate) fn activate_system_notification(
        &mut self,
        tag: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((path, project)) = self.activity.system_notification_targets.get(tag).cloned() {
            self.select_session_at_latest(path, project, window, cx);
        }
    }

    pub(in crate::app) fn select_session_at_latest(
        &mut self,
        path: PathBuf,
        project: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.surface != AppSurface::Chat {
            self.show_chat_surface(window, cx);
        }
        let record = (!self.sessions.all.has_shared_path(&path))
            .then(|| self.sessions.all.by_path(&path))
            .flatten()
            .map(|row| row.catalog_key());
        self.views.transcript.update(cx, |transcript, cx| {
            transcript.follow_session(&path, record.clone());
            cx.notify();
        });
        if let Some(key) = record {
            self.select_catalog_session(key, true, window, cx);
        } else {
            self.select_session_and_focus(path, project, window, cx);
        }
    }

    fn viewing_notification_target(
        &self,
        kind: NotificationKind,
        target: &(PathBuf, PathBuf),
    ) -> bool {
        let (session, project) = target;
        self.snapshot.selected_session.as_ref() == Some(session)
            && &self.snapshot.project == project
            && self.workspace.surface == AppSurface::Chat
            && self.lifecycle.pending_session_switch.is_none()
            && self.extensions.parked.is_none()
            && (kind.input_id().is_none() || self.extensions.active.dialog.is_none())
            && !self.native_workspace_modal_active()
    }

    /// Returns true if an in-app notice needs repainting.
    pub(in crate::app) fn show_attention_notification(
        &mut self,
        kind: NotificationKind,
        mut title: String,
        body: String,
        target: Option<(PathBuf, PathBuf)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let in_app = kind != NotificationKind::General && cx.active_window().is_some();
        if let Some(target) = &target {
            let viewing = in_app && self.viewing_notification_target(kind, target);
            self.mobile_sessions.alerts.record(target, kind, viewing);
            if viewing {
                return false;
            }
        }
        if in_app && let Some(label) = title.strip_prefix("Farcaster: ") {
            title = label.to_owned();
        }
        if kind != NotificationKind::General
            && let Some((path, project)) = &target
            && let Some(row) = self
                .sessions
                .all
                .at_path(path)
                .find(|row| &row.project == project)
            && !row.title.trim().is_empty()
        {
            let name = row.title.trim();
            title = if in_app && kind == NotificationKind::Completed {
                name.to_owned()
            } else {
                format!("{title} · {name}")
            };
        }
        let tag = self.attention_notification_tag(kind, target);
        if !in_app {
            crate::app::infrastructure::system_notifications::show(
                SystemNotification {
                    tag: tag.into(),
                    title: title.into(),
                    body: body.into(),
                    actions: Vec::new(),
                },
                cx,
            );
            return false;
        }
        let mut preview = body
            .split_whitespace()
            .flat_map(|word| std::iter::once(' ').chain(word.chars()))
            .skip(1);
        let mut summary: String = preview.by_ref().take(240).collect();
        if preview.next().is_some() {
            summary.push('…');
        }
        let message = format!("{}\n{summary}", title.chars().take(80).collect::<String>());
        let tone = if kind == NotificationKind::Failed {
            NotifyTone::Error
        } else {
            NotifyTone::Info
        };
        self.extensions.active.push_notification(tag, message, tone);
        true
    }

    pub(in crate::app) fn dismiss_input_notification(
        &mut self,
        id: u64,
        cx: &mut Context<Self>,
    ) -> bool {
        let tag = input_tag(id);
        self.activity.system_notification_targets.remove(&tag);
        crate::app::infrastructure::system_notifications::dismiss(&tag, cx);
        let mut removed = false;
        for state in
            std::iter::once(&mut self.extensions.active).chain(self.extensions.parked.iter_mut())
        {
            let before = state.notifications.len();
            state.notifications.retain(|n| n.id != tag);
            removed |= state.notifications.len() != before;
        }
        removed
    }

    fn attention_notification_tag(
        &mut self,
        kind: NotificationKind,
        target: Option<(PathBuf, PathBuf)>,
    ) -> String {
        let tag = match (kind.input_id(), &target) {
            (Some(id), _) => input_tag(id),
            (_, Some((path, _))) => format!("{SYSTEM_NOTIFICATION_TAG}:{}", path.display()),
            _ => SYSTEM_NOTIFICATION_TAG.to_owned(),
        };
        if let Some(target) = target {
            self.activity
                .system_notification_targets
                .insert(tag.clone(), target);
        }
        tag
    }
}
