use super::*;

mod inputs;
#[cfg(test)]
pub(in crate::app) use inputs::composer_input;
mod persisted;
mod regions;
mod subscriptions;
mod tasks;

#[cfg(test)]
#[path = "bootstrap_tests.rs"]
mod tests;

fn warm_recent_history(
    sessions: &[SessionSummary],
    project: &Path,
    mut config: crate::agents::AgentLaunchConfig,
) -> Option<std::thread::JoinHandle<Result<bool, String>>> {
    let session = crate::sessions::root_sessions(sessions)
        .into_iter()
        .filter(|session| !session.archived)
        .max_by_key(|session| (session.project == project, session.modified))?;
    let path = session.path.clone();
    let harness = session.harness;
    config.profile_id = session.profile_id.clone();
    let project = session.project.clone();
    std::thread::Builder::new()
        .name("farcaster-history-warm".into())
        .spawn(move || {
            let _timing =
                crate::app::infrastructure::performance::Timing::new("app.warm_recent_history");
            crate::agents::warm_session_history_for_profile(&config, harness, &path, &project)
        })
        .ok()
}

impl FarcasterApp {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        project: PathBuf,
        agent_launch: crate::agents::AgentLaunchConfig,
        repository_execution_allowed: bool,
        workgraph_updates: async_channel::Receiver<()>,
        worker_updates: async_channel::Receiver<crate::agents::WorkerPoolUpdate>,
        notice_board: mcp_server::NoticeBoard,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let _startup_timing =
            crate::app::infrastructure::performance::StartupTiming::always("app.start");
        let persisted = persisted::load(&project, agent_launch.app_proxy.clone(), cx);
        let harness_profiles = agent_launch.profiles.clone();

        let runtime_timing =
            crate::app::infrastructure::performance::StartupTiming::new("app.spawn_runtime");
        let runtime = RuntimeHandle::spawn_with_catalog(
            project.clone(),
            persisted.initial_draft.clone(),
            persisted
                .initial_session
                .as_ref()
                .map(SessionSummary::target),
            agent_launch,
            runtime_host::host(cx.background_executor().clone()),
            persisted.initial_catalog.clone(),
        );
        drop(runtime_timing);

