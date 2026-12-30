use crate::{agents::Backend, runtime::RunStatus};
use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    path::PathBuf,
    sync::Arc,
};

use gpui::{AppContext as _, Context, Window};

use super::{FarcasterApp, state_writer::DraftIdentity};
use crate::{
    app::composer::{
        sessions::{draft_target, session_target},
        submissions::{PendingSubmission, has_pending_submission},
    },
    projects,
    runtime::RuntimeCommand,
    sessions::{
        DraftSession, establish_submission, fill_session_association, normalize_session_path,
        sync_materialized_draft, update_persisted_submission,
    },
};

#[cfg(test)]
use crate::sessions::{provisional_session_title, submitted_draft_associations};

pub(in crate::app) struct DraftChange {
    original: DraftSession,
    revision: u64,
    intent: u64,
    sequence: u64,
    resume_after_save: Option<bool>,
    pub(in crate::app) first_send: Option<crate::app::composer::submissions::FirstSend>,
}

impl DraftChange {
    fn is_current(&self, app: &FarcasterApp) -> bool {
        self.intent == app.lifecycle.navigation_intent
            && self.sequence == app.lifecycle.switch_sequence
    }
}

impl FarcasterApp {
    pub(in crate::app) fn save_session_draft(&mut self, id: &str) -> bool {
        if let Err(error) = self.persist_session_draft(id) {
            self.sessions.error = Some(error);
            return false;
        }
        true
    }

    pub(super) fn queue_draft_allocation(&mut self, snapshot: DraftSession) -> Result<(), String> {
        if let Some(last) = self.sessions.allocating_drafts.get_mut(&snapshot.id) {
            *last = snapshot;
        } else {
            self.sessions
                .draft_receipts
                .save(&self.sessions.writer, &snapshot)?;
            self.sessions
                .pending_draft_saves
                .insert(snapshot.id.clone());
            self.sessions
                .allocating_drafts
                .insert(snapshot.id.clone(), snapshot);
        }
        Ok(())
    }

    fn persist_session_draft(&mut self, id: &str) -> Result<(), String> {
        let Some(draft) = self.sessions.drafts.iter_mut().find(|draft| draft.id == id) else {
            return Ok(());
        };
        if draft.app_session_id <= 0 {
            if self.sessions.draft_changes.contains_key(id) {
                return Ok(());
            }
            let mut snapshot = draft.clone();
            let target = crate::runtime::ArchiveTarget::Draft(id.to_owned());
            if let Some(confirmed) = self.sessions.archive_writes.confirmed(&target) {
                snapshot.archived = confirmed;
            }
            return self.queue_draft_allocation(snapshot);
        }
        self.sessions.pending_draft_saves.insert(id.to_owned());
        let project = draft.project.clone();
        self.sessions.writer.save_draft(draft.clone())?;
        self.sessions.allocating_drafts.remove(id);
        self.sessions.pending_draft_saves.remove(id);
        self.remember_rail_projects([project]);
        if self.sessions.selected_draft.as_deref() == Some(id) {
            self.remember_session_selection();
        }
        Ok(())
    }

    pub(in crate::app) fn remove_session_draft(&mut self, id: &str) {
        if let Err(error) = self.sessions.writer.remove_draft(id.to_owned()) {
            self.sessions.error = Some(error);
        }
    }

    fn save_draft_change(&mut self, previous: DraftSession, cx: &mut Context<Self>) {
        let id = previous.id.clone();
        let Some(row) = self.sessions.drafts.iter().find(|row| row.id == id) else {
            return;
        };
        if self.sessions.pending_draft_starts.contains(&id) {
            if row.project != self.project.path {
                self.select_project_for_navigation(row.project.clone(), cx);
            }
            self.save_session_draft(&id);
        } else {
            // The identity receipt commits this exact snapshot after earlier writes.
            // Keep the original route across rapid edits for trust cancellation.
            match self
                .sessions
                .draft_receipts
                .save(&self.sessions.writer, row)
            {
                Ok(revision) => {
                    self.sessions.allocating_drafts.remove(&id);
                    if row.app_session_id <= 0 {
                        self.sessions.pending_draft_saves.insert(id.clone());
                    }
                    let original = self
                        .sessions
                        .draft_changes
                        .remove(&id)
                        .map_or(previous, |change| change.original);
                    self.sessions.draft_changes.insert(
                        id,
                        DraftChange {
                            original,
                            revision,
                            intent: self.lifecycle.navigation_intent,
                            sequence: self.lifecycle.switch_sequence,
                            resume_after_save: None,
                            first_send: None,
                        },
                    );
                }
                Err(error) => {
                    if let Some(row) = self.sessions.drafts.iter_mut().find(|row| row.id == id) {
                        *row = previous;
                    }
                    self.sessions.error = Some(error);
                }
            }
        }
        self.notify_session_rail(cx);
        self.notify_composer(cx);
        cx.notify();
    }

