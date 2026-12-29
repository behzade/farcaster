use super::*;
use crate::agents::{AgentLaunchConfig, ConfigurationCatalog};
use gpui::AppContext as _;
use link::{ChatSetup, HarnessChoice, LaunchSettings};

pub(super) fn projects(paths: Vec<(PathBuf, Option<u64>)>) -> Result<Response, String> {
    let mut store = crate::app::project::locations::open_store()?;
    let mut seen = std::collections::HashSet::new();
    let mut records = Vec::new();
    let paths = paths
        .into_iter()
        .filter(|(path, _)| path.is_dir())
        .collect::<Vec<_>>();
    let locations = store.catalog_project_locations(paths.iter().map(|(path, _)| path))?;
    for (path, updated_ms) in paths {
        let Some(location) = locations.get(&path) else {
            continue;
        };
        if seen.insert(location.uid) {
            records.push((path, location, updated_ms));
        }
    }
    let labels = crate::app::project::distinct_labels(
        records
            .iter()
            .map(|(_, record, _)| (record.default_path.as_path(), record.name.clone())),
    );
    let mut projects = Vec::new();
    for ((path, record, updated_ms), label) in records.into_iter().zip(labels) {
        let directories = store
            .available_project_directories(record)?
            .into_iter()
            .filter(|p| *p != record.default_path)
            .map(|p| (mobile_project_id(&p), p.display().to_string()))
            .collect();
        projects.push(link::Project {
            id: mobile_project_id(&path),
            updated_ms,
            label,
            locations: link::ProjectLocations {
                previous_ids: store
                    .previous_project_ids(record.uid)?
                    .into_iter()
                    .map(link::ProjectId)
                    .collect(),
                uid: link::ProjectId(record.uid),
                new_directory: record.new_directory,
                mode_revision: record.mode_revision,
                directories,
            },
        });
    }
    Ok(Response::Projects { projects })
}

pub(super) fn trusted(project: &Path, harness: Backend) -> bool {
    approved_access(project, harness).is_some()
}

// The user may allow a chat without allowing repository commands. Keep the
// exact decision so a pending submission can detect a change during upload.
pub(super) fn approved_access(project: &Path, harness: Backend) -> Option<(PathBuf, bool)> {
    let decision = trust::saved_decision(project).ok()??;
    matches!(
        crate::agents::project_trust(harness, project),
        Ok(StartupTrust::Ready)
    )
    .then_some(decision)
}

fn approve_draft(path: &Path) -> String {
    format!(
        "Open the draft in {} on the desktop, review project access, then retry on the phone.",
        path.display()
    )
}

fn mobile_harnesses(
    profiles: &crate::agents::HarnessProfiles,
) -> Result<Vec<HarnessChoice>, String> {
    let mut choices: Vec<_> = crate::agents::backend_statuses()
        .into_iter()
        .filter(|backend| backend.available)
        .map(|backend| HarnessChoice {
            backend: backend.id.as_str().into(),
            profile: None,
            label: backend.name,
        })
        .collect();
    choices.extend(
        profiles
            .list()?
            .into_iter()
            .filter(|p| {
                p.is_selectable() && !FarcasterApp::harness_sign_in_required(p.backend, Some(&p.id))
            })
            .map(|p| HarnessChoice {
                backend: p.backend.as_str().into(),
                profile: Some(p.id),
                label: p.name,
            }),
    );
    Ok(choices)
}

pub(super) fn mobile_launch_config(
    profiles: Arc<crate::agents::HarnessProfiles>,
    profile_id: Option<String>,
) -> Result<AgentLaunchConfig, String> {
    Ok(AgentLaunchConfig {
        profiles,
        profile_id,
        session_locator_root: Some(crate::app::paths::data_dir()?.join("session-locators")),
        app_proxy: persistence::open()?.load_network_proxy()?,
        ..Default::default()
    })
}

pub(super) fn snapshot_matches(
    snapshot: &RuntimeSnapshot,
    project: &Path,
    harness: Backend,
    profile: Option<&str>,
) -> bool {
    snapshot.harness == Some(harness)
        && snapshot.project == project
        && snapshot.profile_id.as_deref() == profile
}

