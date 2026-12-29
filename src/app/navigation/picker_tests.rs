use super::*;
use gpui::Action as _;
use gpui_component::IndexPath;

#[gpui::test]
fn back_restores_search_selection_scroll_and_parent_history(cx: &mut gpui::TestAppContext) {
    cx.update(gpui_component::init);
    let cx = cx.add_empty_window();
    let make_page = |scope, window: &mut Window, cx: &mut gpui::App| {
        let rows = (0..30)
            .map(|index| {
                PickerRow::new(
                    format!("row:{index}"),
                    AppIcon::List,
                    format!("Model {index}"),
                    None,
                    None,
                    "",
                )
            })
            .collect();
        let (delegate, handles) = PickerDelegate::new(rows);
        let list = cx.new(|cx| ComponentListState::new(delegate, window, cx).searchable(true));
        let subscription = cx.subscribe(&list, |_, _: &ListEvent, _| {});
        PickerState {
            focus: cx.focus_handle(),
            scope,
            list,
            commands: HashMap::new(),
            query: handles.query,
            _subscription: subscription,
            previous: None,
        }
    };
    let mut page =
        cx.update(|window, cx| make_page(PickerScope::Models("provider".into()), window, cx));
    cx.update(|window, cx| {
        page.list
            .update(cx, |list, cx| list.set_query("Model", window, cx))
    });
    cx.run_until_parked();
    let selected = IndexPath {
        row: 17,
        ..Default::default()
    };
    let offset = gpui::point(gpui::px(0.0), gpui::px(-280.0));
    cx.update(|window, cx| {
        page.list.update(cx, |list, cx| {
            list.set_selected_index(Some(selected), window, cx);
            list.scroll_handle().base_handle().set_offset(offset);
        });
        page.previous = Some(Box::new(make_page(PickerScope::Providers, window, cx)));
        let list_id = page.list.entity_id();
        let mut child = make_page(PickerScope::Sandbox, window, cx);
        child.previous = Some(Box::new(page));
        assert!(child.has_ancestor(&PickerScope::Providers));
        assert!(!child.has_ancestor(&PickerScope::Actions));
        let mut restored = child.pop_previous().expect("test operation should succeed");
        assert_eq!(restored.list.entity_id(), list_id);
        assert_eq!(&*restored.query.borrow(), "Model");
        assert_eq!(restored.list.read(cx).selected_index(), Some(selected));
        assert_eq!(
            restored
                .list
                .read(cx)
                .scroll_handle()
                .base_handle()
                .offset(),
            offset
        );
        assert_eq!(
            restored
                .pop_previous()
                .expect("test operation should succeed")
                .scope,
            PickerScope::Providers
        );
        assert!(restored.pop_previous().is_none());
    });
}

#[test]
fn projects_with_recent_sessions_lead_then_registry_order_breaks_ties() {
    let alpha = PathBuf::from("/work/alpha");
    let beta = PathBuf::from("/work/beta");
    let gamma = PathBuf::from("/work/gamma");
    let recency = HashMap::from([
        (alpha.clone(), Duration::from_secs(10)),
        (beta.clone(), Duration::from_secs(20)),
    ]);

    assert_eq!(
        sort_projects_by_recency(&[alpha.clone(), gamma.clone(), beta.clone()], &recency,),
        vec![beta, alpha, gamma]
    );
}

#[test]
fn open_session_project_leads_without_changing_the_remaining_order() {
    let alpha = PathBuf::from("/work/alpha");
    let beta = PathBuf::from("/work/beta");
    let gamma = PathBuf::from("/work/gamma");

    assert_eq!(
        ordered_projects(
            &[alpha.clone(), beta.clone(), gamma.clone()],
            &[],
            Some(&gamma),
        ),
        vec![gamma, alpha, beta]
    );
}