    pub(super) fn awaiting_draft_selection(&self) -> bool {
        self.sessions
            .draft_changes
            .values()
            .any(|change| change.resume_after_save.is_some() && change.is_current(self))
    }

    pub(super) fn showing_draft(&self, id: &str) -> bool {
        self.sessions.selected_draft.as_deref() == Some(id) && !self.snapshot.history_preview
    }

    // Resuming a saved draft reads its profile from storage. Wait for the edit even
    // when the user has left the draft and clicked it again before the write finished.
    pub(super) fn defer_draft_selection(&mut self, id: &str, restore_center: bool) -> bool {
        let current = self.showing_draft(id);
        let Some(change) = self.sessions.draft_changes.get_mut(id) else {
            return false;
        };
        change.intent = self.lifecycle.navigation_intent;
        change.sequence = self.lifecycle.switch_sequence;
        change.resume_after_save = (!current).then_some(restore_center);
        true
    }

    pub(super) fn finish_draft_save(
        &mut self,
        snapshot: DraftSession,
        revision: u64,
        result: DraftIdentity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let id = snapshot.id.clone();
        let outcome = if let Entry::Occupied(change) = self.sessions.draft_changes.entry(id.clone())
        {
            if change.get().revision != revision {
                // A superseded first save can still allocate the id needed by a rollback.
                if let Ok(identity) = result {
                    self.adopt_draft_identity(id, identity);
                }
                return Ok(());
            }
            let change = change.remove();
            let outcome = self.finish_draft_change(snapshot, change, result, window, cx);
            self.notify_composer(cx);
            cx.notify();
            outcome
        } else {
            self.finish_draft_allocation(snapshot, result)
        };

        if let Some(&session) = self.sessions.draft_session_ids.get(&id)
            && session > 0
        {
            if let Some(folder) = self.sessions.pending_folder_drafts.remove(&id) {
                self.assign_session_folder(session, Some(folder), cx);
            }
            if self.sessions.pending_draft_starts.remove(&id)
                && self.sessions.selected_draft.as_ref() == Some(&id)
                && self.composer.sessions.current_target() == draft_target(&id)
                && let Some(row) = self.sessions.drafts.iter().find(|row| row.id == id)
                && self.project.path == row.project
            {
                self.start_new_draft(&row.clone(), window, cx);
                self.notify_composer(cx);
            }
        }
        if let Err(error) = &outcome {
            self.sessions.error = Some(error.clone());
        }
        self.notify_session_rail(cx);
        outcome
    }

    fn finish_draft_allocation(
        &mut self,
        snapshot: DraftSession,
        result: DraftIdentity,
    ) -> Result<(), String> {
        let id = &snapshot.id;
        let latest = self.sessions.allocating_drafts.remove(id);
        match result {
            Ok(identity) => {
                let changed = latest.filter(|row| row != &snapshot);
                if self.sessions.pending_draft_starts.contains(id)
                    && let Some(latest) = changed.as_ref()
                {
                    return self.queue_draft_allocation(latest.clone());
                }
                self.adopt_draft_identity(id.clone(), identity);
                if let Some(mut latest) = changed
                    && self.sessions.draft_session_ids.get(id) == Some(&identity.get())
                {
                    latest.app_session_id = identity.get();
                    self.sessions.writer.save_draft(latest)?;
                }
            }
            Err(error) if latest.is_some() && self.sessions.pending_draft_saves.contains(id) => {
                return Err(error);
            }
            Err(_) => {}
        }
        Ok(())
    }

