use std::{
    ffi::{OsStr, OsString},
    io::Write as _,
    path::{Path, PathBuf},
};

use gpui::{Context, Window};

use crate::{app::FarcasterApp, runtime::TaskSettings};

pub(in crate::app) struct AgentTask {
    name: &'static str,
    prompt: &'static str,
    resources: &'static [(&'static str, &'static [u8])],
}

pub(in crate::app) static SETUP_RELAY: AgentTask = AgentTask {
    name: "setup-relay",
    prompt: include_str!("../../prompts/setup-relay.md"),
    resources: &[
        (
            "install-relay.sh",
            include_bytes!("../../scripts/install-relay.sh"),
        ),
        (
            "enable-relay-management.sh",
            include_bytes!("../../scripts/enable-relay-management.sh"),
        ),
    ],
};

static TASKS: &[&AgentTask] = &[&SETUP_RELAY];

impl AgentTask {
    fn message(&self, executable: &Path, context: &serde_json::Value) -> String {
        format!(
            "{}\n\nFarcaster executable path (JSON string): {}\nTask inputs (JSON): {context}",
            self.prompt.trim(),
            serde_json::Value::String(executable.to_string_lossy().into_owned()),
        )
    }
}

fn resource(task: &OsStr, name: &OsStr) -> Option<&'static [u8]> {
    TASKS
        .iter()
        .find(|candidate| task == candidate.name)?
        .resources
        .iter()
        .find_map(|(candidate, bytes)| (name == *candidate).then_some(*bytes))
}

pub(crate) fn print_resource(
    mut args: impl Iterator<Item = OsString>,
) -> Option<std::io::Result<()>> {
    if args.next()? != "--agent-task-resource" {
        return None;
    }
    Some((|| {
        let task = args.next();
        let name = args.next();
        let bytes = task
            .as_deref()
            .zip(name.as_deref())
            .filter(|_| args.next().is_none())
            .and_then(|(task, name)| resource(task, name))
            .ok_or_else(|| std::io::Error::other("Unknown agent task resource"))?;
        std::io::stdout().lock().write_all(bytes)
    })())
}

#[cfg(test)]
#[path = "agent_tasks_tests.rs"]
mod tests;

impl FarcasterApp {
    pub(in crate::app) fn start_agent_task(
        &mut self,
        task: &AgentTask,
        context: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::io::Result<()> {
        let executable: PathBuf = std::env::current_exe()?;
        let identity = self.snapshot.session_identity();
        let settings = TaskSettings {
            project: self.workspace_project(),
            harness: self.active_harness().or(self.sessions.preferred_harness),
            model: identity.model.cloned(),
            effort: identity.effort.map(str::to_owned),
            access_mode: self.snapshot.access_mode_for_new_session(),
        };
        self.close_sheet(window, cx);
        self.submit_agent_task(settings, task.message(&executable, &context), window, cx);
        Ok(())
    }
}
