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
        async move {
            let (session, composer) = futures::join!(flush, composer_flush);
            if let Err(error) = session.and(composer) {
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