#[gpui::test]
fn new_session_can_add_a_project_from_the_picker_header(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::new_session_can_add_a_project_from_the_picker_header"
        ),
        cx,
        |cx, app, _, workspace| {
            let project = workspace.canonicalize().unwrap().join("new-project");
            std::fs::create_dir(&project).unwrap();
            let scope = PickerScope::Projects(ProjectPickerIntent::NewSession);
            cx.update(|window, cx| {
                app.update(cx, |app, cx| app.open_picker(scope.clone(), window, cx));
            });
            cx.update(|window, cx| {
                let list = app
                    .read(cx)
                    .navigation
                    .picker
                    .as_ref()
                    .unwrap()
                    .list
                    .clone();
                list.update(cx, |list, cx| {
                    list.set_query("no matching project", window, cx)
                });
            });
            cx.run_until_parked();

            let click_add = |cx: &mut gpui::VisualTestContext| {
                cx.update(|window, cx| window.draw(cx).clear(cx));
                let add = cx.debug_bounds("picker-add-project").unwrap();
                cx.simulate_click(add.center(), Default::default());
                assert!(cx.did_prompt_for_paths());
            };
            click_add(cx);
            cx.simulate_path_prompt_response(|_| None);
            cx.run_until_parked();
            cx.update(|_, cx| {
                let picker = app.read(cx).navigation.picker.as_ref().unwrap();
                assert_eq!(picker.scope, scope);
                assert_eq!(&*picker.query.borrow(), "no matching project");
            });

            click_add(cx);
            cx.simulate_path_prompt_response(|_| Some(vec![project.clone()]));
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert!(app.navigation.picker.is_none());
                assert_eq!(app.project.path, project);
                assert!(app.sessions.selected_draft.is_some());
            });
        },
    );
}

#[gpui::test]
fn new_session_uses_the_shared_project_id_and_current_machine_checkout(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::new_session_uses_the_shared_project_id_and_current_machine_checkout"
        ),
        cx,
        |cx, app, _, workspace| {
            let root = workspace.canonicalize().unwrap();
            let primary = root.join("first-checkout");
            let second = root.join("second-checkout");
            for path in [&primary, &second] {
                crate::app::test_support::trusted_checkout(path, "https://example.org/shared.git");
            }
            let mut store = crate::app::project::locations::open_store().unwrap();
            let uid = store.project_location(&primary).unwrap().uid;
            assert_eq!(store.project_location(&second).unwrap().uid, uid);
            let scope = PickerScope::Projects(ProjectPickerIntent::NewSession);
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.add_project(primary.clone(), cx).unwrap();
                    app.add_project(second.clone(), cx).unwrap();
                    app.open_picker(scope.clone(), window, cx);
                });
            });
            cx.run_until_parked();

            let id = format!("project:{:032x}", u128::from_be_bytes(uid));
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let (rows, commands) = app.picker_rows(scope);
                    let shared: Vec<_> = rows.iter().filter(|row| row.label == "shared").collect();
                    assert_eq!(shared.len(), 1);
                    assert_eq!(shared[0].id, id);
                    assert_eq!(shared[0].detail.as_deref(), Some("0 sessions"));
                    assert_eq!(
                        commands[&id],
                        PickerCommand::NewSession {
                            project: ProjectId(uid),
                            folder: None,
                        }
                    );
                    assert!(
                        app.navigation
                            .picker
                            .as_ref()
                            .unwrap()
                            .commands
                            .contains_key(&id)
                    );

                    // The picker was already open when this machine's default changed.
                    store.set_default_directory(uid, &second).unwrap();
                    app.execute_picker_row(&id, window, cx);
                });
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                assert_eq!(app.read(cx).project.path, second);
            });
            assert!(cx.debug_bounds("session-project-label:shared").is_some());

            // A background refresh must preserve the draft's expected repository,
            // but explicitly choosing the same directory accepts the displayed ID.
            let previous = [0; 16];
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.project.remote_ids.insert(second.clone(), previous);
                    app.open_picker(
                        PickerScope::Projects(ProjectPickerIntent::ChangeDraft),
                        window,
                        cx,
                    );
                });
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    assert_eq!(app.project.remote_ids[&second], previous);
                    app.execute_picker_row(&id, window, cx);
                    assert_eq!(app.project.remote_ids[&second], uid);
                });
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let (location, directories) = app.project.launch.as_ref().unwrap();
                    assert_eq!(location.uid, uid);
                    assert!(directories.contains(&primary));
                    app.remove_project_from_picker(&second, window, cx);
                });
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                let app = app.read(cx);
                assert!(app.project.catalog.local_checkout(ProjectId(uid)).is_none());
                assert!(
                    !app.navigation
                        .picker
                        .as_ref()
                        .unwrap()
                        .commands
                        .contains_key(&id)
                );
                assert!(primary.is_dir() && second.is_dir());
            });
        },
    );
}

