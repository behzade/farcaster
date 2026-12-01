use super::*;
use crate::agents::{AgentLaunchConfig, ConfigurationCatalog};
use link::{ChatSetup, HarnessChoice};

pub(super) fn trusted(project: &Path, harness: Backend) -> bool {
    matches!(trust::startup_trust(project), Ok(StartupTrust::Ready))
        && matches!(
            crate::agents::project_trust(harness, project),
            Ok(StartupTrust::Ready)
        )
}

impl FarcasterApp {
    fn mobile_harnesses(&self) -> Result<Vec<HarnessChoice>, String> {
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
            self.settings
                .harness_profiles
                .list()?
                .into_iter()
                .filter(|p| {
                    p.is_selectable() && !Self::harness_sign_in_required(p.backend, Some(&p.id))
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
        &self,
        profile_id: Option<String>,
    ) -> Result<AgentLaunchConfig, String> {
        Ok(AgentLaunchConfig {
            profiles: self.settings.harness_profiles.clone(),
            profile_id,
            session_locator_root: Some(crate::app::paths::data_dir()?.join("session-locators")),
            app_proxy: persistence::open()?.load_network_proxy()?,
            ..Default::default()
        })
    }

    pub(super) fn known_mobile_catalog(
        &self,
        project: &Path,
        harness: Backend,
        profile: Option<&str>,
        config: Option<&AgentLaunchConfig>,
    ) -> ConfigurationCatalog {
        let cached = config.and_then(|config| {
            crate::agents::cached_configuration_catalog(config, harness, project)
        });
        let matching = self.snapshot.harness == Some(harness)
            && self.snapshot.project == project
            && self.snapshot.profile_id.as_deref() == profile;
        if let Some(cached) = cached.filter(|c| !c.models.is_empty()) {
            cached
        } else if matching && !self.snapshot.models.is_empty() {
            crate::agents::ConfigurationCatalog {
                default_model: None,
                models: self.snapshot.models.clone(),
                efforts: self.snapshot.thinking_levels.clone(),
                sandbox_adapter: self.snapshot.sandbox_adapter.clone(),
            }
        } else {
            persistence::open()
                .and_then(|s| s.load_configuration_catalogs())
                .unwrap_or_default()
                .into_iter()
                .find(|c| {
                    c.harness == harness
                        && c.project == project
                        && c.profile_id.as_deref() == profile
                })
                .map(|c| c.catalog)
                .unwrap_or_default()
        }
    }

    pub(super) fn setup_mobile_chat(
        &mut self,
        project: link::ProjectId,
        setup: ChatSetup,
        cx: &mut Context<Self>,
    ) -> Result<Work, String> {
        let project = self
            .project
            .registered
            .iter()
            .find(|p| mobile_project_id(p) == project && p.is_dir())
            .cloned()
            .ok_or("This project is no longer available.")?;
        let choices = self.mobile_harnesses()?;
        let (backend, profile) = match &setup {
            ChatSetup::Harnesses => {
                let (backend, profile) = match self.sessions.preferred_harness {
                    Some(b) => (Some(b), self.sessions.preferred_profile_id.clone()),
                    None => (self.active_harness(), self.active_profile_id()),
                };
                let preferred = choices.iter().position(|c| {
                    Some(c.backend.as_str()) == backend.map(|b| b.as_str()) && c.profile == profile
                });
                return Ok(Work::Ready(Response::Harnesses { choices, preferred }));
            }
            ChatSetup::Models {
                backend, profile, ..
            }
            | ChatSetup::Create {
                backend, profile, ..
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
        let mut config = self.mobile_launch_config(profile.clone())?;
        config.access_mode = mode;
        let catalog =
            self.known_mobile_catalog(&project, harness, profile.as_deref(), Some(&config));
        match setup {
            ChatSetup::Models { refresh, .. } => Ok(Work::ChatModels(Box::new(ModelRequest {
                config,
                harness,
                project,
                catalog,
                defaults,
                refresh,
            }))),
            ChatSetup::Create {
                profile,
                provider,
                model,
                effort,
                ..
            } => {
                let mut controls = link::Controls {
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
                let draft =
                    super::super::session::draft_store::new(project, Some(harness), profile);
                let id = persistence::open()?.create_draft_with_controls(
                    &draft,
                    model,
                    effort.clone(),
                )?;
                let key = draft.id.clone();
                self.sessions.drafts.insert(0, draft);
                self.adopt_draft_identity(key, id);
                self.invalidate_active_rail_rows(cx);
                let session = self.mobile_target(-id.get()).ok_or(UNAVAILABLE)?.info;
                controls.selected = Some((provider, model.id.clone()));
                controls.effort = effort;
                Ok(Work::Ready(Response::SessionInfo { session, controls }))
            }
            ChatSetup::Harnesses => unreachable!(),
        }
    }
}

pub(super) struct ModelRequest {
    config: AgentLaunchConfig,
    harness: Backend,
    project: PathBuf,
    catalog: ConfigurationCatalog,
    defaults: Option<crate::storage::CachedSessionControlDefaults>,
    refresh: bool,
}

impl ModelRequest {
    pub(super) fn load(self) -> Result<Response, String> {
        let cached = self.controls(&self.catalog);
        if !self.refresh && !cached.models.is_empty() && cached.selected.is_some() {
            return Ok(Response::ChatModels(cached));
        }
        // Older caches contain the list but omit the harness default. Keep the
        // list usable if discovering that default fails.
        let catalog = match crate::agents::refresh_configuration_catalog(
            &self.config,
            self.harness,
            &self.project,
        ) {
            Ok(catalog) => catalog,
            Err(_) if !self.refresh && !cached.models.is_empty() => {
                return Ok(Response::ChatModels(cached));
            }
            Err(error) => return Err(error),
        };
        let controls = self.controls(&catalog);
        if controls.models.is_empty() {
            return Err("No models are available for this harness and access mode.".into());
        }
        Ok(Response::ChatModels(controls))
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
            .or_else(|| match models.as_slice() {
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