    fn finish_draft_change(
        &mut self,
        snapshot: DraftSession,
        mut change: DraftChange,
        result: DraftIdentity,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let id = &snapshot.id;
        let Some(row) = self.sessions.drafts.iter_mut().find(|row| &row.id == id) else {
            return Ok(());
        };
        if !row.can_change_project()
            || row.harness != snapshot.harness
            || row.profile_id != snapshot.profile_id
            || row.project != snapshot.project
        {
            return Ok(());
        }
        match result {
            Err(error) => {
                row.project = change.original.project;
                row.harness = change.original.harness;
                row.profile_id = change.original.profile_id;
                if row.app_session_id > 0 {
                    self.save_session_draft(id);
                }
                if change.first_send.is_some() {
                    cx.background_spawn(async move {
                        crate::app::composer::submissions::release_unused_worktree(
                            &snapshot.project,
                        );
                    })
                    .detach();
                }
                return Err(error);
            }
            Ok(identity) => {
                if row.app_session_id > 0 && row.app_session_id != identity.get() {
                    return Ok(());
                }
                change.original.app_session_id = identity.get();
                self.adopt_draft_identity(id.clone(), identity);
                self.remember_rail_projects([snapshot.project.clone()]);
                if !change.is_current(self) {
                    return Ok(());
                }
                if let Some(restore_center) = change.resume_after_save
                    && !self.showing_draft(id)
                {
                    self.resume_draft_restoring_center(
                        snapshot.id,
                        snapshot.project,
                        restore_center,
                        window,
                        cx,
                    );
                    return Ok(());
                }
                if self.editable_draft_id() != Some(id.as_str())
                    || self.project.pending_trust_command.as_ref().is_some_and(|command| {
                        !matches!(command, RuntimeCommand::NewSession { id: pending, .. } if pending == id)
                    })
                {
                    return Ok(());
                }
                if self.project.pending_trust_command.take().is_some() {
                    self.dismiss_project_trust(window, cx);
                }
                self.begin_navigation_from_draft(Some(change.original));
                if self.project.path != snapshot.project {
                    self.select_project_for_navigation(snapshot.project.clone(), cx);
                }
                self.remember_session_selection();
                if let Some(first) = change.first_send {
                    first.await_route(self, cx);
                }
                self.start_new_draft(&snapshot, window, cx);
            }
        }
        Ok(())
    }

