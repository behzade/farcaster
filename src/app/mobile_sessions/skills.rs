use super::*;
use crate::{
    app::composer::user_invocations::invocable_commands,
    protocol::{SlashCommand, SlashCommandSource},
};

fn choices(harness: Backend, commands: &[SlashCommand]) -> Vec<link::SkillChoice> {
    let inline = crate::agents::supports_inline_skills(harness);
    invocable_commands(commands)
        .into_iter()
        .filter(|(alias, command)| {
            command.source == SlashCommandSource::Skill
                && !alias.is_empty()
                && command.name.len() <= 256
                && !alias.chars().any(|c| c.is_whitespace() || c.is_control())
        })
        .take(1024)
        .map(|(alias, command)| link::SkillChoice {
            alias: inline.then_some(alias),
            command: command.name.clone(),
            description: command
                .description
                .as_deref()
                .map(|text| text[..text.floor_char_boundary(512)].to_owned()),
        })
        .collect()
}

pub(super) fn known(
    snapshot: &RuntimeSnapshot,
    project: &Path,
    harness: Backend,
    profile: Option<&str>,
) -> Option<Vec<link::SkillChoice>> {
    (!snapshot.commands.is_empty() && setup::snapshot_matches(snapshot, project, harness, profile))
        .then(|| choices(harness, &snapshot.commands))
}

pub(super) fn discover(
    config: &crate::agents::AgentLaunchConfig,
    harness: Backend,
    project: &Path,
) -> Result<Response, String> {
    let commands = crate::agents::invocation_commands(config, harness, project)?;
    Ok(Response::Skills(choices(harness, &commands)))
}

impl MobileTarget {
    pub(super) fn known_skills(
        &self,
        snapshot: &RuntimeSnapshot,
    ) -> Option<Vec<link::SkillChoice>> {
        known(
            snapshot,
            &self.project,
            self.harness,
            self.profile.as_deref(),
        )
    }

    pub(super) async fn session_skills(
        &self,
        snapshots: MobileInspection,
    ) -> Option<Vec<link::SkillChoice>> {
        let (snapshot, _) = snapshots.recv().await.ok()?;
        self.known_skills(snapshot.as_deref()?)
    }
}

impl FarcasterApp {
    pub(super) fn mobile_skills(&self, id: i64) -> Work {
        let Some(target) = self.mobile_target(id) else {
            return Work::Ready(Response::Rejected(Rejection::SessionMissing));
        };
        if !target.trusted() {
            return Work::Ready(reject("Approve project access on the desktop first."));
        }
        let row = self.mobile_session(id);
        let mode = self.mobile_access_mode(&target, row);
        let profiles = self.settings.harness_profiles.clone();
        let snapshots = row.map(|session| self.inspect_mobile_session(session));
        Work::Skills(Box::pin(async move {
            if let Some(snapshots) = snapshots
                && let Some(skills) = target.session_skills(snapshots).await
            {
                return Response::Skills(skills);
            }
            setup::mobile_launch_config(profiles, target.profile)
                .and_then(|mut config| {
                    config.access_mode = mode;
                    discover(&config, target.harness, &target.project)
                })
                .unwrap_or_else(|error| Response::Rejected(error.into()))
        }))
    }
}

#[cfg(test)]
#[path = "skills_tests.rs"]
mod tests;
