use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use gpui::{AppContext as _, Context, Window};

use super::{ComposerFile, FarcasterApp, files, prompt_fragments};
use crate::{
    app::composer::{
        sessions::{ComposerSessions, ComposerSnapshot, session_target},
        user_invocations,
    },
    app::views::SendAdvance,
    protocol::PromptMode,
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
    pub(in crate::app) files: Vec<ComposerFile>,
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
    files: Vec<ComposerFile>,
    backend: crate::agents::Backend,
    profile: Option<String>,
    intent: u64,
    sequence: u64,
}

impl FirstSend {
    fn unchanged(&self, app: &FarcasterApp, cx: &Context<FarcasterApp>) -> bool {
        self.intent == app.lifecycle.navigation_intent
            && self.sequence == app.lifecycle.switch_sequence
            && app.sessions.selected_draft.as_ref() == Some(&self.draft)
            && app.composer.sessions.current_target() == crate::sessions::draft_target(&self.draft)
            && !app.sessions.draft_changes.contains_key(&self.draft)
            && self.path == app.project.path
            && app.active_harness_and_profile() == (Some(self.backend), self.profile.as_deref())
            && app.composer.input.read(cx).value().as_ref() == self.editor
            && app.current_composer_files() == self.files
    }

    fn matches_runtime(&self, app: &FarcasterApp) -> bool {
        app.snapshot.project == self.path
            && app.snapshot.harness == Some(self.backend)
            && app.snapshot.profile_id == self.profile
            && app.snapshot.selected_session.is_none()
    }

    pub(in crate::app) fn await_route(
        mut self,
        app: &mut FarcasterApp,
        cx: &Context<FarcasterApp>,
    ) {
        self.sequence = app.lifecycle.switch_sequence;
        if self.unchanged(app, cx) {
            app.project.first_send = Some(self);
        }
    }
}