#[gpui::test]
fn project_switch_opens_the_most_recent_unarchived_chat(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::project_switch_opens_the_most_recent_unarchived_chat"
        ),
        cx,
        |cx, app, runtime, workspace| {
            let other = workspace.canonicalize().unwrap().join("other");
            crate::app::test_support::trusted_checkout(&other, "https://example.org/renamed.git");
            let session = |name: &str, time, archived| {
                SessionSummary::from_cached(
                    name.into(),
                    other.join(format!("{name}.jsonl")),
                    other.clone(),
                    name.into(),
                    String::new(),
                    String::new(),
                    None,
                    UNIX_EPOCH + Duration::from_secs(time),
                    0,
                    Default::default(),
                    archived,
                    false,
                    String::new(),
                )
            };
            let recent = session("recent", 2, false);
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.add_project(other.clone(), cx).unwrap();
                    app.sessions.project_filter = Some(workspace.into());
                    app.sessions.all = vec![
                        session("old", 1, false),
                        recent.clone(),
                        session("archived", 3, true),
                    ]
                    .into();
                    app.sessions.visible = app.sessions.all.clone().into();
                    cx.notify();
                });
                window.draw(cx).clear(cx);
            });

            let project = cx.debug_bounds("open-projects").unwrap();
            cx.simulate_click(project.center(), Default::default());
            cx.run_until_parked();
            cx.simulate_input("renamed");
            cx.run_until_parked();
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let app = app.read(cx);
                assert!(app.sessions.project_filter.is_none());
                let (archived, _) = app.picker_rows(PickerScope::ArchivedSessions);
                let detail = format!("renamed · {}", other.display());
                assert_eq!(archived[0].detail.as_deref(), Some(detail.as_str()));
            });
            assert!(cx.debug_bounds("session-project-label:renamed").is_some());
            let selected =
                std::iter::from_fn(|| runtime.try_recv_command()).find_map(
                    |command| match command {
                        RuntimeCommand::SelectSession { path, .. } => Some(path),
                        _ => None,
                    },
                );
            assert_eq!(selected, Some(recent.path));
        },
    );
}