pub(super) fn known_mobile_catalog(
    snapshot: &RuntimeSnapshot,
    project: &Path,
    harness: Backend,
    profile: Option<&str>,
    config: Option<&AgentLaunchConfig>,
) -> ConfigurationCatalog {
    let cached = config
        .and_then(|config| crate::agents::cached_configuration_catalog(config, harness, project));
    if let Some(cached) = cached.filter(|c| !c.models.is_empty()) {
        cached
    } else if !snapshot.models.is_empty() && snapshot_matches(snapshot, project, harness, profile) {
        crate::agents::ConfigurationCatalog {
            default_model: None,
            models: snapshot.models.clone(),
            efforts: snapshot.thinking_levels.clone(),
            sandbox_adapter: snapshot.sandbox_adapter.clone(),
        }
    } else {
        persistence::open()
            .and_then(|s| s.load_configuration_catalogs())
            .unwrap_or_default()
            .into_iter()
            .find(|c| {
                c.harness == harness && c.project == project && c.profile_id.as_deref() == profile
            })
            .map(|c| c.catalog)
            .unwrap_or_default()
    }
}

fn launch_id(device: DeviceId, key: [u8; 16]) -> String {
    format!("mobile-{device}-{}", link::submission_key(key))
}

impl FarcasterApp {
    pub(super) fn setup_mobile_chat(
        &mut self,
        device: DeviceId,
        project: link::ProjectId,
        setup: ChatSetup,
        cx: &mut Context<Self>,
    ) -> Result<Work, String> {
        let existing = match &setup {
            ChatSetup::Launch {
                expected_project,
                settings,
            } => {
                let id = launch_id(device, settings.key);
                self.sessions
                    .drafts
                    .iter()
                    .find(|draft| draft.id == id)
                    .map(|draft| (draft.clone(), *expected_project))
            }
            _ => None,
        };
        let task = if let Some((draft, expected_project)) = existing {
            cx.background_spawn(async move {
                if !draft.can_change_project() || draft.archived {
                    return Err("This chat has already started.".into());
                }
                let actual = crate::app::project::locations::open_store()?
                    .project_location(&draft.project)?;
                if actual.uid != expected_project.0 {
                    return Err(
                        "The repository for this draft changed. Select the project again.".into(),
                    );
                }
                if let Some(harness) = draft.harness
                    && !trusted(&draft.project, harness)
                {
                    return Ok(SetupAnswer::Ready(Response::ApprovalRequired(
                        approve_draft(&draft.project),
                    )));
                }
                Ok(SetupAnswer::Replay(draft, actual))
            })
        } else {
            let request = self.mobile_setup_request(device, project, setup)?;
            cx.background_spawn(async move { request.run() })
        };
        let (reply, received) = async_channel::bounded(1);
        cx.spawn(async move |weak, cx| {
            let result = match task.await {
                Ok(answer) => weak
                    .update(cx, |app, cx| app.apply_mobile_setup(answer, cx))
                    .unwrap_or_else(
                        |_| Err("The desktop closed before creating this chat.".into()),
                    ),
                Err(error) => Err(error),
            };
            let _ = reply
                .send(result.unwrap_or_else(|message| Response::Rejected(message.into())))
                .await;
        })
        .detach();
        Ok(Work::Launch(received))
    }

    pub(super) fn mobile_setup_request(
        &self,
        device: DeviceId,
        project: link::ProjectId,
        setup: ChatSetup,
    ) -> Result<MobileSetup, String> {
        let project = self
            .project
            .registered
            .iter()
            .find(|p| mobile_project_id(p) == project && p.is_dir())
            .cloned()
            .ok_or("This project is no longer available.")?;
        Ok(MobileSetup {
            profiles: self.settings.harness_profiles.clone(),
            preferred: match self.sessions.preferred_harness {
                Some(b) => (Some(b), self.sessions.preferred_profile_id.clone()),
                None => (self.active_harness(), self.active_profile_id()),
            },
            snapshot: self.snapshot.clone(),
            project,
            setup,
            device,
        })
    }