pub(in crate::app) fn release_unused_worktree(path: &Path) {
    if let Err(error) = crate::app::project::locations::open_store()
        .and_then(|mut store| store.release_unused_worktree(path))
    {
        zlog::warn!("Release canceled worktree: {error}");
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
        let draft = self.editable_draft_project();
        if draft.is_some() && !self.draft_profile_matches_runtime() {
            self.sessions.error =
                Some("The draft account changed. Select the draft again before sending.".into());
            self.notify_session_rail(cx);
            return;
        }
        if !self.ensure_backend_trust(backend, &project, window, cx) {
            return;
        }
        let expected = self.project.remote_ids.get(&project).copied();
        let lookup = self.project.launch.is_none() || (expected.is_some() && !verified);
        if let Some(id) = self.sessions.selected_draft.clone()
            && draft.is_some()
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
                files: self.current_composer_files().to_vec(),
                backend,
                profile: self.active_profile_id(),
                intent: self.lifecycle.navigation_intent,
                sequence: self.lifecycle.switch_sequence,
            };
            self.project.preparing = Some(id.clone());
            let source = project.clone();
            cx.spawn_in(window, async move |weak, cx| {
                if lookup {
                    let result = cx
                        .background_spawn(async move {
                            crate::app::project::locations::load_checked(&source, expected)
                        })
                        .await;
                    let _ = weak.update_in(cx, |app, window, cx| {
                        app.project.preparing = None;
                        if !first.unchanged(app, cx) || !first.matches_runtime(app) {
                            app.notify_composer(cx);
                            return;
                        }
                        match result {
                            Ok(launch) => {
                                app.apply_project_launch(launch);
                                app.submit_to_project(
                                    first.text,
                                    first.mode,
                                    first.advance,
                                    true,
                                    window,
                                    cx,
                                );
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
                            // The writer owns this checkout until its receipt. Only the
                            // matching draft change can arm the prompt for its new route.
                            if let Some(change) = app.sessions.draft_changes.get_mut(&first.draft) {
                                unused = None;
                                first.path = path;
                                change.first_send = Some(first);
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
                    cx.background_spawn(async move { release_unused_worktree(&path) })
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
        let expansion = prompt_fragments::expand(&value);
        let (resolved, display) = match &expansion {
            Some(expansion) => (expansion.message.as_str(), Some(expansion.display.as_str())),
            None => (value.as_str(), None),
        };
        let prompt = match files::prepare(resolved, display, self.current_composer_files()) {
            Ok(prompt) => prompt,
            Err(error) => {
                self.notify_workspace_error("Attachments", error, cx);
                return;
            }
        };
        let invocation = expansion.map(|expansion| expansion.resolution);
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
            message: prompt.message.clone(),
            provisional_title: crate::sessions::draft_id(command_target)
                .and_then(|_| crate::sessions::provisional_session_title(&value)),
            display_message: prompt.display.clone(),
            invocation: invocation.clone(),
            images: prompt.images,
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
                let files = self.composer.files.remove(&target).unwrap_or_default();
                let transcript_images = show_in_transcript.then(|| {
                    Arc::new(
                        files
                            .iter()
                            .filter(|file| file.inline)
                            .filter_map(ComposerFile::image)
                            .filter_map(|image| crate::app::ui::images::from_preview(image.clone()))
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
                        files,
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
                    match (prompt.display, invocation) {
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
                                prompt.message,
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
            && !self
                .current_composer_files()
                .iter()
                .any(|file| matches!(file.preview, files::Preview::Loading))
            && !self.project.saving_location
            && self.project.navigation_trust.is_none()
            && !self.awaiting_selection_snapshot()
            && self.sessions.selected_draft.as_ref().is_none_or(|id| {
                !self.sessions.pending_draft_starts.contains(id)
                    && !self.sessions.draft_changes.contains_key(id)
            })
    }

    pub(in crate::app) fn resolve_pending_submission(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(first) = &self.project.first_send {
            if !first.unchanged(self, cx) {
                self.project.first_send = None;
            } else if first.matches_runtime(self)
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
            let has_files = !pending.files.is_empty();
            if has_files {
                self.composer
                    .files
                    .entry(target.clone())
                    .or_default()
                    .extend(pending.files);
            }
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
                has_files,
                &target,
                self.composer.sessions.current_buffer(),
                session.as_deref(),
            ) && let Some(session_key) = crate::sessions::draft_id(&target).and_then(|id| {
                self.bound_draft_buffer(id, crate::sessions::session_path(&address)?)
            }) {
                self.composer.sessions.promote(&target, session_key.clone());
                self.promote_center_surface(&target, &address);
                self.promote_composer_files(&target, &session_key);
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
    let mut parts = submission
        .files
        .iter()
        .filter(|file| file.image().is_none())
        .map(ComposerFile::name)
        .collect::<Vec<_>>();
    match submission.files.len() - parts.len() {
        0 => {}
        1 => parts.insert(0, "1 image".into()),
        count => parts.insert(0, format!("{count} images")),
    }
    if parts.is_empty() {
        return submission.text.clone();
    }
    if !submission.text.trim().is_empty() {
        parts.push(submission.text.clone());
    }
    parts.join(" · ")
}

fn matches_queued_files(submission: &PendingSubmission, message: &str) -> bool {
    if submission.files.is_empty() {
        return false;
    }
    let (body, files) = crate::conversation::split_prompt_files(message);
    if files.is_empty() || body != submission.text.trim() {
        return false;
    }
    // The prompt lists references first, then any explicitly inlined text.
    let links = submission.files.iter().filter(|file| !file.inline);
    let inline = submission
        .files
        .iter()
        .filter(|file| file.inline && file.image().is_none());
    links
        .chain(inline)
        .map(|file| &file.path)
        .eq(files.iter().map(|file| &file.path))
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
    if submissions.is_empty() {
        return visible;
    }
    submissions.sort_by(|left, right| submission_order(left, right));

    // Reserve known rows before matching by content. Prompt expansion can
    // change the whole body, and cancellation still needs the backend ID.
    let owners = |ids: &[String]| {
        ids.iter()
            .map(|id| {
                native
                    .client_submission_ids
                    .get(id)
                    .or_else(|| pending.get(id).map(|submission| &submission.id))
            })
            .collect::<Vec<_>>()
    };
    let mut matched_steering = owners(&visible.steering_ids);
    let mut matched_follow_up = owners(&visible.follow_up_ids);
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
        let mut available = (0..matched.len()).filter(|&index| matched[index].is_none());
        let index = matched
            .iter()
            .position(|owner| *owner == Some(&submission.id))
            .or_else(|| {
                available
                    .clone()
                    .find(|&index| matches_queued_files(submission, &messages[index]))
            })
            .or_else(|| {
                available.find(|&index| {
                    messages[index] == submission.text || messages[index] == submission.text.trim()
                })
            });
        if let Some(index) = index {
            matched[index] = Some(&submission.id);
            messages[index] = preview;
            if ids[index].is_empty() {
                ids[index] = submission.id.clone();
            }
        } else {
            messages.push(preview);
            ids.push(submission.id.clone());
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
    has_files: bool,
    pending_target: &str,
    current_target: &str,
    session: Option<&Path>,
) -> Option<String> {
    (crate::sessions::draft_id(pending_target).is_some()
        && text.trim().is_empty()
        && has_files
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
