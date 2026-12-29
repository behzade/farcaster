use std::fs;
use std::path::{Path, PathBuf};

const PROJECT_CONFIG_RESOURCES: &[&str] = &[
    "settings.json",
    "project-tools",
    "extensions",
    "skills",
    "prompts",
    "themes",
    "SYSTEM.md",
    "APPEND_SYSTEM.md",
];

use farcaster_projects::trust_store::{canonical, nearest_decision};
use farcaster_projects::{AppliedTrust, StartupTrust, TrustChoice};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum DefaultProjectTrust {
    Always,
    Never,
    #[default]
    Ask,
}

pub fn startup_trust(project: &Path) -> Result<StartupTrust, String> {
    let environment = trust_environment(project)?;
    if !has_trust_requiring_resources(project, environment.home.as_deref())? {
        return Ok(StartupTrust::Ready);
    }
    startup_trust_with_agent_dir(project, &environment.agent_dir)
}

fn startup_trust_with_agent_dir(project: &Path, agent_dir: &Path) -> Result<StartupTrust, String> {
    Ok(if decision_with_agent_dir(project, agent_dir)?.is_some() {
        StartupTrust::Ready
    } else {
        StartupTrust::Prompt
    })
}

pub fn effective_decision(project: &Path) -> Result<Option<(PathBuf, bool)>, String> {
    // Read the same overrides as the launched backend without starting a shell
    // on the UI thread. Before a project environment exists, use startup trust.
    let shell = super::super::shell_environment::cached_environment(project)?;
    let environment = match shell {
        Some(vars) => trust_environment_from(project, |name| {
            vars.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        })?,
        None => trust_environment(project)?,
    };
    decision_with_agent_dir(project, &environment.agent_dir)
}

fn decision_with_agent_dir(
    project: &Path,
    agent_dir: &Path,
) -> Result<Option<(PathBuf, bool)>, String> {
    if let Some(decision) = nearest_decision(&agent_dir.join("trust.json"), project)? {
        return Ok(Some(decision));
    }
    let settings = agent_dir.join("settings.json");
    Ok(match default_project_trust(&settings) {
        DefaultProjectTrust::Always => Some((settings, true)),
        DefaultProjectTrust::Never => Some((settings, false)),
        DefaultProjectTrust::Ask => None,
    })
}

pub fn apply(project: &Path, choice: TrustChoice) -> Result<AppliedTrust, String> {
    let trust_path = trust_environment(project)?.agent_dir.join("trust.json");
    farcaster_projects::apply(&trust_path, project, choice)
}

pub fn saved_decision(project: &Path) -> Result<Option<(PathBuf, bool)>, String> {
    nearest_decision(
        &trust_environment(project)?.agent_dir.join("trust.json"),
        project,
    )
}

fn has_trust_requiring_resources(project: &Path, home: Option<&Path>) -> Result<bool, String> {
    let project = canonical(project)?;
    if PROJECT_CONFIG_RESOURCES
        .iter()
        .any(|entry| project.join(".pi").join(entry).exists())
    {
        return Ok(true);
    }

    let home_skills = home
        .map(canonical)
        .transpose()?
        .map(|home| home.join(".agents/skills"));
    let mut current = Some(project.as_path());
    while let Some(directory) = current {
        let skills = directory.join(".agents/skills");
        if home_skills.as_deref() != Some(skills.as_path()) && skills.exists() {
            return Ok(true);
        }
        current = directory.parent();
    }
    Ok(false)
}

fn default_project_trust(path: &Path) -> DefaultProjectTrust {
    let Ok(bytes) = fs::read(path) else {
        return DefaultProjectTrust::Ask;
    };
    let Ok(settings) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return DefaultProjectTrust::Ask;
    };
    match settings
        .get("defaultProjectTrust")
        .and_then(|value| value.as_str())
    {
        Some("always") => DefaultProjectTrust::Always,
        Some("never") => DefaultProjectTrust::Never,
        Some("ask") | None => DefaultProjectTrust::Ask,
        Some(_) => DefaultProjectTrust::Ask,
    }
}

struct TrustEnvironment {
    agent_dir: PathBuf,
    home: Option<PathBuf>,
}

fn trust_environment(project: &Path) -> Result<TrustEnvironment, String> {
    trust_environment_from(project, |name| std::env::var_os(name))
}

fn trust_environment_from(
    project: &Path,
    variable: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> Result<TrustEnvironment, String> {
    let home = variable("HOME")
        .map(PathBuf::from)
        .and_then(|path| canonical(&path).ok());
    let root = variable("PI_CODING_AGENT_DIR")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".pi/agent")))
        .ok_or_else(|| "HOME is not set and PI_CODING_AGENT_DIR is not set".to_owned())?;
    let agent_dir = if root.is_absolute() {
        root
    } else {
        project.join(root)
    };
    Ok(TrustEnvironment { agent_dir, home })
}

#[cfg(test)]
#[path = "trust_tests.rs"]
mod tests;
