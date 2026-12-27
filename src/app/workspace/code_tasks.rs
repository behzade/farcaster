use std::{collections::HashMap, path::PathBuf, time::Duration};

use gpui::{Context, Task, Window};

use crate::app::{
    FarcasterApp,
    composer::{
        attachments::{AttachmentSelection, SubmittedAttachments},
        pastes::append_pasted_files,
        sessions::draft_target,
        submissions::PendingSubmission,
    },
};
use crate::runtime::{RuntimeCommand, TaskSettings};

#[derive(Clone)]
struct TaskChat {
    submission_id: String,
    target: String,
    project: PathBuf,
    session: Option<PathBuf>,
    new_task: bool,
}

struct TaskNotice {
    chat: TaskChat,
    result: Option<bool>,
    _expiry: Option<Task<()>>,
}

#[derive(Default)]
pub(in crate::app) struct CodeTasks {
    pending: HashMap<String, TaskChat>,
    notice: Option<TaskNotice>,
}

impl CodeTasks {
    fn track(&mut self, chat: TaskChat) {
        self.pending.insert(chat.submission_id.clone(), chat);
    }

    fn finish(&mut self, submission_id: Option<&str>, target: &str) -> Option<TaskChat> {
        let id = submission_id.map(str::to_owned).or_else(|| {
            let mut matches = self.pending.values().filter(|chat| chat.target == target);
            let only = matches.next()?;
            matches.next().is_none().then(|| only.submission_id.clone())
        })?;
        self.pending.get(&id).filter(|chat| chat.target == target)?;
        self.pending.remove(&id)
    }

    pub(in crate::app) fn notice_message(&self) -> Option<&'static str> {
        let notice = self.notice.as_ref()?;
        Some(match (notice.chat.new_task, notice.result) {
            (true, None) => "Starting task…",
            (true, Some(true)) => "Task started",
            (true, Some(false)) => "Task couldn’t start",
            (false, None) => "Sending to chat…",
            (false, Some(true)) => "Sent to chat",
            (false, Some(false)) => "Couldn’t send · Saved in chat draft",
        })
    }

    pub(in crate::app) fn associate(&mut self, target: &str, session: Option<&std::path::Path>) {
        let Some(session) = session else { return };
        for chat in self
            .pending
            .values_mut()
            .filter(|chat| chat.target == target)
        {
            chat.session = Some(session.to_path_buf());
        }
        if let Some(notice) = &mut self.notice
            && notice.chat.target == target
        {
            notice.chat.session = Some(session.to_path_buf());
        }
    }
}

impl FarcasterApp {
    pub(in crate::app) fn submit_to_chat(
        &mut self,
        destination: super::send_to_chat::CodeDestination,
        project: PathBuf,
        message: String,
        selection: AttachmentSelection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        let target = destination.target.clone();
        if destination
            .harness
            .is_some_and(|harness| !self.ensure_backend_trust(harness, &project, window, cx))
        {
            self.project.pending_trust_action =
                Some(crate::app::project::trust::PendingTrustAction::SendToChat {
                    destination,
                    project,
                    message,
                    selection,
                });
            return None;
        }
        let buffer = destination
            .session
            .as_ref()
            .filter(|_| crate::sessions::session_path(&target).is_some())
            .map_or_else(
                || target.clone(),
                |session| crate::sessions::session_buffer(session.harness, &session.path),
            );
        let chat = TaskChat {
            submission_id: uuid::Uuid::new_v4().to_string(),
            target: target.clone(),
            project: project.clone(),
            session: destination
                .session
                .as_ref()
                .map(|session| session.path.clone()),
            new_task: false,
        };
        let attachments = selection.take(&mut self.composer, &buffer);
        if let Err(error) = self.runtime.send(RuntimeCommand::SendToSession {
            mode: None,
            session_key: None,
            submission_id: chat.submission_id.clone(),
            target: target.clone(),
            session: destination.session,
            project,
            images: attachments
                .images
                .iter()
                .map(|image| image.prompt.clone())
                .collect(),
            message: append_pasted_files(&message, &attachments.pastes),
        }) {
            attachments.put_back(&mut self.composer, &buffer);
            self.send_to_chat_error(error, cx);
            return None;
        }
        self.capture_composer_text(cx);
        if let Some(key) = crate::app::composer::submissions::inactive_session_for_target(
            &buffer,
            chat.session.as_deref(),
            &self.sessions.all,
        ) {
            self.request_rail_archive(key, false, window, cx);
        }
        let submission_id = chat.submission_id.clone();
        self.track_code_submission(chat, buffer, message, attachments, cx);
        self.close_send_to_chat(window, cx);
        self.notify_session_rail(cx);
        Some(submission_id)
    }

