use super::*;
use farcaster_pairing::sessions::ProjectId;

pub(in crate::app) struct ProjectPanel {
    pub(in crate::app) search: Entity<InputState>,
    pub(in crate::app) errors: HashMap<ProjectId, String>,
    pub(in crate::app) selected: Option<ProjectId>,
    pub(in crate::app) git: super::git_status::ProjectGitState,
    _search_subscription: Subscription,
}

impl ProjectPanel {
    pub(in crate::app) fn new(window: &mut Window, cx: &mut Context<FarcasterApp>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search projects"));
        let subscription =
            cx.subscribe_in(&search, window, |app, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    app.refresh_project_panel(window, cx);
                    cx.notify();
                }
            });
        Self {
            search,
            errors: HashMap::new(),
            selected: None,
            git: super::git_status::ProjectGitState::default(),
            _search_subscription: subscription,
        }
    }
}

impl FarcasterApp {
    pub(in crate::app) fn select_project_in_panel(
        &mut self,
        project: ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project.panel.selected = Some(project);
        self.refresh_project_panel(window, cx);
        cx.notify();
    }

    pub(super) fn select_visible_project(&mut self, cx: &gpui::App) {
        let query = self
            .project
            .panel
            .search
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let visible = || {
            self.project
                .catalog
                .rows
                .iter()
                .filter(|row| row.matches(&query))
        };
        if visible().any(|row| Some(row.uid) == self.project.panel.selected) {
            return;
        }
        let current = self.project.path.to_string_lossy();
        self.project.panel.selected = visible()
            .find(|row| {
                row.local_checkout()
                    .is_some_and(|checkout| checkout.paths.iter().any(|p| p == current.as_ref()))
            })
            .or_else(|| visible().next())
            .map(|row| row.uid);
    }

    pub(in crate::app) fn set_project_panel_default(
        &mut self,
        uid: ProjectId,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let requested = path.clone();
        if self.route_overlay_action(window, cx, move |app, window, cx| {
            app.set_project_panel_default(uid, requested, window, cx);
        }) {
            return;
        }
        let catalog = &mut self.project.catalog;
        if catalog.saving_defaults.contains_key(&uid)
            || self.project.panel.git.actions.contains_key(&uid)
        {
            return;
        }
        let Some(local) = catalog.local_checkout(uid) else {
            return;
        };
        if local.default_path == path || !local.paths.contains(&path) {
            return;
        }
        // A refresh begun before this save could publish the old default.
        let resume_catalog = catalog.loading.take().is_some();
        self.project.panel.errors.remove(&uid);
        let save = cx.background_spawn(async move {
            let path = PathBuf::from(path)
                .canonicalize()
                .map_err(|error| error.to_string())?;
            locations::open_store()?.set_default_directory(uid.0, &path)?;
            Ok::<_, String>(path)
        });
        catalog.saving_defaults.insert(
            uid,
            cx.spawn_in(window, async move |weak, cx| {
                let result = save.await;
                let _ = weak.update_in(cx, |app, window, cx| {
                    app.project.catalog.saving_defaults.remove(&uid);
                    match result {
                        Ok(path) => {
                            if let Some(project) =
                                app.project.catalog.local.as_mut().and_then(|catalog| {
                                    catalog.projects.iter_mut().find(|p| p.uid == uid)
                                })
                            {
                                let previous = std::mem::replace(
                                    &mut project.default_path,
                                    path.to_string_lossy().into_owned(),
                                );
                                let directories = project.paths.iter().map(PathBuf::from).collect();
                                app.project.catalog.rebuild_rows();
                                app.project.panel.git.invalidate_local(uid);
                                app.apply_project_panel_default(
                                    uid.0,
                                    PathBuf::from(previous),
                                    path,
                                    directories,
                                    cx,
                                );
                                app.refresh_project_panel(window, cx);
                            }
                        }
                        Err(error) => {
                            app.project.panel.errors.insert(uid, error);
                        }
                    }
                    if resume_catalog || app.project.catalog.refresh_machines_on_load {
                        app.warm_project_catalog(window, cx);
                    }
                    cx.notify();
                });
            }),
        );
        cx.notify();
    }

    fn apply_project_panel_default(
        &mut self,
        uid: [u8; 16],
        previous: PathBuf,
        path: PathBuf,
        directories: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        for default in self.project.defaults.values_mut() {
            if *default == previous {
                *default = path.clone();
            }
        }
        for directory in directories.into_iter().chain([previous]) {
            self.project.defaults.insert(directory, path.clone());
        }
        if self.project.default_for(&self.project.path) == path
            || self
                .project
                .launch
                .as_ref()
                .is_some_and(|(active, _)| active.uid == uid)
        {
            self.refresh_project_launch(cx);
        }
        self.invalidate_active_rail_rows(cx);
        self.notify_session_rail(cx);
    }
}
