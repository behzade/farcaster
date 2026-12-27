use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use gpui::{AppContext as _, Context, Window};

use super::{
    ComposerImage, ComposerPaste, FarcasterApp, pastes as composer_pastes, prompt_fragments,
};
use crate::{
    app::composer::{
        sessions::{ComposerSessions, ComposerSnapshot, session_target},
        user_invocations,
    },
    app::views::SendAdvance,
    protocol::{PromptImage, PromptMode},
    runtime::{RunStatus, RuntimeCommand},
    sessions::{SessionCatalog, SessionKey, normalize_session_path},
};

pub(in crate::app) enum ComposerSubmit {
    Send,
    SendAndAdvance,
    FollowUp,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::app) struct PendingSubmission {
    pub(in crate::app) id: String,
    pub(in crate::app) submitted_at: Instant,
    pub(in crate::app) submitted_target: String,
    pub(in crate::app) mode: PromptMode,
    pub(in crate::app) text: String,
    pub(in crate::app) images: Vec<ComposerImage>,
    pub(in crate::app) pastes: Vec<ComposerPaste>,
    pub(in crate::app) append_on_failure: bool,
    pub(in crate::app) result: Option<(crate::agents::PromptOutcome, Option<std::path::PathBuf>)>,
}

pub(in crate::app) struct FirstSend {
    draft: String,
    path: std::path::PathBuf,
    text: String,
    mode: PromptMode,
    advance: Option<SendAdvance>,
    editor: String,
    images: Vec<ComposerImage>,
    pastes: Vec<ComposerPaste>,
    backend: crate::agents::Backend,
    profile: Option<String>,
}

impl FirstSend {
    fn unchanged(&self, app: &FarcasterApp, cx: &Context<FarcasterApp>) -> bool {
        app.sessions.selected_draft.as_ref() == Some(&self.draft)
            && self.path == app.project.path
            && app.snapshot.harness == Some(self.backend)
            && app.active_profile_id() == self.profile
            && app.composer.input.read(cx).value().as_ref() == self.editor
            && app.current_composer_images() == self.images
            && app.current_composer_pastes() == self.pastes
    }
}

impl FarcasterApp {
    pub(in crate::app) fn submit_composer(
        &mut self,
        action: ComposerSubmit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A shortcut must not submit the attachments separately from their audio.
        if self.workspace.voice.composer_voice().is_some() {
            return;
        }
        let value = self.composer.input.read(cx).value().trim().to_owned();
        if value.is_empty() && !self.has_composer_attachments() {
            return;
        }
        let mode = match (self.snapshot.conversation.running, &action) {
            (false, _) => PromptMode::Normal,
            (true, ComposerSubmit::FollowUp) => PromptMode::FollowUp,
            (true, _) => PromptMode::Steer,
        };
        let advance =
            matches!(action, ComposerSubmit::SendAndAdvance).then(|| self.prepare_send_advance(cx));
        self.submit_to_project(value, mode, advance, false, window, cx);
    }

    pub(crate) fn submit(
        &mut self,
        value: String,
        mode: PromptMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.submit_to_project(value, mode, None, false, window, cx);
    }