#[gpui::test]
fn move_session_uses_the_project_catalog_and_excludes_the_source_project(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::move_session_uses_the_project_catalog_and_excludes_the_source_project"
        ),
        cx,
        |cx, app, runtime, workspace| {
            let root = workspace.canonicalize().unwrap();
            let source = root.join("source-project");
            let target = root.join("target-project");
            let missing = root.join("deleted-temp-project");
            std::fs::create_dir(&source).unwrap();
            std::fs::create_dir(&target).unwrap();
            for path in [&source, &target] {
                crate::app::project::trust::apply(path, crate::projects::TrustChoice::TrustProject)
                    .unwrap();
            }
            let session_path =
                crate::sessions::normalize_session_path(&source.join("session.jsonl"));
            let mut session = SessionSummary::from_cached(
                "session-1".into(),
                session_path.clone(),
                source.clone(),
                "Move me".into(),
                String::new(),
                String::new(),
                None,
                UNIX_EPOCH,
                0,
                Default::default(),
                false,
                false,
                String::new(),
            )
            .with_app_session_id(42);
            session.harness = Backend::Codex;

            let (session, sibling) = {
                let mut sibling = session.clone();
                sibling.id = "sibling".into();
                sibling.harness = Backend::Pi;
                let mut store = crate::app::persistence::open().unwrap();
                store.index_sessions(&[session, sibling], false).unwrap();
                let rows = store.cached_sessions("").unwrap();
                let row = |harness| {
                    rows.iter()
                        .find(|row| row.path == session_path && row.harness == harness)
                        .unwrap()
                        .clone()
                };
                let sibling = row(Backend::Pi);
                store
                    .enqueue_prompt(
                        &crate::sessions::session_buffer(sibling.harness, &session_path),
                        sibling.harness,
                        &source,
                        Some(&session_path),
                        crate::protocol::PromptMode::Normal,
                        "Unrelated queued message",
                        &[],
                    )
                    .unwrap();
                (row(Backend::Codex), sibling)
            };
            let scope = PickerScope::Projects(ProjectPickerIntent::MoveSession(Arc::from([
                session.clone(),
            ])));
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.all = vec![sibling.clone(), session.clone()].into();
                    app.sessions.visible = vec![sibling, session.clone()].into();
                    app.add_project(source.clone(), cx).unwrap();
                    app.add_project(target.clone(), cx).unwrap();
                    app.project.registered.push(missing.clone());
                    app.project.registered.push(PathBuf::from("unknown"));
                    app.open_session_move_picker(&session.catalog_key(), window, cx);
                });
            });
            cx.run_until_parked();

            let mut store = crate::app::project::locations::open_store().unwrap();
            let target_uid = store.project_location(&target).unwrap().uid;
            let target_id = format!("project:{:032x}", u128::from_be_bytes(target_uid));
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    let (rows, commands) = app.picker_rows(scope);
                    assert!(rows.iter().all(|row| row.label != "source-project"));
                    assert!(rows.iter().all(|row| row.label != "deleted-temp-project"));
                    assert!(rows.iter().all(|row| row.label != "unknown"));
                    let target_row = rows
                        .iter()
                        .find(|row| row.id == target_id)
                        .expect("target project is listed");
                    assert_eq!(target_row.label, "target-project");
                    assert_eq!(target_row.detail, None);
                    assert_eq!(
                        commands.get(&target_id),
                        Some(&PickerCommand::MoveSession {
                            family: Arc::from([session.clone()]),
                            project: ProjectId(target_uid),
                        })
                    );
                    assert!(
                        app.navigation
                            .picker
                            .as_ref()
                            .unwrap()
                            .commands
                            .contains_key(&target_id)
                    );
                    app.execute_picker_row(&target_id, window, cx);
                });
            });
            cx.run_until_parked();

            let moved =
                std::iter::from_fn(|| runtime.try_recv_command()).find_map(
                    |command| match command {
                        RuntimeCommand::MoveSession {
                            family,
                            target_project,
                        } => Some((family[0].catalog_key(), target_project)),
                        _ => None,
                    },
                );
            assert_eq!(moved, Some((session.catalog_key(), target)));
        },
    );
}