        let mut app = Self::from_bootstrap_state(
            project,
            repository_execution_allowed,
            workgraph_updates,
            worker_updates,
            notice_board,
            persisted,
            runtime,
            harness_profiles,
            window,
            cx,
        );
        app.sync_working_sessions();
        app.warm_repository_observations(cx);
        app.restore_mobile_sessions(cx);
        app.check_session_store_migrations(window, cx);
        app
    }

    #[cfg(test)]
    pub(crate) fn new_offline_for_test(
        project: PathBuf,
        runtime: RuntimeHandle,
        workgraph_updates: async_channel::Receiver<()>,
        worker_updates: async_channel::Receiver<crate::agents::WorkerPoolUpdate>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let draft_id = format!("offline-test-{}", uuid::Uuid::new_v4().simple());
        let draft = sessions::DraftSession::with_id(
            Some(crate::agents::Backend::Pi),
            draft_id.clone(),
            project.clone(),
        );
        let persisted = persisted::PersistedState {
            projects: projects::ProjectList {
                projects: vec![project.clone()],
                ..Default::default()
            },
            initial_draft: draft.clone(),
            initial_session: None,
            initial_catalog: persisted::initial_catalog(),
            drafts: vec![draft],
            error: None,
            session_order: Default::default(),
            session_folders: Default::default(),
            preferred_harness: Some(crate::agents::Backend::Pi),
            preferred_profile_id: None,
            draft_session_ids: HashMap::new(),
            composer_sessions: ComposerSessions::for_test(draft_target(&draft_id)),
            submitted_drafts: HashMap::new(),
            saved_proxy: None,
            expand_transcript_folders: false,
            voice_enabled: true,
            voice_shortcut: None,
            group_sessions_by_project: false,
            editor_choice: Default::default(),
            editor_command: String::new(),
            theme_css: None,
            active_theme: None,
            font_families: Ok(Default::default()),
            panel_layout: Default::default(),
            theme_error: None,
            dismissed_store_migrations: Default::default(),
        };
        Self::from_bootstrap_state(
            project,
            false,
            workgraph_updates,
            worker_updates,
            mcp_server::NoticeBoard::default(),
            persisted,
            runtime,
            std::sync::Arc::new(crate::agents::HarnessProfiles::default()),
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn from_bootstrap_state(
        project: PathBuf,
        repository_execution_allowed: bool,
        workgraph_updates: async_channel::Receiver<()>,
        worker_updates: async_channel::Receiver<crate::agents::WorkerPoolUpdate>,
        notice_board: mcp_server::NoticeBoard,
        persisted: persisted::PersistedState,
        runtime: RuntimeHandle,
        harness_profiles: std::sync::Arc<crate::agents::HarnessProfiles>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let fonts = workspace::font_settings::FontSettings::new(persisted.font_families, cx);
        let inputs = inputs::create(
            &persisted.composer_sessions,
            persisted.saved_proxy.as_deref(),
            &persisted.editor_command,
            window,
            cx,
        );
        let subscriptions = subscriptions::create(&inputs, window, cx);
        let tasks = tasks::spawn(
            &runtime,
            workgraph_updates,
            worker_updates,
            notice_board.updates(),
            window.window_handle(),
            cx,
        );
        let performance = tasks::start_performance_monitor(window, cx);
        let regions = regions::create(&project, window, cx);

        let repository_timing = crate::app::infrastructure::performance::StartupTiming::new(
            "app.load_repository_state",
        );
        let repository =
            repository::RepositoryState::load(project.clone(), repository_execution_allowed);
        drop(repository_timing);

        let composer_files = composer::attachments::restore(&persisted.composer_sessions);

        let remembered_catalog = persisted.initial_catalog.unwrap_or_default();
        let _ = warm_recent_history(
            &remembered_catalog,
            &project,
            crate::agents::AgentLaunchConfig {
                profiles: harness_profiles.clone(),
                app_proxy: persisted.saved_proxy.clone(),
                ..Default::default()
            },
        );

        let mut this = Self {
            mobile_sessions: mobile_sessions::MobileSessions::for_window(window.window_handle()),
            runtime,
            accounts: Arc::default(),
            snapshot: Arc::new(RuntimeSnapshot {
                status: "Starting".into(),
                project: project.clone(),
                selected_session: persisted
                    .initial_session
                    .as_ref()
                    .map(|session| session.path.clone()),
                ..RuntimeSnapshot::default()
            }),
            runtime_generation: 0,
            project: project::ProjectState {
                panel: project::ProjectPanel::new(window, cx),
                catalog: Default::default(),
                remote_ids: Default::default(),
                defaults: Default::default(),
                names: Default::default(),
                launch: None,
                launch_task: None,
                loading_defaults: Default::default(),
                saving_location: false,
                preparing: None,
                first_send: None,
                path: project.clone(),
                registered: persisted.projects.projects,
                excluded: persisted.projects.excluded_projects,
                repository,
                navigation_trust: None,
                trust_display: None,
                trust_display_task: None,
                trust_error: None,
                trust_project: None,
                trust_backend: None,
                pending_trust_command: None,
                pending_trust_action: None,
            },
            sessions: session::SessionState {
                writer: session::state_writer::SessionStateWriter::new(cx),
                visible: remembered_catalog.clone().into(),
                all: remembered_catalog.into(),
                order: persisted.session_order,
                folders: persisted.session_folders,
                folder_moves: HashMap::new(),
                collapsed_projects: HashSet::new(),
                editing_folder: None,
                drop_target: None,
                group_drop_target: None,
                drafts: persisted.drafts,
                draft_session_ids: persisted.draft_session_ids,
                draft_receipts: session::state_writer::observe_draft_receipts(window, cx),
                allocating_drafts: HashMap::new(),
                draft_changes: HashMap::new(),
                pending_draft_starts: HashSet::new(),
                pending_draft_saves: HashSet::new(),
                pending_folder_drafts: HashMap::new(),
                selected_draft: persisted
                    .initial_session
                    .is_none()
                    .then_some(persisted.initial_draft.id),
                preferred_harness: persisted.preferred_harness,
                preferred_profile_id: persisted.preferred_profile_id,
                submitted_drafts: persisted.submitted_drafts,
                error: persisted.error,
                project_filter: None,
                status_filter: None,
                generation: 0,
                title_input: inputs.session_title,
                editing_title: None,
                pending_titles: Default::default(),
                pending_title_focus: false,
                archive_writes: Default::default(),
                pending_archive: None,
                deleting_folders: HashMap::new(),
                pending_delete: None,
                pending_move: None,
                import: None,
                import_generation: 0,
                store_migration: None,
                available_store_migrations: Vec::new(),
                dismissed_store_migrations: persisted.dismissed_store_migrations,
                store_migration_task: None,
                archived_expanded: persisted.panel_layout.archived_expanded,
                _title_subscription: subscriptions.session_title,
            },
            activity: session::ActivityState {
                agents: HashMap::new(),
                row_focus: HashMap::new(),
                background_jobs: Vec::new(),
                run_statuses: HashMap::new(),
                working_sessions: Vec::new(),
                status_details: HashMap::new(),
                recent_completions: HashMap::new(),
                recent_completion_expiries: HashMap::new(),
                system_notification_targets: HashMap::new(),
            },
            composer: composer::ComposerState {
                input: inputs.composer,
                decorations: inputs.composer_decorations,
                project_files: Vec::new(),
                project_files_error: None,
                project_files_project: None,
                project_files_loading: None,
                sessions: persisted.composer_sessions,
                history: Default::default(),
                files: composer_files,
                focus: inputs.composer_focus,
                pending_restore: None,
                pending_submissions: HashMap::new(),
                pending_advance: None,
                _subscription: subscriptions.composer,
            },
            navigation: navigation::NavigationState {
                picker: None,
                pending_model_access: None,
                picker_return_focus: None,
                search: inputs.search,
                message_hit: None,
                session_filter: String::new(),
                session_filter_edited: false,
                search_focus: inputs.search_focus,
                chat: ui::navigation::ChatNavigation {
                    focus: cx.focus_handle(),
                    activation: Default::default(),
                    activation_focus: None,
                    activation_blur: None,
                    return_shortcut: None,
                },
                _search_subscription: subscriptions.search,
            },
            workspace: workspace::WorkspaceState {
                editor: workspace::EditorState {
                    view: None,
                    terminal_editor_view: None,
                    terminal_editors: HashMap::new(),
                    active_review: None,
                    project_editors: HashMap::new(),
                    session_tabs: HashMap::new(),
                    ready: false,
                    request_generation: 0,
                    return_focus: None,
                },
                terminal: workspace::TerminalState {
                    view: None,
                    project: None,
                    project_terminals: HashMap::new(),
                },
                native_surface_snapshot: None,
                native_surface_refresh: None,
                native_surface_covered: false,
                tooltip_watch: None,
                bar_hovered: false,
                session_rail_hidden: persisted.panel_layout.session_rail_hidden,
                run_panel_hidden: persisted.panel_layout.run_panel_hidden,
                surface: AppSurface::Chat,
                session_surfaces: HashMap::new(),
                worker_profile_editor: workspace::worker_tasks::WorkerProfileEditor::default(),
                runtime_picker: workspace::runtime_picker::RuntimePickerState::default(),
                send_to_chat: None,
                send_to_chat_capture: None,
                code_tasks: Default::default(),
                voice: Default::default(),
            },
            settings: workspace::SettingsState {
                tab: Default::default(),
                tab_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
                adding_harness_profile: false,
                harness_form_focus: cx.focus_handle().tab_stop(true),
                theme_editor_focus: cx.focus_handle().tab_stop(true),
                harness_profiles,
                harness_profile_name: inputs.harness_profile_name,
                harness_profile_executable: inputs.harness_profile_executable,
                harness_profile_data_directory: inputs.harness_profile_data_directory,
                harness_profile_backend: crate::agents::Backend::Claude,
                harness_profile_error: None,
                sign_in: Default::default(),
                fonts,
                themes: if let Some(error) = persisted.theme_error {
                    workspace::theme_settings::ThemeSettings::load_failed(error)
                } else {
                    workspace::theme_settings::ThemeSettings::load(
                        persisted.theme_css.as_deref(),
                        persisted.active_theme.as_deref(),
                    )
                },
                network_proxy_input: inputs.network_proxy,
                network_proxy_error: None,
                proxy_save: None,
                mcp_error: None,
                expand_transcript_folders: persisted.expand_transcript_folders,
                voice_enabled: persisted.voice_enabled,
                voice_shortcut: persisted.voice_shortcut,
                group_sessions_by_project: persisted.group_sessions_by_project,
                session_grouping_error: None,
                editor_choice: persisted.editor_choice,
                editor_command: persisted.editor_command,
                editor_command_input: inputs.editor_command,
                _editor_command_subscription: subscriptions.editor_command,
                editor_error: None,
                transcript_error: None,
                _network_proxy_subscription: subscriptions.network_proxy,
            },
            extensions: extensions::ExtensionState {
                active: ExtensionUiState::default(),
                question_sessions: HashMap::new(),
                parked: None,
                restored_dialog_id: None,
                dismissed_restored_dialog_id: None,
                notification_expiries: HashMap::new(),
                pending_dialog_setup: false,
                pending_title: None,
                pending_editor_text: None,
                dialog_input: inputs.dialog,
                question_input: cx.new(|cx| gpui_component::input::InputState::new(window, cx)),
                question_input_key: None,
                dialog_focus: inputs.dialog_focus,
                dialog_return_focus: None,
            },
            views: views::AppViews {
                session_rail: regions.session_rail,
                archived_session_rail: regions.archived_session_rail,
                transcript: regions.transcript,
                composer: regions.composer,
                run_panel: regions.run_panel,
                workgraph: regions.workgraph,
                workgraph_detail: regions.workgraph_detail,
                workgraph_sidebar: regions.workgraph_sidebar,
                workgraph_inspector_issue: None,
                archived_panel: ui::primitives::ResizeState::restored(
                    persisted.panel_layout.archived_height,
                    !persisted.panel_layout.archived_expanded,
                ),
                working_panel: ui::primitives::ResizeState::restored(
                    persisted.panel_layout.working_height,
                    false,
                ),
                working_list: Default::default(),
                sidebar_resize: None,
                panel_space: None,
            },
            overlays: views::AppOverlays {
                modal: Default::default(),
                notices: Default::default(),
                view: Default::default(),
                command_detail: None,
                image_preview: None,
                image_preview_task: None,
                image_preview_focus: cx.focus_handle(),
                image_preview_return_focus: None,
                sheet_focus: cx.focus_handle(),
                sheet_return_focus: None,
                post_render_focus: None,
            },
            lifecycle: infrastructure::AppLifecycle {
                performance_monitor: performance.monitor,
                pending_session_switch: None,
                switch_sequence: 0,
                navigation_intent: 0,
                opening_local: None,
                switch_paint: None,
                awaiting_switch_route: None,
                awaiting_draft_snapshot: None,
                switch_recovery: None,
                requested_session_key: None,
                pending_quit: None,
                saving_before_quit: false,
                _performance_task: performance.task,
                _window_placement_subscription: subscriptions.window_placement,
                _event_task: tasks.runtime_events,
                _workgraph_update_task: tasks.workgraph_updates,
                _worker_update_task: tasks.worker_updates,
                _worker_notice_task: tasks.worker_notices,
            },
            worker_notices: notice_board,
        };
        this.remember_rail_projects(
            this.sessions
                .drafts
                .iter()
                .map(|draft| draft.project.clone())
                .collect::<Vec<_>>(),
        );
        this.refresh_project_launch(cx);
        this.load_project_defaults(cx);
        this.warm_project_catalog(window, cx);
        this.activate_theme(cx);
        this.initialize_chat_navigation(window, cx);
        this.refresh_voice_availability(cx);
        this.request_repository_refresh(cx);
        this
    }
}