    fn submit_to_project(
        &mut self,
        value: String,
        mode: PromptMode,
        advance: Option<SendAdvance>,
        verified: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_submit() || self.project.pending_trust_command.is_some() {
            return;
        }
        let Some(backend) = self.snapshot.harness else {
            let snapshot = Arc::make_mut(&mut self.snapshot);
            let index = snapshot.conversation.items.len();
            Arc::make_mut(&mut snapshot.conversation).push_local_error(
                "Prompt not sent",
                "Choose a backend before sending a message.".into(),
            );
            self.mark_transcript_changed(index, index == 0, cx);
            cx.notify();
            return;
        };
        let project = self.project.path.clone();
        if !self.ensure_backend_trust(backend, &project, window, cx) {
            return;
        }
        let expected = self.project.remote_ids.get(&project).copied();
        let lookup = self.project.launch.is_none() || (expected.is_some() && !verified);
        if let Some(id) = self.sessions.selected_draft.clone()
            && self.editable_draft_project().is_some()
            && (lookup
                || self
                    .project
                    .launch
                    .as_ref()
                    .is_some_and(|(l, _)| l.is_default && l.new_directory))
        {
            if self.project.preparing.is_some() || self.project.first_send.is_some() {
                return;
            }
            let mut first = FirstSend {
                draft: id.clone(),
                path: project.clone(),
                text: value,
                mode,
                advance,
                editor: self.composer.input.read(cx).value().to_string(),
                images: self.current_composer_images().to_vec(),
                pastes: self.current_composer_pastes().to_vec(),
                backend,
                profile: self.active_profile_id(),
            };
            self.project.preparing = Some(id.clone());
            let source = project.clone();
            cx.spawn_in(window, async move |weak, cx| {
                if lookup {
                    let result = cx
                        .background_spawn(
                            async move { crate::app::project::locations::load(&source) },
                        )
                        .await;
                    let _ = weak.update_in(cx, |app, window, cx| {
                        app.project.preparing = None;
                        if !first.unchanged(app, cx) {
                            return;
                        }
                        match result {
                            Ok(launch) => {
                                if expected.is_some_and(|uid| uid != launch.0.uid) {
                                    app.sessions.error = Some("The repository at this directory changed. Select the project again.".into());
                                    app.notify_session_rail(cx);
                                } else {
                                    app.apply_project_launch(launch);
                                    app.submit_to_project(first.text, first.mode, first.advance, true, window, cx);
                                }
                            }
                            Err(error) => {
                                app.sessions.error = Some(error);
                                app.notify_session_rail(cx);
                            }
                        }
                        app.notify_composer(cx);
                        cx.notify();
                    });
                    return;
                }
                let key = format!("desktop:{}:{}", id, source.display());
                let result = cx
                    .background_spawn(async move {
                        crate::app::project::locations::worktree(&source, &id, &key)
                    })
                    .await;
                let mut unused = result.as_ref().ok().cloned();
                let _ = weak.update_in(cx, |app, window, cx| {
                    if !first.unchanged(app, cx)
                        || !app
                            .project
                            .launch
                            .as_ref()
                            .is_some_and(|(l, _)| l.is_default && l.new_directory)
                    {
                        cx.notify();
                        return;
                    }
                    match result {
                        Ok(path) => {
                            app.change_draft_project(path.clone(), window, cx);
                            if app.project.path == path {
                                unused = None;
                                first.path = path;
                                app.project.first_send = Some(first);
                            }
                        }
                        Err(error) => {
                            app.sessions.error = Some(error);
                            app.notify_session_rail(cx);
                        }
                    }
                    app.notify_composer(cx);
                    cx.notify();
                });
                if let Some(path) = unused {
                    cx.background_spawn(async move {
                        if let Err(error) = crate::app::project::locations::open_store()
                            .and_then(|mut s| s.release_unused_worktree(&path))
                        {
                            zlog::warn!("Release canceled worktree: {error}");
                        }
                    })
                    .await;
                }
                let _ = weak.update_in(cx, |app, window, cx| {
                    app.project.preparing = None;
                    app.resolve_pending_submission(window, cx);
                    app.notify_composer(cx);
                    cx.notify();
                });
            })
            .detach();
            self.notify_composer(cx);
            cx.notify();
            return;
        }
        let target = self.composer.sessions.current_buffer().to_owned();
        let command_target = crate::sessions::composer_command_target(&target);
        self.capture_composer_text(cx);
        let editor_text = self.composer.input.read(cx).value().to_string();
        let (mode, allow_while_running) =
            submission_delivery(&value, mode, &self.snapshot.commands);
        let mode = if mode == PromptMode::Steer && !crate::agents::supports_steering(backend) {
            PromptMode::FollowUp
        } else {
            mode
        };
        let show_in_transcript = !self.snapshot.conversation.running;
        let images = self
            .composer
            .images
            .get(&target)
            .into_iter()
            .flatten()
            .map(|image| image.prompt.clone())
            .collect::<Vec<PromptImage>>();
        let pastes = self
            .composer
            .pastes
            .get(&target)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let expansion = prompt_fragments::expand(&value);
        let resolved = expansion
            .as_ref()
            .map_or(value.as_str(), |expansion| expansion.message.as_str());
        let message = composer_pastes::append_pasted_files(resolved, pastes);
        let display_message = expansion
            .as_ref()
            .map(|expansion| composer_pastes::append_pasted_file_links(&expansion.display, pastes));
        let invocation = expansion
            .as_ref()
            .map(|expansion| expansion.resolution.clone());
        let inactive_session = inactive_session_for_target(
            &target,
            self.snapshot.selected_session.as_deref(),
            &self.sessions.all,
        );
        let submission_id = next_submission_id();
        match self.runtime.send(RuntimeCommand::Prompt {
            submission_id: submission_id.clone(),
            target: command_target.to_owned(),
            mode,
            message: message.clone(),
            provisional_title: crate::sessions::draft_id(command_target)
                .and_then(|_| crate::sessions::provisional_session_title(&value)),
            display_message: display_message.clone(),
            invocation: invocation.clone(),
            images,
            allow_while_running,
        }) {
            Ok(()) => {
                self.composer.pending_advance = advance.map(|plan| (submission_id.clone(), plan));
                if let Some(key) = inactive_session {
                    self.request_rail_archive(key, false, window, cx);
                }
                self.begin_draft_submission(&target);
                if show_in_transcript {
                    self.record_run_status(
                        command_target.to_owned(),
                        RunStatus::Working,
                        None,
                        false,
                    );
                    self.sync_working_sessions();
                }
                self.notify_session_rail(cx);
                self.composer.sessions.record_submission(&target, &value);
                let pending_images = self.composer.images.remove(&target).unwrap_or_default();
                let pending_pastes = self.composer.pastes.remove(&target).unwrap_or_default();
                let transcript_images = show_in_transcript.then(|| {
                    Arc::new(
                        pending_images
                            .iter()
                            .filter_map(|image| {
                                crate::app::ui::images::from_preview(image.preview.clone())
                            })
                            .collect(),
                    )
                });
                self.composer.pending_submissions.insert(
                    submission_id.clone(),
                    PendingSubmission {
                        id: submission_id,
                        submitted_at: Instant::now(),
                        submitted_target: target.clone(),
                        mode,
                        text: editor_text.clone(),
                        images: pending_images,
                        pastes: pending_pastes,
                        append_on_failure: false,
                        result: None,
                    },
                );
                if self
                    .composer
                    .sessions
                    .clear_submitted_text(&target, &editor_text)
                    && self.composer.sessions.current_buffer() == target
                {
                    self.apply_composer_snapshot(ComposerSnapshot::default(), window, cx);
                }
                let snapshot = Arc::make_mut(&mut self.snapshot);
                let index = snapshot.conversation.items.len();
                let conversation = Arc::make_mut(&mut snapshot.conversation);
                if let Some(transcript_images) = transcript_images {
                    match (display_message, invocation) {
                        (Some(display), Some(invocation)) => {
                            conversation.push_local_user_with_images(
                                display,
                                transcript_images,
                                Some(invocation),
                            );
                        }
                        _ => {
                            let invocation =
                                user_invocations::contains_invocation(&value, &snapshot.commands);
                            conversation.push_local_user_with_images(
                                message,
                                transcript_images,
                                invocation.then(String::new),
                            );
                        }
                    }
                    conversation.begin_run();
                }
                snapshot.status = "Working".into();
                if show_in_transcript {
                    self.mark_transcript_changed(index, index == 0, cx);
                }
                self.jump_to_latest(cx);
                cx.notify();
            }
            Err(error) => {
                let snapshot = Arc::make_mut(&mut self.snapshot);
                let index = snapshot.conversation.items.len();
                Arc::make_mut(&mut snapshot.conversation).push_transport_error(error);
                self.mark_transcript_changed(index, index == 0, cx);
                cx.notify();
            }
        }
    }