    pub(in crate::app) fn available_projects(&self) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        available_projects(&self.project.registered, &self.project.path)
            .into_iter()
            .map(|p| self.project.default_for(&p).to_owned())
            .filter(|p| seen.insert(p.clone()))
            .collect()
    }

    pub(in crate::app) fn selected_draft_is_empty_and_unsubmitted(&self) -> bool {
        self.snapshot.conversation.items.is_empty()
            && self.sessions.selected_draft.as_ref().is_some_and(|id| {
                !self.sessions.submitted_drafts.contains_key(id)
                    && !has_pending_submission(
                        &self.composer.pending_submissions,
                        &draft_target(id),
                    )
            })
    }

    fn editable_draft_id(&self) -> Option<&str> {
        let id = self.sessions.selected_draft.as_deref()?;
        let target = draft_target(id);
        (self.composer.sessions.current_target() == target
            && !self.sessions.submitted_drafts.contains_key(id)
            && !has_pending_submission(&self.composer.pending_submissions, &target))
        .then_some(id)
    }

    pub(in crate::app) fn editable_draft_project(&self) -> Option<PathBuf> {
        let id = self.editable_draft_id()?;
        self.sessions
            .drafts
            .iter()
            .find(|draft| draft.id == id)
            .map_or_else(
                || Some(self.project.path.clone()),
                |draft| draft.can_change_project().then(|| draft.project.clone()),
            )
    }

    pub(in crate::app) fn active_harness_and_profile(&self) -> (Option<Backend>, Option<&str>) {
        if let Some(id) = self.sessions.selected_draft.as_deref()
            && let Some(draft) = self.sessions.drafts.iter().find(|draft| draft.id == id)
        {
            return (draft.harness, draft.profile_id.as_deref());
        }
        let catalog = &self.sessions.all;
        let selected = self.snapshot.selected_session.as_deref().and_then(|path| {
            if catalog.has_shared_path(path) {
                self.snapshot.catalog_row_at(catalog, path)
            } else {
                catalog.by_path(path)
            }
        });
        match selected {
            Some(row) => (Some(row.harness), row.profile_id.as_deref()),
            None => (self.snapshot.harness, self.snapshot.profile_id.as_deref()),
        }
    }

    pub(in crate::app) fn draft_profile_matches_runtime(&self) -> bool {
        self.active_harness_and_profile().1 == self.snapshot.profile_id.as_deref()
    }

    pub(in crate::app) fn active_harness(&self) -> Option<Backend> {
        self.active_harness_and_profile().0
    }

    pub(in crate::app) fn active_profile_id(&self) -> Option<String> {
        self.active_harness_and_profile().1.map(str::to_owned)
    }

    pub(in crate::app) fn editable_draft_harness(&self) -> Option<Option<Backend>> {
        let id = self.editable_draft_id()?;
        Some(
            self.sessions
                .drafts
                .iter()
                .find(|draft| draft.id == id)
                .map_or(self.snapshot.harness, |draft| draft.harness),
        )
    }

    pub(in crate::app) fn change_draft_harness(
        &mut self,
        harness: Backend,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.change_draft_harness_choice(harness, None, window, cx);
    }

    pub(in crate::app) fn change_draft_harness_profile(
        &mut self,
        harness: Backend,
        profile_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let profile = self.settings.harness_profiles.get(&profile_id);
        if !profile.is_ok_and(|profile| profile.backend == harness) {
            self.sessions.error = Some("Harness profile is unavailable".into());
            self.notify_session_rail(cx);
            return;
        }
        self.change_draft_harness_choice(harness, Some(profile_id), window, cx);
    }

    fn change_draft_harness_choice(
        &mut self,
        harness: Backend,
        profile_id: Option<String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.editable_draft_id().map(str::to_owned) else {
            return;
        };
        if self.project.pending_trust_command.as_ref().is_some_and(|command| {
                !matches!(command, RuntimeCommand::NewSession { id: pending, .. } if pending == &id)
            })
        {
            return;
        }
        if Self::harness_sign_in_required(harness, profile_id.as_deref()) {
            self.sessions.error =
                Some("Sign in in Settings → Connections before selecting this harness".into());
            self.notify_session_rail(cx);
            cx.notify();
            return;
        }
        if let Err(error) = self
            .sessions
            .writer
            .save_harness_preference(harness, profile_id.clone())
        {
            self.sessions.error = Some(error);
            self.notify_session_rail(cx);
            cx.notify();
            return;
        }
        self.sessions.preferred_harness = Some(harness);
        self.sessions.preferred_profile_id = profile_id.clone();
        let draft = self.materialize_selected_draft(&id);
        let previous = draft.clone();
        let changed = match profile_id {
            Some(profile_id) => draft.change_profile(harness, profile_id),
            None => draft.change_harness(Some(harness)),
        };
        if !changed {
            self.engage_current_draft();
            return;
        }
        self.save_draft_change(previous, cx);
    }

    fn materialize_selected_draft(&mut self, id: &str) -> &mut DraftSession {
        sync_materialized_draft(
            &mut self.sessions.drafts,
            id,
            self.sessions
                .draft_session_ids
                .get(id)
                .copied()
                .unwrap_or_default(),
            &self.project.path,
            self.snapshot.harness,
        );
        self.sessions
            .drafts
            .iter_mut()
            .find(|draft| draft.id == id)
            .expect("selected draft was materialized")
    }

    pub(in crate::app) fn change_draft_project(
        &mut self,
        project: PathBuf,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project.pending_trust_command.is_some() {
            return;
        }
        let Some(id) = self.editable_draft_id().map(str::to_owned) else {
            return;
        };
        let draft = self.materialize_selected_draft(&id);
        let previous = draft.clone();
        if draft.change_project(project) {
            self.save_draft_change(previous, cx);
        }
    }

    pub(in crate::app) fn engage_current_draft(&mut self) {
        let Some(id) = self.editable_draft_id() else {
            return;
        };
        if !self.sessions.allocating_drafts.contains_key(id)
            && !self.sessions.draft_changes.contains_key(id)
            && self
                .sessions
                .drafts
                .iter()
                .any(|draft| draft.id == id && draft.app_session_id <= 0)
        {
            let id = id.to_owned();
            self.save_session_draft(&id);
        }
    }

    pub(in crate::app) fn sync_drafts_before_quit(&mut self, target: &str) -> bool {
        if !self.sync_draft_before_leaving(target) {
            return false;
        }
        for id in self.sessions.pending_draft_saves.clone() {
            if !self.sessions.submitted_drafts.contains_key(&id) && !self.save_session_draft(&id) {
                return false;
            }
        }
        true
    }

    pub(in crate::app) fn park_current_draft(&mut self, target: &str) {
        self.sync_draft_before_leaving(target);
    }

    fn sync_draft_before_leaving(&mut self, target: &str) -> bool {
        let Some(id) = self.sessions.selected_draft.as_deref() else {
            return true;
        };
        let id = id.to_owned();
        let id = id.as_str();
        if self.sessions.pending_draft_starts.contains(id)
            || target != draft_target(id)
            || self.sessions.submitted_drafts.contains_key(id)
            || has_pending_submission(&self.composer.pending_submissions, target)
        {
            return true;
        }
        let has_content =
            !self.composer.sessions.current().text.is_empty() || self.has_composer_attachments();
        if !has_content
            && !self.sessions.pending_draft_saves.contains(id)
            && self
                .sessions
                .drafts
                .iter()
                .any(|draft| draft.id == id && draft.app_session_id <= 0)
        {
            self.sessions.drafts.retain(|draft| draft.id != id);
            self.sessions.draft_session_ids.remove(id);
            self.sessions.selected_draft = None;
            self.composer.sessions.remove(target);
            self.composer.files.remove(target);
            self.workspace.session_surfaces.remove(target);
            self.workspace.editor.session_tabs.remove(target);
            return true;
        }
        let app_session_id = self
            .sessions
            .draft_session_ids
            .get(id)
            .copied()
            .or_else(|| {
                self.sessions
                    .drafts
                    .iter()
                    .find(|draft| draft.id == id)
                    .map(|draft| draft.app_session_id)
            })
            .unwrap_or_default();
        let changed = sync_materialized_draft(
            &mut self.sessions.drafts,
            id,
            app_session_id,
            &self.project.path,
            self.snapshot.harness,
        );
        if changed || app_session_id <= 0 || self.sessions.pending_draft_saves.contains(id) {
            return self.save_session_draft(id);
        }
        true
    }

    fn draft_status_path<'a>(&'a self, draft: &'a DraftSession) -> Option<&'a std::path::Path> {
        self.sessions
            .all
            .by_app_id(draft.app_session_id)
            .map(|row| row.path.as_path())
            .or(draft.session_path.as_deref())
            .or_else(|| {
                self.sessions
                    .submitted_drafts
                    .get(&draft.id)
                    .and_then(Option::as_deref)
            })
    }

    pub(in crate::app) fn draft_rail_status(&self, draft: &DraftSession) -> RunStatus {
        let statuses = &self.activity.run_statuses;
        if let Some(path) = self.draft_status_path(draft)
            && self.sessions.all.has_shared_path(path)
        {
            return statuses
                .get(&draft_target(&draft.id))
                .copied()
                .or_else(|| {
                    self.bound_draft_row(&self.sessions.all, &draft.id, path)
                        .map(|row| self.rail_row_status(row, false))
                })
                .unwrap_or_else(|| {
                    if self.can_archive_draft(draft) {
                        RunStatus::Done
                    } else {
                        RunStatus::Draft
                    }
                });
        }
        resolved_draft_status(&draft.id, &self.sessions.submitted_drafts, statuses)
    }

    pub(super) fn can_archive_draft(&self, draft: &DraftSession) -> bool {
        draft.submitted || {
            let target = draft_target(&draft.id);
            self.composer
                .pending_submissions
                .values()
                .any(|send| send.submitted_target == target && send.result.is_none())
        }
    }

    pub(in crate::app) fn request_draft_archive(
        &mut self,
        id: String,
        archived: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.sessions.drafts.iter().position(|draft| draft.id == id) else {
            return;
        };
        let draft = &self.sessions.drafts[index];
        let previous = draft.archived;
        if previous == archived || (archived && !self.can_archive_draft(draft)) {
            return;
        }
        if archived {
            let actor = draft_target(&id);
            let path = self.draft_status_path(draft);
            let row =
                path.and_then(|path| self.bound_draft_row(&self.sessions.all, &draft.id, path));
            let active = super::activity::status_has_active_work(&self.draft_rail_status(draft))
                || has_pending_submission(&self.composer.pending_submissions, &actor)
                || (self.sessions.selected_draft.as_deref() == Some(&id)
                    && self.snapshot.selected_session.is_none()
                    && self.snapshot.live_session.is_none()
                    && super::activity::snapshot_has_active_work(&self.snapshot))
                || path
                    .filter(|path| row.is_some() || !self.sessions.all.has_shared_path(path))
                    .is_some_and(|path| {
                        super::activity::session_row_family_has_active_work(
                            &self.sessions.all,
                            row,
                            path,
                            &self.activity.run_statuses,
                            &self.activity.agents,
                            &self.snapshot,
                            &self.composer.pending_submissions,
                        )
                    });
            if active {
                self.confirm_archive(
                    super::archive::ArchiveConfirmationTarget::Draft(draft.clone()),
                    window,
                    cx,
                );
                return;
            }
        }
        let target = crate::sessions::AppSessionId::new(draft.app_session_id)
            .map(crate::runtime::ArchiveTarget::App)
            .unwrap_or_else(|| crate::runtime::ArchiveTarget::Draft(id));
        let mut snapshot = draft.clone();
        if let Some(confirmed) = self.sessions.archive_writes.confirmed(&target) {
            snapshot.archived = confirmed;
        }
        match self.sessions.writer.save_draft_with_identity(snapshot) {
            Ok(receipt) => self.queue_archive(target, previous, archived, Some(receipt), cx),
            Err(error) => {
                self.sessions.error = Some(error);
                self.notify_session_rail(cx);
            }
        }
    }

    pub(in crate::app) fn begin_draft_submission(&mut self, target: &str) {
        let Some(id) = draft_id(target) else {
            return;
        };
        self.materialize_selected_draft(id);
        self.activity
            .run_statuses
            .insert(target.to_owned(), RunStatus::Working);
    }

    pub(in crate::app) fn confirm_draft_submission(&mut self, id: &str, title: Option<&str>) {
        if let Some(draft) = self.sessions.drafts.iter_mut().find(|draft| draft.id == id) {
            draft.submitted = true;
            if draft.title.is_none() {
                draft.title = title.map(str::to_owned);
            }
            self.sessions
                .submitted_drafts
                .entry(id.to_owned())
                .or_default();
        }
    }

    pub(in crate::app) fn record_draft_submission(
        &mut self,
        target: &str,
        accepted: bool,
        session: Option<PathBuf>,
    ) {
        if !draft_id(target).is_some_and(|id| self.sessions.drafts.iter().any(|row| row.id == id)) {
            return;
        }
        let session = session.map(|path| normalize_session_path(&path));
        let Some(id) = establish_submission(
            &mut self.sessions.submitted_drafts,
            target,
            accepted,
            session,
        ) else {
            return;
        };
        let association = self.sessions.submitted_drafts.get(&id).cloned().flatten();
        if update_persisted_submission(&mut self.sessions.drafts, &id, association.as_deref()) {
            self.save_session_draft(&id);
        }
        if let Some(path) = association {
            self.canonicalize_draft_status(&id, &path);
        }
    }

    pub(in crate::app) fn record_session_status(
        &mut self,
        target: String,
        session: Option<PathBuf>,
        mut status: RunStatus,
        detail: Option<&Arc<str>>,
        record: Option<&crate::agent_activity::SessionStatusRecord>,
    ) {
        let record_row = record.and_then(|record| record.resolve(&self.sessions.all));
        let record_key = record.map(|record| {
            record_row.map_or_else(|| record.status_key(), super::status::record_status_key)
        });
        if status == RunStatus::Done
            && self
                .activity
                .run_statuses
                .get(record_key.as_ref().unwrap_or(&target))
                .is_some_and(|status| *status == RunStatus::Failed)
        {
            return;
        }
        let session = session.map(|path| normalize_session_path(&path));
        let unique_owner = record_row.is_some_and(|row| {
            session.as_ref() == Some(&row.path) && !self.sessions.all.has_shared_path(&row.path)
        });
        if status == RunStatus::Working
            && session.is_some()
            && has_pending_submission(&self.composer.pending_submissions, &target)
        {
            establish_submission(
                &mut self.sessions.submitted_drafts,
                &target,
                true,
                session.clone(),
            );
        }
        let associated_path = fill_session_association(
            &mut self.sessions.submitted_drafts,
            &target,
            session.as_deref(),
        );
        let status_path = associated_path.as_deref().or(session.as_deref());
        let shared = status_path.is_some_and(|path| self.sessions.all.has_shared_path(path));
        let pending_owner = if shared && crate::sessions::session_path(&target).is_some() {
            record_key.as_ref().unwrap_or(&target)
        } else {
            &target
        };
        if preserve_submission_working_status(
            pending_owner,
            status_path.filter(|_| !shared),
            &status,
            &self.composer.pending_submissions,
            &self.activity.run_statuses,
        ) {
            status = RunStatus::Working;
        }
        if let Some(id) = draft_id(&target)
            && self.sessions.submitted_drafts.contains_key(id)
            && update_persisted_submission(
                &mut self.sessions.drafts,
                id,
                associated_path.as_deref(),
            )
        {
            self.save_session_draft(id);
        }

        if let Some(record_key) = record_key {
            let recent = self.store_run_status(record_key.clone(), status, detail, false);
            let path_alias = session.as_deref().map(session_target);
            if unique_owner && let Some(alias) = &path_alias {
                self.store_run_status(alias.clone(), status, detail, recent);
            } else if let Some(alias) = &path_alias
                && shared
            {
                self.clear_run_status(alias);
            }
            if target != record_key && path_alias.as_ref() != Some(&target) {
                if draft_id(&target).is_some() && unique_owner {
                    self.clear_run_status(&target);
                } else {
                    self.store_run_status(target, status, detail, recent);
                }
            }
            return;
        }

        if let Some(path) = associated_path.or_else(|| {
            draft_id(&target)
                .and(session.as_deref())
                .map(std::path::Path::to_path_buf)
        }) {
            let id = draft_id(&target);
            let record = id
                .and_then(|id| self.bound_draft_row(&self.sessions.all, id, &path))
                .map(super::status::record_status_key);
            let waiting_for_owner = record.is_none()
                && id.is_some_and(|id| self.sessions.drafts.iter().any(|draft| draft.id == id));
            if waiting_for_owner || self.sessions.all.has_shared_path(&path) {
                let recent = self.record_run_status(target, status, detail, false);
                if let Some(record) = record {
                    self.record_run_status(record, status, detail, recent);
                }
                return;
            }
            self.clear_run_status(&target);
            self.record_run_status(session_target(&path), status, detail, false);
            return;
        }

        let path_target = session.as_deref().map(session_target);
        if let Some(path) = session.as_deref()
            && self.sessions.all.has_shared_path(path)
        {
            if status == RunStatus::Stopped && path_target.as_ref() == Some(&target) {
                let records: Vec<_> = self
                    .sessions
                    .all
                    .at_path(path)
                    .map(super::status::record_status_key)
                    .collect();
                for key in records {
                    self.record_run_status(key, status, detail, false);
                }
            }
            if let Some(alias) = &path_target {
                self.clear_run_status(alias);
            }
            if path_target.as_ref() != Some(&target) {
                self.record_run_status(target, status, detail, false);
            }
            return;
        }
        let same_owner = session
            .as_deref()
            .and_then(|path| self.sessions.all.by_path(path))
            .is_none_or(|row| {
                crate::sessions::AppSessionId::from_key(&target)
                    .is_none_or(|id| row.app_session_id == id.get())
            });
        let alias = path_target.filter(|alias| alias != &target && same_owner);
        let recent = self.record_run_status(target, status, detail, false);
        if let Some(alias) = alias {
            self.record_run_status(alias, status, detail, recent);
        }
    }

    #[must_use = "draft promotion must invalidate the session rail"]
    pub(in crate::app) fn reconcile_submitted_drafts(&mut self, cx: &mut Context<Self>) -> bool {
        self.promote_submitted_drafts(None, cx)
    }

    pub(super) fn promote_submitted_drafts(
        &mut self,
        opening: Option<&crate::sessions::SessionKey>,
        cx: &mut Context<Self>,
    ) -> bool {
        let promotions: Vec<_> = self
            .sessions
            .submitted_drafts
            .iter()
            .filter_map(|(id, path)| {
                let path = path.as_ref()?;
                let row = match opening {
                    Some(key) => self
                        .bound_draft_row(&self.sessions.all, id, path)
                        .filter(|row| row.catalog_key() == *key),
                    None => self.bound_draft_row(&self.sessions.visible, id, path),
                }?;
                Some((
                    id.clone(),
                    path.clone(),
                    crate::sessions::session_buffer(row.harness, path),
                ))
            })
            .collect();
        let promoted = !promotions.is_empty();
        for (id, path, buffer) in promotions {
            self.promote_draft(&id, &path, buffer, cx);
        }
        promoted
    }

    pub(in crate::app) fn bound_draft_buffer(
        &self,
        id: &str,
        path: &std::path::Path,
    ) -> Option<String> {
        self.bound_draft_row(&self.sessions.all, id, path)
            .map(|row| crate::sessions::session_buffer(row.harness, path))
    }

    fn promote_draft(
        &mut self,
        id: &str,
        path: &std::path::Path,
        session_key: String,
        cx: &mut Context<Self>,
    ) {
        self.capture_composer_session(cx);
        let draft_key = draft_target(id);
        self.composer
            .sessions
            .promote(&draft_key, session_key.clone());
        self.promote_center_surface(
            &draft_key,
            crate::sessions::composer_command_target(&session_key),
        );
        self.promote_composer_files(&draft_key, &session_key);
        for pending in self.composer.pending_submissions.values_mut() {
            if pending.submitted_target == draft_key {
                pending.submitted_target.clone_from(&session_key);
            }
        }
        self.canonicalize_draft_status(id, path);
        if self.sessions.selected_draft.as_deref() == Some(id) && self.awaiting_selection_snapshot()
        {
            self.lifecycle.requested_session_key = self
                .bound_draft_row(&self.sessions.all, id, path)
                .map(crate::sessions::SessionSummary::catalog_key);
            self.lifecycle
                .pending_session_switch
                .get_or_insert_with(|| {
                    (
                        path.to_owned(),
                        crate::app::infrastructure::performance::Timing::new(
                            "switch.session_total",
                        ),
                    )
                });
            self.lifecycle.awaiting_draft_snapshot = None;
        }
        self.sessions.submitted_drafts.remove(id);
        self.sessions.draft_session_ids.remove(id);
        self.sessions.pending_draft_saves.remove(id);
        if self
            .sessions
            .drafts
            .iter()
            .any(|draft| draft.id == id && draft.archived)
        {
            self.notify_archived_session_rail(cx);
        }
        self.sessions.drafts.retain(|draft| draft.id != id);
        clear_promoted_selection(&mut self.sessions.selected_draft, id);
        self.remove_session_draft(id);
    }

    pub(in crate::app) fn promote_composer_files(&mut self, from: &str, to: &str) {
        if let Some(files) = self.composer.files.remove(from) {
            self.composer
                .files
                .entry(to.to_owned())
                .or_default()
                .extend(files);
        }
    }

    fn canonicalize_draft_status(&mut self, id: &str, path: &std::path::Path) {
        let catalog = &self.sessions.all;
        let Some(row) = self.bound_draft_row(catalog, id, path) else {
            return;
        };
        let shared = catalog.has_shared_path(path);
        let record = super::status::record_status_key(row);
        let destination = if shared {
            record.clone()
        } else {
            session_target(path)
        };
        transfer_draft_status(
            &mut self.activity.run_statuses,
            &mut self.activity.status_details,
            &mut self.activity.recent_completions,
            id,
            destination.clone(),
        );
        if !shared && let Some(status) = self.activity.run_statuses.get(&destination).copied() {
            let recent = self.activity.recent_completions.contains_key(&destination);
            let detail = self.activity.status_details.get(&destination).cloned();
            self.record_run_status(record, status, detail.as_ref(), recent);
        }
    }
}