    pub(super) fn apply_mobile_setup(
        &mut self,
        answer: SetupAnswer,
        cx: &mut Context<Self>,
    ) -> Result<Response, String> {
        match answer {
            SetupAnswer::Ready(response) => Ok(response),
            SetupAnswer::Replay(draft, location) => {
                if !self.sessions.drafts.iter().any(|d| d == &draft) {
                    return Err("The draft changed while reconnecting. Retry the launch.".into());
                }
                self.project.cache_location(draft.project, location);
                match self.mobile_controls(-draft.app_session_id, None) {
                    Work::Ready(answer) => Ok(answer),
                    _ => Err("The draft controls are unavailable.".into()),
                }
            }
            SetupAnswer::Mode(location) => {
                if let Some((selected, _)) = &mut self.project.launch
                    && selected.uid == location.uid
                    && (location.mode_revision, location.new_directory)
                        >= (selected.mode_revision, selected.new_directory)
                {
                    selected.mode_revision = location.mode_revision;
                    selected.new_directory = location.new_directory;
                    self.notify_composer(cx);
                }
                Ok(Response::Current)
            }
            SetupAnswer::Created(draft, id, controls, location, needs_approval) => {
                self.project.remember_name(&location);
                let approval = needs_approval.then(|| approve_draft(&draft.project));
                if !self.sessions.drafts.iter().any(|d| d.id == draft.id) {
                    let key = draft.id.clone();
                    self.project
                        .defaults
                        .insert(draft.project.clone(), location.default_path);
                    self.sessions.drafts.insert(0, draft);
                    self.adopt_draft_identity(key, id);
                    self.invalidate_active_rail_rows(cx);
                }
                if let Some(message) = approval {
                    return Ok(Response::ApprovalRequired(message));
                }
                let Some(target) = self.mobile_target(-id.get()) else {
                    return Ok(Response::Rejected(Rejection::SessionMissing));
                };
                Ok(Response::SessionInfo {
                    session: target.info,
                    controls,
                })
            }
        }
    }
}

pub(super) enum SetupAnswer {
    Replay(DraftSession, crate::storage::ProjectLocation),
    Ready(Response),
    Mode(crate::storage::ProjectLocation),
    Created(
        DraftSession,
        crate::sessions::AppSessionId,
        link::Controls,
        crate::storage::ProjectLocation,
        bool,
    ),
}

pub(super) struct MobileSetup {
    profiles: Arc<crate::agents::HarnessProfiles>,
    preferred: (Option<Backend>, Option<String>),
    snapshot: Arc<RuntimeSnapshot>,
    project: PathBuf,
    setup: ChatSetup,
    device: DeviceId,
}

