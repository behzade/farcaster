use super::*;
use crate::app::composer::submissions::ComposerSubmit;

pub(super) struct BootstrapSubscriptions {
    pub(super) composer: Subscription,
    pub(super) search: Subscription,
    pub(super) session_title: Subscription,
    pub(super) network_proxy: Subscription,
    pub(super) editor_command: Subscription,
    pub(super) window_placement: Subscription,
}

pub(super) fn create(
    inputs: &inputs::BootstrapInputs,
    window: &mut Window,
    cx: &mut Context<FarcasterApp>,
) -> BootstrapSubscriptions {
    cx.on_app_quit(|this, cx| {
        this.flush_theme_save();
        this.capture_composer_session(cx);
        let target = this.composer.sessions.current_target().to_owned();
        this.sync_drafts_before_quit(&target);
        this.remember_session_selection();
        let flush = this.sessions.writer.flush();
        let composer_flush = this.composer.sessions.flush();
        let pending = pending_shutdown_drafts(this);
        let executor = cx.background_executor().clone();
        async move {
            let (session, composer) = futures::join!(flush, composer_flush);
            let mut result = session.and(composer);
            if let Some(save) = pending {
                result = result.and(executor.spawn(async move { save() }).await);
            }
            if let Err(error) = result {
                zlog::error!("Session state could not be saved during shutdown: {error}");
            }
        }
    })
    .detach();
    let composer = subscribe_composer(&inputs.composer, window, cx);
    let search = cx.subscribe_in(
        &inputs.search,
        window,
        |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.update_session_filter(cx);
            } else if matches!(event, InputEvent::PressEnter { .. })
                && !this.navigation.session_filter.is_empty()
            {
                this.open_picker(crate::app::PickerScope::History, window, cx);
            }
        },
    );
    let session_title = cx.subscribe_in(
        &inputs.session_title,
        window,
        |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => {
                this.commit_session_title_edit(window, cx);
            }
            InputEvent::Change | InputEvent::Focus => {}
        },
    );
    let window_placement = launch::observe_window_placement(window, cx);
    let network_proxy = cx.subscribe_in(
        &inputs.network_proxy,
        window,
        |this, _, event: &InputEvent, _, cx| {
            if this.overlays.view.settings {
                match event {
                    InputEvent::Change => this.schedule_settings_proxy_save(cx),
                    InputEvent::Blur | InputEvent::PressEnter { .. }
                        if this.settings.proxy_save.is_some() =>
                    {
                        this.save_settings_proxy(cx)
                    }
                    _ => {}
                }
            }
        },
    );

    let editor_command = cx.subscribe_in(
        &inputs.editor_command,
        window,
        |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                this.save_editor_command(cx);
            }
        },
    );

    BootstrapSubscriptions {
        composer,
        search,
        session_title,
        network_proxy,
        editor_command,
        window_placement,
    }
}

// Direct system shutdown drops the window before it polls the quit future.
// The receipt observer can no longer resave buffers that raced id allocation.
pub(super) fn pending_shutdown_drafts(
    app: &FarcasterApp,
) -> Option<impl FnOnce() -> Result<(), String> + Send + use<>> {
    let pending = app
        .sessions
        .drafts
        .iter()
        .filter(|row| {
            row.app_session_id <= 0
                && app.sessions.pending_draft_saves.contains(&row.id)
                && !app.sessions.submitted_drafts.contains_key(&row.id)
        })
        .map(|row| {
            let key = crate::sessions::draft_target(&row.id);
            let selected = app.composer.sessions.current_target() == key;
            (
                row.clone(),
                app.composer.sessions.buffer_record(&key),
                app.sessions.pending_folder_drafts.get(&row.id).copied(),
                selected,
            )
        })
        .collect::<Vec<_>>();
    let folders = pending
        .iter()
        .any(|(_, _, folder, _)| folder.is_some())
        .then(|| app.sessions.folders.clone());
    (!pending.is_empty()).then_some(move || {
        persistence::shared()?.with(|store| {
            let mut changes = crate::storage::SessionStateChanges {
                folders,
                ..Default::default()
            };
            // Shutdown won't retry. Keep each saved draft's folder and selection
            // even if another draft or its text could not be saved.
            let mut errors = Vec::new();
            for (draft, record, folder, selected) in pending {
                let project = draft.project.clone();
                let id = match store.save_draft_with_identity(draft) {
                    Ok(id) => id,
                    Err(error) => {
                        errors.push(error);
                        continue;
                    }
                };
                if let Some(record) = record
                    && let Err(error) = store.save_composer_session(&record)
                {
                    errors.push(error);
                }
                if let (Some(folder), Some(folders)) = (folder, &mut changes.folders) {
                    folders.assign(id.get(), Some(folder));
                }
                if selected {
                    changes.selected_sessions.insert(project, Some(id.get()));
                }
            }
            if !changes.is_empty()
                && let Err(error) = store.save_session_changes(&changes)
            {
                errors.push(error);
            }
            if errors.is_empty() {
                Ok(())
            } else {
                Err(errors.join("\n"))
            }
        })
    })
}

fn subscribe_composer(
    composer: &Entity<EditorState>,
    window: &mut Window,
    cx: &mut Context<FarcasterApp>,
) -> Subscription {
    cx.subscribe_in(
        composer,
        window,
        |this, state, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                this.views.composer.update(cx, |view, _| {
                    view.reset_suggestion_selection();
                });
                this.composer.sessions.exit_history();
                let snapshot = input_snapshot(state.read(cx));
                let has_mention =
                    file_mentions::query_at_cursor(&snapshot.text, snapshot.cursor).is_some();
                this.capture_composer_edit(snapshot, cx);
                if has_mention {
                    this.request_composer_project_files(cx);
                }
                this.notify_composer(cx);
            }
            InputEvent::Blur => {
                this.composer
                    .sessions
                    .capture_current(input_snapshot(state.read(cx)));
            }
            InputEvent::PressEnter {
                shift: false,
                secondary,
            } => {
                if !this.accept_composer_completion(window, cx) {
                    let action = if *secondary {
                        ComposerSubmit::SendAndAdvance
                    } else {
                        ComposerSubmit::Send
                    };
                    this.submit_composer(action, window, cx);
                }
            }
            InputEvent::PressEnter { .. } | InputEvent::Focus => {}
        },
    )
}