#[gpui::test]
fn action_picker_routes_themes_and_models_without_losing_parent_context(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::action_picker_routes_themes_and_models_without_losing_parent_context"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.settings.tab = crate::app::workspace::SettingsTab::Workers;
                    app.open_picker(PickerScope::Actions, window, cx);
                    let (rows, commands) = app.action_picker_rows();
                    assert_eq!(rows[0].id, "action:new-session");
                    assert!(rows.iter().all(|row| !row.section.is_empty()));
                    assert_eq!(
                        rows.iter()
                            .filter(|row| row.label == "New session…")
                            .count(),
                        1
                    );
                    for action in [
                        crate::app::NewSession.name(),
                        crate::app::RestoreSession.name(),
                        crate::app::SetRuntime.name(),
                        crate::app::SetHarness.name(),
                        crate::app::SetSandbox.name(),
                        crate::app::AddProject.name(),
                        crate::app::ShowWorkGraph.name(),
                    ] {
                        assert!(
                            !commands
                                .values()
                                .any(|command| *command == PickerCommand::Action(action)),
                            "custom action listed twice: {action}"
                        );
                    }
                    let increase_id =
                        format!("action:{}", crate::app::IncreaseTranscriptFontSize.name());
                    assert_eq!(
                        commands.get(&increase_id),
                        Some(&PickerCommand::Action(
                            crate::app::IncreaseTranscriptFontSize.name()
                        ))
                    );
                    let row = rows
                        .iter()
                        .find(|row| row.id == increase_id)
                        .expect("font command row");
                    assert_eq!(row.label, "Increase transcript font size");
                    assert_eq!(
                        commands.get("action:themes"),
                        Some(&PickerCommand::OpenThemes)
                    );
                    app.execute_picker_row("action:settings", window, cx);
                    assert!(app.settings.tab == crate::app::workspace::SettingsTab::Workers);
                    app.open_picker(PickerScope::Actions, window, cx);
                    app.settings.themes.editing = true;
                    app.execute_picker_row("action:themes", window, cx);
                    assert!(app.settings.tab == crate::app::workspace::SettingsTab::Appearance);
                    assert!(!app.settings.themes.editing);

                    let model: crate::protocol::Model = serde_json::from_value(serde_json::json!({
                    "id": "test", "name": "Test model", "provider": "provider", "reasoning": true,
                    "efforts": ["low", "high"]
                })).unwrap();
                    let snapshot = std::sync::Arc::make_mut(&mut app.snapshot);
                    snapshot.harness = Some(Backend::Codex);
                    snapshot.prefill_model = Some(model.clone());
                    snapshot.prefill_thinking_level = Some("high".into());
                    snapshot.models = vec![model];
                    app.open_picker(PickerScope::Actions, window, cx);
                    let actions = app.navigation.picker.as_ref().unwrap().list.clone();
                    actions.update(cx, |list, cx| list.set_query("model", window, cx));
                    app.open_runtime_picker(window, cx);
                    let page = app.navigation.picker.as_ref().unwrap();
                    assert_eq!(page.scope, PickerScope::Models("provider".into()));
                    assert_eq!(
                        page.list.read(cx).selected_index().map(|index| index.row),
                        Some(0)
                    );
                    assert!(page.has_ancestor(&PickerScope::Actions));
                    assert!(page.has_ancestor(&PickerScope::Providers));
                    app.picker_navigate_back(window, cx);
                    app.picker_navigate_back(window, cx);
                    assert_eq!(
                        app.navigation.picker.as_ref().unwrap().list.entity_id(),
                        actions.entity_id()
                    );
                    assert_eq!(
                        &*app.navigation.picker.as_ref().unwrap().query.borrow(),
                        "model"
                    );
                })
            });
            cx.run_until_parked();
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.simulate_keystrokes("escape");
            cx.update(|_, cx| assert!(app.read(cx).navigation.picker.is_none()));
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_picker(PickerScope::Actions, window, cx);
                    app.execute_picker_row(
                        &format!("action:{}", crate::app::ShowKeybindings.name()),
                        window,
                        cx,
                    );
                });
            });
            cx.run_until_parked();
            cx.update(|_, cx| {
                assert!(app.read(cx).navigation.picker.is_none());
                assert!(app.read(cx).overlays.view.keybindings);
            });
        },
    );
}