impl MobileSetup {
    pub(super) fn run(self) -> Result<SetupAnswer, String> {
        let Self {
            profiles,
            preferred,
            snapshot,
            project,
            setup,
            device,
        } = self;
        let mut store = crate::app::project::locations::open_store()?;
        let location = store.project_location(&project)?;
        let expected = match &setup {
            ChatSetup::Launch {
                expected_project, ..
            }
            | ChatSetup::SetMode {
                expected_project, ..
            } => Some(*expected_project),
            _ => None,
        };
        if expected.is_some_and(|id| id.0 != location.uid) {
            return Err(
                "The repository at this directory changed. Select the project again.".into(),
            );
        }
        if let ChatSetup::SetMode {
            new_directory,
            revision,
            ..
        } = setup
        {
            store.set_project_mode(location.uid, new_directory, revision)?;
            return Ok(SetupAnswer::Mode(store.project_location(&project)?));
        }
        let mut new_directory = false;
        let mut launch_path = location.default_path.clone();
        let directory = match &setup {
            ChatSetup::Models { directory, .. }
            | ChatSetup::Skills { directory, .. }
            | ChatSetup::Launch {
                settings: LaunchSettings { directory, .. },
                ..
            } => *directory,
            _ => None,
        };
        if let Some(id) = directory {
            launch_path = store
                .available_project_directories(&location)?
                .into_iter()
                .find(|p| mobile_project_id(p) == id)
                .ok_or("This directory is no longer available.")?;
            if store.project_location(&launch_path)?.uid != location.uid {
                return Err(
                    "The repository at this directory changed. Select the project again.".into(),
                );
            }
        }
        if let ChatSetup::Launch {
            settings:
                LaunchSettings {
                    directory: None,
                    new_directory: chosen_mode,
                    mode_revision,
                    ..
                },
            ..
        } = &setup
        {
            store.set_project_mode(location.uid, *chosen_mode, *mode_revision)?;
            new_directory = *chosen_mode;
        }
        drop(store);
        let project = launch_path.clone();
        let choices = mobile_harnesses(&profiles)?;
        let (backend, profile) = match &setup {
            ChatSetup::SetMode { .. } => unreachable!(),
            ChatSetup::Harnesses => {
                let (backend, profile) = preferred;
                let preferred = choices.iter().position(|c| {
                    Some(c.backend.as_str()) == backend.map(|b| b.as_str()) && c.profile == profile
                });
                return Ok(SetupAnswer::Ready(Response::Harnesses {
                    choices,
                    preferred,
                }));
            }
            ChatSetup::Models {
                backend, profile, ..
            }
            | ChatSetup::Skills {
                backend, profile, ..
            }
            | ChatSetup::Launch {
                settings:
                    LaunchSettings {
                        backend, profile, ..
                    },
                ..
            } => (backend, profile),
        };
        if !choices
            .iter()
            .any(|c| &c.backend == backend && &c.profile == profile)
        {
            return Err("This harness or profile is no longer available.".into());
        }
        let harness: Backend = backend.parse().map_err(|_| "Unknown harness.")?;
        if !trusted(&project, harness) {
            return Err("Approve project access on the desktop first.".into());
        }
        let defaults = persistence::open()?
            .load_session_control_defaults()?
            .into_iter()
            .find(|d| d.harness == harness && &d.profile_id == profile);
        let mode = defaults
            .as_ref()
            .and_then(|d| d.access_mode)
            .unwrap_or_default();
        let mut config = mobile_launch_config(profiles, profile.clone())?;
        config.access_mode = mode;
        if matches!(setup, ChatSetup::Skills { .. }) {
            return Ok(SetupAnswer::Ready(skills::discover(
                &config, harness, &project,
            )?));
        }
        let catalog = known_mobile_catalog(
            &snapshot,
            &project,
            harness,
            profile.as_deref(),
            Some(&config),
        );
        let skills = if new_directory {
            None
        } else {
            skills::known(&snapshot, &project, harness, profile.as_deref())
        };
        match setup {
            ChatSetup::Models { refresh, .. } => {
                let mut controls = ModelRequest {
                    config,
                    harness,
                    project,
                    catalog,
                    defaults,
                    refresh,
                }
                .load()?;
                controls.skills = skills;
                Ok(SetupAnswer::Ready(Response::ChatModels(controls)))
            }
            ChatSetup::Launch {
                settings:
                    LaunchSettings {
                        key,
                        profile,
                        provider,
                        model,
                        effort,
                        ..
                    },
                ..
            } => {
                let mut controls = link::Controls {
                    skills,
                    models: model_choices(&catalog, harness, mode, true),
                    ..Default::default()
                };
                if !controls.allows(&provider, &model, &effort) {
                    return Err(
                        "This model or effort is no longer available. Reload models.".into(),
                    );
                }
                let model = catalog
                    .models
                    .iter()
                    .find(|m| m.provider == provider && m.id == model)
                    .ok_or("Model unavailable.")?;
                let mut draft = super::super::session::draft_store::new(
                    launch_path.clone(),
                    Some(harness),
                    profile,
                );
                controls.selected = Some((provider, model.id.clone()));
                controls.effort = effort;
                draft.id = launch_id(device, key);
                let model = model.clone();
                if new_directory {
                    draft.project =
                        crate::app::project::locations::worktree(&project, &draft.id, &draft.id)?;
                }
                // A new checkout may need a separate backend trust decision. Keep the
                // unsent draft visible on desktop so the user can review that exact path.
                let needs_approval = !trusted(&draft.project, harness);
                let result = crate::app::project::locations::open_store().and_then(|mut s| {
                    s.create_draft_with_controls(&draft, &model, controls.effort.clone())
                });
                match result {
                    Ok(id) => Ok(SetupAnswer::Created(
                        draft,
                        id,
                        controls,
                        location,
                        needs_approval,
                    )),
                    Err(error) => {
                        if new_directory
                            && let Err(cleanup) = crate::app::project::locations::open_store()
                                .and_then(|mut s| s.release_unused_worktree(&draft.project))
                        {
                            zlog::warn!("Retain unused mobile worktree: {cleanup}");
                        }
                        Err(error)
                    }
                }
            }
            ChatSetup::Harnesses | ChatSetup::Skills { .. } | ChatSetup::SetMode { .. } => {
                unreachable!()
            }
        }
    }
}
struct ModelRequest {
    config: AgentLaunchConfig,
    harness: Backend,
    project: PathBuf,
    catalog: ConfigurationCatalog,
    defaults: Option<crate::storage::CachedSessionControlDefaults>,
    refresh: bool,
}