    pub(in crate::app) fn submit_agent_task(
        &mut self,
        settings: TaskSettings,
        message: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if settings.harness.is_some_and(|harness| {
            !self.ensure_backend_trust(harness, &settings.project, window, cx)
        }) {
            self.project.pending_trust_action = Some(
                crate::app::project::trust::PendingTrustAction::StartAgentTask {
                    settings,
                    message,
                },
            );
            return;
        }
        let draft = super::super::session::draft_store::new(
            settings.project.clone(),
            settings.harness,
            None,
        );
        self.sessions.drafts.insert(0, draft.clone());
        let target = draft_target(&draft.id);
        self.sessions
            .draft_session_ids
            .insert(draft.id.clone(), draft.app_session_id);
        let chat = TaskChat {
            submission_id: uuid::Uuid::new_v4().to_string(),
            target: target.clone(),
            project: settings.project.clone(),
            session: None,
            new_task: true,
        };
        match self.runtime.send(RuntimeCommand::StartTask {
            reuse_idle_draft: false,
            submission_id: chat.submission_id.clone(),
            id: draft.id.clone(),
            settings,
            images: Vec::new(),
            message: message.clone(),
        }) {
            Ok(()) => self.track_code_submission(
                chat,
                target,
                message,
                SubmittedAttachments::default(),
                cx,
            ),
            Err(_) => {
                self.save_session_draft(&draft.id);
                self.composer
                    .sessions
                    .restore_submitted_text(&target, message);
                self.show_code_task_notice(chat, Some(false), cx);
            }
        }
        self.close_send_to_chat(window, cx);
        self.notify_session_rail(cx);
    }

    fn track_code_submission(
        &mut self,
        chat: TaskChat,
        buffer: String,
        message: String,
        attachments: SubmittedAttachments,
        cx: &mut Context<Self>,
    ) {
        self.begin_draft_submission(&chat.target);
        self.composer.sessions.record_submission(&buffer, &message);
        if !attachments.images.is_empty() || !attachments.pastes.is_empty() {
            self.notify_composer(cx);
        }
        let submission_id = chat.submission_id.clone();
        self.composer.pending_submissions.insert(
            submission_id.clone(),
            PendingSubmission {
                id: submission_id,
                submitted_at: std::time::Instant::now(),
                submitted_target: buffer,
                mode: crate::protocol::PromptMode::Normal,
                text: message,
                images: attachments.images,
                pastes: attachments.pastes,
                append_on_failure: !chat.new_task,
                result: None,
            },
        );
        self.workspace.code_tasks.track(chat.clone());
        self.show_code_task_notice(chat, None, cx);
    }

    pub(in crate::app) fn code_task_result(
        &mut self,
        submission_id: Option<&str>,
        target: &str,
        accepted: bool,
        session: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) {
        self.workspace.code_tasks.associate(target, session);
        let Some(chat) = self.workspace.code_tasks.finish(submission_id, target) else {
            return;
        };
        if self
            .workspace
            .code_tasks
            .notice
            .as_ref()
            .is_some_and(|notice| notice.chat.submission_id == chat.submission_id)
        {
            self.show_code_task_notice(chat, Some(accepted), cx);
        }
    }

    pub(in crate::app) fn code_tasks_stopped(
        &mut self,
        target: &str,
        session: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) {
        let ids = self
            .workspace
            .code_tasks
            .pending
            .values()
            .filter(|chat| chat.target == target)
            .map(|chat| chat.submission_id.clone())
            .collect::<Vec<_>>();
        for id in ids {
            self.code_task_result(Some(&id), target, false, session, cx);
        }
    }

    fn show_code_task_notice(
        &mut self,
        chat: TaskChat,
        result: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let expiry = (result == Some(true)).then(|| {
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(Duration::from_secs(6)).await;
                let _ = weak.update(cx, |this, cx| this.dismiss_code_task_notice(cx));
            })
        });
        self.workspace.code_tasks.notice = Some(TaskNotice {
            chat,
            result,
            _expiry: expiry,
        });
        cx.notify();
    }

    pub(in crate::app) fn dismiss_code_task_notice(&mut self, cx: &mut Context<Self>) {
        self.workspace.code_tasks.notice = None;
        cx.notify();
    }

    pub(in crate::app) fn open_code_task_chat(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(notice) = self.workspace.code_tasks.notice.take() else {
            return;
        };
        let chat = notice.chat;
        if let Some(path) = chat.session {
            self.select_session_and_focus(path, chat.project, window, cx);
        } else if let Some(id) = chat.target.strip_prefix("draft:") {
            self.resume_draft_and_focus(id.to_owned(), chat.project, window, cx);
        }
        self.show_chat_surface(window, cx);
    }
}

#[cfg(test)]
#[path = "code_tasks_tests.rs"]
mod tests;