fn available_projects(registered: &[PathBuf], current: &std::path::Path) -> Vec<PathBuf> {
    let mut available = registered.to_vec();
    projects::add_unique(&mut available, current.to_path_buf());
    if let Some(index) = available.iter().position(|project| project == current) {
        available.swap(0, index);
    }
    available
}

fn draft_id(target: &str) -> Option<&str> {
    target.strip_prefix("draft:").filter(|id| !id.is_empty())
}

fn clear_promoted_selection(selected_draft: &mut Option<String>, promoted_id: &str) {
    if selected_draft.as_deref() == Some(promoted_id) {
        *selected_draft = None;
    }
}

fn preserve_submission_working_status(
    target: &str,
    session: Option<&std::path::Path>,
    status: &RunStatus,
    pending: &HashMap<String, PendingSubmission>,
    statuses: &HashMap<String, RunStatus>,
) -> bool {
    if *status != RunStatus::Done {
        return false;
    }
    let session_key = session.map(session_target);
    statuses
        .get(target)
        .or_else(|| session_key.as_ref().and_then(|key| statuses.get(key)))
        .is_some_and(|previous| *previous == RunStatus::Working)
        && pending.values().any(|submission| {
            submission.result.is_none()
                && submission.mode == crate::protocol::PromptMode::Normal
                && (crate::sessions::composer_command_target(&submission.submitted_target)
                    == target
                    || Some(crate::sessions::composer_command_target(
                        &submission.submitted_target,
                    )) == session_key.as_deref())
        })
}