impl ModelRequest {
    fn load(self) -> Result<link::Controls, String> {
        let cached = self.controls(&self.catalog);
        if !self.refresh && !cached.models.is_empty() && cached.selected.is_some() {
            return Ok(cached);
        }
        // Older caches contain the list but omit the harness default. Keep the
        // list usable if discovering that default fails.
        let catalog = match crate::agents::refresh_configuration_catalog(
            &self.config,
            self.harness,
            &self.project,
        ) {
            Ok(catalog) => catalog,
            Err(_) if !self.refresh && !cached.models.is_empty() => return Ok(cached),
            Err(error) => return Err(error),
        };
        let controls = self.controls(&catalog);
        if controls.models.is_empty() {
            return Err("No models are available for this harness and access mode.".into());
        }
        Ok(controls)
    }

    fn controls(&self, catalog: &ConfigurationCatalog) -> link::Controls {
        let models = model_choices(catalog, self.harness, self.config.access_mode, true);
        let find =
            |provider: &str, id: &str| models.iter().find(|m| m.provider == provider && m.id == id);
        let saved = self.defaults.as_ref().and_then(|d| {
            let model = d.model.as_ref()?;
            Some((find(&model.provider, &model.id)?, d.effort.clone()))
        });
        let named_default = catalog
            .default_model
            .as_ref()
            .and_then(|d| Some((find(&d.provider, &d.model)?, d.effort.clone())));
        let (model, effort) = saved
            .or(named_default)
            .or(match models.as_slice() {
                [only] => Some((only, None)),
                _ => None,
            })
            .map_or((None, None), |(model, effort)| {
                let effort = if model.efforts.contains(&effort) {
                    effort
                } else {
                    model.efforts.first().cloned().flatten()
                };
                (Some(model), effort)
            });
        let selected = model.map(|m| (m.provider.clone(), m.id.clone()));
        link::Controls {
            models,
            selected,
            effort,
            can_stop: false,
            ..Default::default()
        }
    }
}

pub(super) fn model_choices(
    catalog: &ConfigurationCatalog,
    harness: Backend,
    mode: HarnessAccessMode,
    draft: bool,
) -> Vec<link::ModelChoice> {
    let mut models = Vec::new();
    for model in &catalog.models {
        let modes = crate::agents::available_access_modes(
            harness,
            Some(model),
            catalog.sandbox_adapter.as_deref(),
        );
        if !modes.contains(&mode)
            && !(draft
                && mode == HarnessAccessMode::Auto
                && modes.contains(&HarnessAccessMode::Sandboxed))
        {
            continue;
        }
        let mut efforts: Vec<_> = crate::agents::model_efforts(model, &catalog.efforts)
            .into_iter()
            .map(Some)
            .collect();
        if !efforts.is_empty() && crate::agents::supports_reasoning_reset(harness) {
            efforts.insert(0, None);
        }
        models.push(link::ModelChoice {
            provider: model.provider.clone(),
            id: model.id.clone(),
            name: model.name.clone(),
            efforts,
        });
    }
    models
}
