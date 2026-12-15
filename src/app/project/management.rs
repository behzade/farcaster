use super::*;

impl FarcasterApp {
    pub(in crate::app) fn choose_project_folder(
        &mut self,
        intent: Option<ProjectPickerIntent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let owner_intent = intent.clone();
        if self.route_overlay_action(window, cx, move |app, window, cx| {
            app.choose_project_folder(owner_intent, window, cx);
        }) {
            return;
        }
        let selected = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add project".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut paths))) = selected.await else {
                return;
            };
            let Some(project) = paths.pop() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(project) = this.add_project(project, cx) else {
                    return;
                };
                if intent.is_some() {
                    this.close_picker(window, cx);
                }
                match intent {
                    Some(ProjectPickerIntent::NewSession | ProjectPickerIntent::Switch) => {
                        this.new_session(project, window, cx);
                    }
                    Some(ProjectPickerIntent::NewSessionInFolder(folder)) => {
                        this.new_session_with_folder(project, Some(folder), window, cx);
                    }
                    Some(ProjectPickerIntent::ChangeDraft) => {
                        this.change_draft_project(project, window, cx);
                        this.composer.focus.focus(window, cx);
                    }
                    Some(ProjectPickerIntent::MoveSession { path, .. }) => {
                        this.move_session(path, project, window, cx);
                    }
                    None if this.overlays.view.projects => {
                        this.refresh_project_catalog(window, cx);
                    }
                    None => {}
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn add_project(
        &mut self,
        project: PathBuf,
        cx: &mut Context<Self>,
    ) -> Option<PathBuf> {
        let project = match project.canonicalize() {
            Ok(project) if project.is_dir() => project,
            Ok(project) => {
                self.sessions.error = Some(format!(
                    "Project path is not a folder: {}",
                    project.display()
                ));
                self.notify_session_rail(cx);
                cx.notify();
                return None;
            }
            Err(error) => {
                self.sessions.error = Some(format!("Open {}: {error}", project.display()));
                self.notify_session_rail(cx);
                cx.notify();
                return None;
            }
        };
        let restored = projects::restore(&mut self.project.excluded, &project);
        if projects::add_unique(&mut self.project.registered, project.clone()) || restored {
            self.save_project_registry();
        }
        self.warm_repository_observations(cx);
        self.notify_session_rail(cx);
        cx.notify();
        Some(project)
    }

    pub(in crate::app) fn remove_project_from_picker(
        &mut self,
        project: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let checkout = self.project.catalog.rows.iter().find_map(|row| {
            let checkout = row.local_checkout()?;
            checkout
                .paths
                .iter()
                .any(|path| Path::new(path) == project)
                .then(|| checkout.clone())
        });
        let members = self
            .project
            .registered
            .iter()
            .filter(|candidate| {
                candidate.as_path() == project
                    || self.project.default_for(candidate) == project
                    || checkout.as_ref().is_some_and(|checkout| {
                        checkout
                            .paths
                            .iter()
                            .any(|path| Path::new(path) == *candidate)
                    })
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut removed = false;
        for path in members {
            removed |= projects::remove(
                &mut self.project.registered,
                &mut self.project.excluded,
                &path,
            );
            self.forget_repository_project(&path);
        }
        if !removed {
            return;
        }
        let catalog = &mut self.project.catalog;
        // A pending refresh may still contain the paths just removed.
        catalog.loading = None;
        if let Some(checkout) = checkout
            && let Some(local) = &mut catalog.local
        {
            local.projects.retain(|project| project.uid != checkout.uid);
            catalog.rebuild_rows();
        }
        self.save_project_registry();
        self.warm_repository_observations(cx);
        let scope = self
            .navigation
            .picker
            .as_ref()
            .map(|picker| picker.scope.clone())
            .unwrap_or(PickerScope::Projects(ProjectPickerIntent::NewSession));
        self.open_picker(scope, window, cx);
    }

    pub(in crate::app) fn select_project(&mut self, project: PathBuf, cx: &mut Context<Self>) {
        let allowed = super::trust::repository_execution_allowed(&project).unwrap_or(false);
        self.set_repository_project_execution(project.clone(), allowed, cx);
        self.update_selected_project(project, cx);
    }

    pub(in crate::app) fn select_project_for_navigation(
        &mut self,
        project: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.select_repository_project(project.clone(), cx);
        self.update_selected_project(project, cx);
    }

    fn update_selected_project(&mut self, project: PathBuf, cx: &mut Context<Self>) {
        if self.project.path != project {
            self.project.navigation_trust = None;
            self.composer.project_files.clear();
            self.composer.project_files_error = None;
            self.composer.project_files_project = None;
            self.composer.project_files_loading = None;
        }
        let changed = self.project.path != project;
        self.project.path = project.clone();
        if changed || (self.project.launch.is_none() && self.project.launch_task.is_none()) {
            self.refresh_project_launch(cx);
        }
        if projects::select(
            &mut self.project.registered,
            &self.project.excluded,
            project,
        ) {
            self.save_project_registry();
        }
        self.start_offscreen_observation_pass(cx);
        self.remember_session_selection();
    }

    pub(in crate::app) fn save_project_directory_mode(
        &mut self,
        uid: [u8; 16],
        path: PathBuf,
        new_directory: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.project.saving_location {
            return;
        }
        self.project.saving_location = true;
        let selected = self.project.path.clone();
        let draft = self.sessions.selected_draft.clone();
        let task = cx.background_spawn(async move {
            let mut store = super::locations::open_store()?;
            let current = store.project_location(&path)?;
            if current.uid != uid {
                return Err("The project changed. Select it again.".to_string());
            }
            store.set_project_mode(
                uid,
                new_directory,
                super::locations::revision(current.mode_revision),
            )?;
            Ok(current.default_path)
        });
        cx.spawn_in(window, async move |weak, cx| {
            let result = task.await;
            let _ = weak.update_in(cx, |app, window, cx| {
                app.project.saving_location = false;
                match result {
                    Ok(path) => {
                        if app.project.path == selected
                            && app.sessions.selected_draft == draft
                            && app.editable_draft_project().is_some()
                            && app.project.path != path
                        {
                            app.change_draft_project(path, window, cx);
                        }
                        app.refresh_project_launch(cx);
                    }
                    Err(error) => app.sessions.error = Some(error),
                }
                app.notify_session_rail(cx);
                app.notify_composer(cx);
                cx.notify();
            });
        })
        .detach();
        self.notify_composer(cx);
    }

    pub(in crate::app) fn refresh_project_launch(&mut self, cx: &mut Context<Self>) {
        self.project.launch = None;
        let path = self.project.path.clone();
        let task = cx.background_spawn(async move { super::locations::load(&path) });
        self.project.launch_task = Some(cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |app, cx| {
                app.project.launch_task = None;
                match result {
                    Ok(launch) => app.apply_project_launch(launch),
                    Err(error) => app.sessions.error = Some(error),
                }
                app.invalidate_active_rail_rows(cx);
                app.notify_session_rail(cx);
                app.notify_composer(cx);
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn apply_project_launch(
        &mut self,
        launch: (crate::storage::ProjectLocation, Vec<PathBuf>),
    ) {
        self.project.launch_task = None;
        let (location, directories) = &launch;
        for path in directories
            .iter()
            .chain(std::iter::once(&self.project.path))
        {
            if location.remote {
                self.project.remote_ids.insert(path.clone(), location.uid);
            } else {
                self.project.remote_ids.remove(path);
            }
            self.project
                .defaults
                .insert(path.clone(), location.default_path.clone());
        }
        self.project.launch = Some(launch);
    }

    pub(in crate::app) fn load_project_defaults(&mut self, cx: &mut Context<Self>) {
        let paths = self
            .project
            .registered
            .iter()
            .chain(self.sessions.all.iter().map(|s| &s.project))
            .chain(self.sessions.drafts.iter().map(|s| &s.project))
            .filter(|p| {
                !self.project.defaults.contains_key(*p)
                    && !self.project.loading_defaults.contains(*p)
            })
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        if paths.is_empty() {
            return;
        }
        self.project.loading_defaults.extend(paths.iter().cloned());
        let requested = paths.clone();
        let task = cx.background_spawn(async move {
            let mut store = super::locations::open_store()?;
            Ok::<_, String>(
                paths
                    .into_iter()
                    .filter_map(|path| {
                        let location = store.project_location(&path).ok()?;
                        Some((path, location))
                    })
                    .collect::<Vec<_>>(),
            )
        });
        cx.spawn(async move |weak, cx| {
            let result = task.await;
            let _ = weak.update(cx, |app, cx| {
                app.project
                    .loading_defaults
                    .retain(|p| !requested.contains(p));
                if let Ok(rows) = result {
                    for (path, location) in rows {
                        if location.remote {
                            app.project
                                .remote_ids
                                .entry(path.clone())
                                .or_insert(location.uid);
                            app.project
                                .remote_ids
                                .entry(location.default_path.clone())
                                .or_insert(location.uid);
                        }
                        app.project
                            .defaults
                            .entry(path)
                            .or_insert(location.default_path);
                    }
                    app.invalidate_active_rail_rows(cx);
                    app.notify_session_rail(cx);
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn request_composer_project_files(&mut self, cx: &mut Context<Self>) {
        let project = self.project.path.clone();
        if !self.project.repository.execution_allowed {
            self.composer.project_files.clear();
            self.composer.project_files_error =
                Some("Allow repository access to mention files".into());
            self.composer.project_files_project = Some(project);
            self.composer.project_files_loading = None;
            self.notify_composer(cx);
            return;
        }
        if self.composer.project_files_project.as_ref() == Some(&project)
            || self.composer.project_files_loading.as_ref() == Some(&project)
        {
            return;
        }
        self.composer.project_files_loading = Some(project.clone());
        let preference = self.project.repository.preference;
        let task = cx.background_spawn(async move {
            let files = file_mentions::project_files(&project, preference);
            (project, preference, files)
        });
        cx.spawn(async move |weak, cx| {
            let (project, preference, files) = task.await;
            let _ = weak.update(cx, |this, cx| {
                if this.composer.project_files_loading.as_ref() == Some(&project) {
                    this.composer.project_files_loading = None;
                }
                if this.project.path == project && this.project.repository.preference == preference
                {
                    match files {
                        Ok(files) => {
                            this.composer.project_files = files;
                            this.composer.project_files_error = None;
                        }
                        Err(error) => {
                            this.composer.project_files.clear();
                            this.composer.project_files_error = Some(error);
                        }
                    }
                    this.composer.project_files_project = Some(project);
                    this.notify_composer(cx);
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn save_project_registry(&mut self) {
        if let Err(error) = self.sessions.writer.save_projects(projects::ProjectList {
            projects: self.project.registered.clone(),
            excluded_projects: self.project.excluded.clone(),
        }) {
            self.sessions.error = Some(error);
        }
    }
}

#[cfg(test)]
#[path = "writer_perf_tests.rs"]
mod writer_perf_tests;