fn transfer_draft_status(
    run_statuses: &mut HashMap<String, RunStatus>,
    details: &mut HashMap<String, Arc<str>>,
    recent_completions: &mut HashMap<String, std::time::Instant>,
    id: &str,
    session_key: String,
) {
    let draft_key = draft_target(id);
    let detail = details.remove(&draft_key);
    let draft_status = run_statuses.remove(&draft_key);
    let draft_completion = recent_completions.remove(&draft_key);
    if !run_statuses.contains_key(&session_key)
        && let Some(status) = draft_status
    {
        if let Some(detail) = detail {
            details.insert(session_key.clone(), detail);
        }
        run_statuses.insert(session_key.clone(), status);
    }
    if !recent_completions.contains_key(&session_key)
        && let Some(completed) = draft_completion
    {
        recent_completions.insert(session_key, completed);
    }
}

pub(in crate::app) fn resolved_draft_status(
    id: &str,
    submitted_drafts: &HashMap<String, Option<PathBuf>>,
    run_statuses: &HashMap<String, RunStatus>,
) -> RunStatus {
    if let Some(status) = run_statuses.get(&draft_target(id)) {
        return *status;
    }
    if let Some(Some(path)) = submitted_drafts.get(id)
        && let Some(status) = run_statuses.get(&session_target(path))
    {
        return *status;
    }
    if submitted_drafts.contains_key(id) {
        RunStatus::Working
    } else {
        RunStatus::Draft
    }
}

#[cfg(test)]
#[path = "drafts_tests.rs"]
mod tests;