    pub(crate) fn can_submit(&self) -> bool {
        self.project.preparing.is_none()
            && !self.project.saving_location
            && self.project.navigation_trust.is_none()
            && !self.awaiting_selection_snapshot()
            && self
                .sessions
                .selected_draft
                .as_ref()
                .is_none_or(|id| !self.sessions.pending_folder_drafts.contains_key(id))
    }

    pub(in crate::app) fn resolve_pending_submission(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(first) = &self.project.first_send {
            if !first.unchanged(self, cx) {
                self.project.first_send = None;
            } else if self.snapshot.project == first.path
                && self.can_submit()
                && self.project.pending_trust_command.is_none()
                && let Some(first) = self.project.first_send.take()
            {
                self.submit_to_project(first.text, first.mode, first.advance, false, window, cx);
            }
        }
        let completed = take_resolved_pending_submissions(&mut self.composer.pending_submissions);
        for (target, pending, outcome, session) in completed {
            let advance = self
                .composer
                .pending_advance
                .take_if(|(id, _)| *id == pending.id);
            if !restores_composer(outcome) {
                self.save_composer_attachments(&target);
                if let Some((_, advance)) = advance
                    && outcome == crate::agents::PromptOutcome::Accepted
                {
                    self.advance_after_send(advance, &target, window, cx);
                }
                continue;
            }

            self.capture_composer_session(cx);
            let restored = restore_rejected_text(&mut self.composer.sessions, &target, &pending);
            self.composer
                .images
                .entry(target.clone())
                .or_default()
                .extend(pending.images.iter().cloned());
            self.composer
                .pastes
                .entry(target.clone())
                .or_default()
                .extend(pending.pastes.iter().cloned());
            self.save_composer_attachments(&target);
            if let Some(snapshot) = restored
                && self.composer.sessions.current_buffer() == target
            {
                self.apply_composer_snapshot(snapshot, window, cx);
            }
            if let Some(id) = crate::sessions::draft_id(&target)
                && self
                    .sessions
                    .drafts
                    .iter()
                    .any(|draft| draft.id == id && draft.app_session_id <= 0 && !draft.submitted)
                && !has_pending_submission(&self.composer.pending_submissions, &target)
            {
                self.save_session_draft(id);
            }
            if let Some(address) = rejected_attachment_target(
                &pending.text,
                !pending.images.is_empty() || !pending.pastes.is_empty(),
                &target,
                self.composer.sessions.current_buffer(),
                session.as_deref(),
            ) && let Some(session_key) = crate::sessions::draft_id(&target).and_then(|id| {
                self.bound_draft_buffer(id, crate::sessions::session_path(&address)?)
            }) {
                self.composer.sessions.promote(&target, session_key.clone());
                self.promote_center_surface(&target, &address);
                self.promote_composer_images(&target, &session_key);
                self.promote_composer_pastes(&target, &session_key);
            }
        }
    }
}