#[gpui::test]
fn session_picker_routes_the_clicked_record_at_a_shared_locator(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::session_picker_routes_the_clicked_record_at_a_shared_locator"
        ),
        cx,
        |cx, app, runtime, project| {
            crate::app::project::trust::apply(project, crate::projects::TrustChoice::TrustProject)
                .unwrap();
            let path = crate::sessions::normalize_session_path(&project.join("shared"));
            let mut clicked = SessionSummary::from_cached(
                "clicked".into(),
                path.clone(),
                project.into(),
                "Clicked".into(),
                String::new(),
                String::new(),
                None,
                UNIX_EPOCH,
                0,
                Default::default(),
                false,
                false,
                String::new(),
            )
            .with_app_session_id(31);
            clicked.harness = Backend::Codex;
            let mut sibling = clicked.clone().with_app_session_id(32);
            sibling.harness = Backend::Pi;
            sibling.title = "Sibling".into();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.all = vec![clicked.clone(), sibling.clone()].into();
                    app.sessions.visible = vec![clicked.clone(), sibling.clone()].into();
                    app.sessions.selected_draft = None;
                    app.switch_composer_target(
                        crate::sessions::session_buffer(sibling.harness, &path),
                        window,
                        cx,
                    );
                    app.snapshot = std::sync::Arc::new(crate::runtime::RuntimeSnapshot {
                        selected_session: Some(path.clone()),
                        harness: Some(sibling.harness),
                        project: project.into(),
                        ..Default::default()
                    });
                    app.open_picker(PickerScope::Sessions, window, cx);
                    let (rows, _) = app.picker_rows(PickerScope::Sessions);
                    let row = rows.iter().find(|row| row.label == "Clicked").unwrap();
                    // A chat hidden by the rail filter can still be opened from the picker.
                    app.sessions.all = vec![clicked.clone()].into();
                    app.sessions.visible = Default::default();
                    let mut draft = DraftSession::fresh(Some(clicked.harness), project.into());
                    draft.app_session_id = clicked.app_session_id;
                    let id = draft.id.clone();
                    app.sessions.drafts.push(draft);
                    app.sessions
                        .submitted_drafts
                        .insert(id.clone(), Some(path.clone()));
                    app.execute_picker_row(&row.id, window, cx);
                    assert!(!app.sessions.submitted_drafts.contains_key(&id));
                    assert!(app.lifecycle.pending_session_switch.is_some());
                    assert!(!app.pending_switch_matches(&app.snapshot));
                    let mut accepted = (*app.snapshot).clone();
                    accepted.harness = Some(clicked.harness);
                    accepted.profile_id = Some("runtime-profile".into());
                    assert!(app.pending_switch_matches(&accepted));
                    assert_eq!(
                        app.composer.sessions.current_buffer(),
                        crate::sessions::session_buffer(clicked.harness, &path)
                    );
                })
            });
            cx.run_until_parked();
            let request = std::iter::from_fn(|| runtime.try_recv_command())
                .find_map(|command| match command {
                    RuntimeCommand::SelectSession {
                        key,
                        harness,
                        path: destination,
                        request,
                        ..
                    } => {
                        assert_eq!(key, Some(clicked.catalog_key()));
                        assert_eq!(harness, clicked.harness);
                        assert_eq!(destination, path);
                        request
                    }
                    _ => None,
                })
                .expect("keyed selection dispatched");
            cx.update(|_, cx| {
                app.update(cx, |app, cx| {
                    app.sessions.all = Default::default();
                    app.sessions.visible = Default::default();
                    runtime.send_event(crate::runtime::RuntimeEvent::SelectionRouted(request));
                    let generation = app.runtime_generation + 1;
                    for harness in [sibling.harness, clicked.harness] {
                        runtime.send_event(crate::runtime::RuntimeEvent::Snapshot {
                            generation,
                            snapshot: std::sync::Arc::new(crate::runtime::RuntimeSnapshot {
                                selected_session: Some(path.clone()),
                                harness: Some(harness),
                                profile_id: Some("runtime-profile".into()),
                                project: project.into(),
                                ..Default::default()
                            }),
                        });
                        app.drain_runtime(cx);
                        assert_eq!(
                            app.awaiting_selection_snapshot(),
                            harness != clicked.harness
                        );
                    }
                });
            });
        },
    );
}