fn restore_rejected_text(
    sessions: &mut ComposerSessions,
    target: &str,
    pending: &PendingSubmission,
) -> Option<ComposerSnapshot> {
    if pending.text.is_empty() {
        return None;
    }
    if pending.append_on_failure {
        return Some(sessions.append_to_draft(target, &pending.text));
    }
    match sessions.restore_submitted_text(target, pending.text.clone()) {
        Some(snapshot) => Some(snapshot),
        None => Some(sessions.append_to_draft(target, &pending.text)),
    }
}

fn restores_composer(outcome: crate::agents::PromptOutcome) -> bool {
    outcome == crate::agents::PromptOutcome::RejectedBeforeAcceptance
}

pub(in crate::app) fn take_resolved_pending_submissions(
    pending: &mut std::collections::HashMap<String, PendingSubmission>,
) -> Vec<(
    String,
    PendingSubmission,
    crate::agents::PromptOutcome,
    Option<std::path::PathBuf>,
)> {
    let mut ordered = pending.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| submission_order(left.1, right.1));
    let mut waiting_targets = std::collections::HashSet::new();
    let completed = ordered
        .into_iter()
        .filter_map(|(id, submission)| {
            let Some(result) = submission.result.clone() else {
                waiting_targets.insert(submission.submitted_target.clone());
                return None;
            };
            (!waiting_targets.contains(&submission.submitted_target)).then(|| (id.clone(), result))
        })
        .collect::<Vec<_>>();
    completed
        .into_iter()
        .filter_map(|(id, (outcome, session))| {
            pending.remove(&id).map(|submission| {
                let target = submission.submitted_target.clone();
                (target, submission, outcome, session)
            })
        })
        .collect()
}

pub(in crate::app) fn submission_order(
    left: &PendingSubmission,
    right: &PendingSubmission,
) -> std::cmp::Ordering {
    left.submitted_at
        .cmp(&right.submitted_at)
        .then_with(|| left.id.cmp(&right.id))
}

static NEXT_SUBMISSION_ORDER: AtomicU64 = AtomicU64::new(0);

fn next_submission_id() -> String {
    let order = NEXT_SUBMISSION_ORDER.fetch_add(1, Ordering::Relaxed);
    format!("{order:020}-{}", uuid::Uuid::new_v4())
}

pub(in crate::app) fn has_pending_submission(
    pending: &std::collections::HashMap<String, PendingSubmission>,
    target: &str,
) -> bool {
    pending
        .values()
        .any(|submission| submission.submitted_target == target)
}

fn pending_queue_preview(submission: &PendingSubmission) -> String {
    let mut parts = Vec::new();
    match submission.images.len() {
        0 => {}
        1 => parts.push("1 image".to_owned()),
        count => parts.push(format!("{count} images")),
    }
    parts.extend(submission.pastes.iter().map(ComposerPaste::file_name));
    if parts.is_empty() {
        return submission.text.clone();
    }
    if !submission.text.trim().is_empty() {
        parts.push(submission.text.clone());
    }
    parts.join(" · ")
}

pub(in crate::app) fn visible_prompt_queue(
    native: &crate::conversation::QueueState,
    pending: &std::collections::HashMap<String, PendingSubmission>,
    target: &str,
) -> crate::conversation::QueueState {
    let mut visible = native.clone();
    visible
        .steering_ids
        .resize(visible.steering.len(), String::new());
    visible
        .follow_up_ids
        .resize(visible.follow_up.len(), String::new());
    let mut submissions = pending
        .values()
        .filter(|submission| submission.submitted_target == target && submission.result.is_none())
        .collect::<Vec<_>>();
    submissions.sort_by(|left, right| submission_order(left, right));
    let mut matched_steering = vec![false; visible.steering.len()];
    let mut matched_follow_up = vec![false; visible.follow_up.len()];
    for submission in submissions {
        let (messages, matched, ids) = match submission.mode {
            PromptMode::Steer => (
                &mut visible.steering,
                &mut matched_steering,
                &mut visible.steering_ids,
            ),
            PromptMode::FollowUp => (
                &mut visible.follow_up,
                &mut matched_follow_up,
                &mut visible.follow_up_ids,
            ),
            PromptMode::Normal => continue,
        };
        let preview = pending_queue_preview(submission);
        if let Some(index) = messages.iter().enumerate().find_map(|(index, message)| {
            (!matched[index] && (message == &submission.text || message == submission.text.trim()))
                .then_some(index)
        }) {
            matched[index] = true;
            messages[index] = preview;
            if ids[index].is_empty() {
                ids[index] = submission.id.clone();
            }
        } else {
            messages.push(preview);
            ids.push(submission.id.clone());
            matched.push(true);
        }
    }
    visible
}

pub(in crate::app) fn inactive_session_for_target(
    buffer: &str,
    selected_session: Option<&Path>,
    catalog: &SessionCatalog,
) -> Option<SessionKey> {
    let path = selected_session?;
    let address = crate::sessions::composer_command_target(buffer);
    if crate::sessions::session_path(address) != Some(path) {
        return None;
    }
    super::sessions::catalog_row_for_buffer(buffer, catalog)
        .filter(|row| row.archived)
        .map(|row| row.catalog_key())
}

fn rejected_attachment_target(
    text: &str,
    has_images: bool,
    pending_target: &str,
    current_target: &str,
    session: Option<&Path>,
) -> Option<String> {
    (crate::sessions::draft_id(pending_target).is_some()
        && text.trim().is_empty()
        && has_images
        && current_target != pending_target)
        .then(|| session.map(normalize_session_path))
        .flatten()
        .map(|path| session_target(&path))
}

fn submission_delivery(
    value: &str,
    requested: PromptMode,
    commands: &[crate::protocol::SlashCommand],
) -> (PromptMode, bool) {
    if super::slash_commands::exact(value.trim_start(), commands).is_some() {
        (PromptMode::Normal, true)
    } else {
        (requested, false)
    }
}

#[cfg(test)]
#[path = "submissions_tests.rs"]
mod tests;
