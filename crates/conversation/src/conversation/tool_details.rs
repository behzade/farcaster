use std::{borrow::Cow, io::Write, sync::Arc};

use serde_json::Value;

use super::{TranscriptItem, display_tool_name};
use farcaster_agent_protocol::{CommonTool, ToolCategory, ToolMetadata};

#[path = "command_display.rs"]
mod command_display;

#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ToolExecutionState {
    #[default]
    Pending,
    Running,
    Succeeded,
    Failed,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub struct ToolDetails {
    pub name: String,
    pub arguments: Value,
    pub result: Option<Value>,
    pub metadata: ToolMetadata,
    pub state: ToolExecutionState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) viewport: Option<super::viewport::ToolPreview>,
}

impl ToolDetails {
    pub(super) fn from_call(
        name: &str,
        arguments: Option<&Value>,
        metadata: Option<&Value>,
    ) -> Self {
        let arguments = arguments.cloned().unwrap_or(Value::Null);
        let mut metadata: ToolMetadata = metadata
            .cloned()
            .and_then(|value| serde_json::from_value(value).ok())
            .unwrap_or_default();
        if metadata.category.is_none() {
            metadata.category = CommonTool::from_name(name).map(|tool| match tool {
                CommonTool::Read => ToolCategory::Read,
                CommonTool::Write | CommonTool::Edit => ToolCategory::Change,
                CommonTool::Bash => ToolCategory::Execute,
            });
        }
        if metadata.targets.is_empty()
            && matches!(
                metadata.category,
                Some(ToolCategory::Read | ToolCategory::Change)
            )
            && let Some(path) = arguments.get("path").and_then(Value::as_str)
            && !path.is_empty()
        {
            metadata.targets.push(path.to_owned());
        }
        Self {
            name: name.to_owned(),
            arguments,
            result: None,
            metadata,
            state: ToolExecutionState::Pending,
            viewport: None,
        }
    }

    pub fn summary(&self) -> String {
        if let Some(viewport) = &self.viewport {
            return viewport.summary.clone();
        }
        if self.metadata.category == Some(ToolCategory::Execute)
            && let Some(command) = self.display_command()
        {
            return short_summary(&command);
        }
        if let Some(title) = self
            .metadata
            .title
            .as_deref()
            .filter(|title| !title.trim().is_empty())
        {
            return short_summary(title);
        }
        let action = match self.metadata.category {
            Some(ToolCategory::Read) => "Read",
            Some(ToolCategory::Search) => "Search",
            Some(ToolCategory::List) => "List files",
            Some(ToolCategory::Change) => "Change",
            Some(ToolCategory::Execute) => "Run command",
            Some(ToolCategory::Fetch) => "Fetch",
            Some(ToolCategory::Delegate) => "Agent task",
            Some(ToolCategory::Other) | None => {
                return short_summary(&display_tool_name(&self.name));
            }
        };
        if self.metadata.category == Some(ToolCategory::Execute) {
            return action.into();
        }
        match self.metadata.targets.as_slice() {
            [] => action.into(),
            [target] => short_summary(&format!("{action} {target}")),
            targets => format!("{action} {} targets", targets.len()),
        }
    }

    pub fn command_preview(&self) -> Option<&str> {
        self.arguments
            .get("command")
            .and_then(Value::as_str)
            .filter(|command| !command.trim().is_empty())
    }

    pub fn display_command(&self) -> Option<Cow<'_, str>> {
        self.command_preview().map(command_display::display)
    }

    pub fn execution_command(&self) -> Option<Cow<'_, str>> {
        (self.metadata.category == Some(ToolCategory::Execute))
            .then(|| self.display_command())
            .flatten()
    }

    /// Omit separately displayed fields only when the row body is the formatted argument object.
    pub fn remaining_arguments(
        &self,
        rendered: &str,
        exclude: impl Fn(&str, &Value) -> bool,
    ) -> Option<String> {
        use super::tools::format_tool_arguments;

        let fields = self.arguments.as_object()?;
        if !fields.iter().any(|(name, value)| exclude(name, value))
            || format_tool_arguments(&self.name, &self.arguments) != rendered
        {
            return None;
        }
        let remaining: serde_json::Map<_, _> = fields
            .iter()
            .filter(|(name, value)| !exclude(name, value))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        Some(if remaining.is_empty() {
            String::new()
        } else {
            format_tool_arguments(&self.name, &Value::Object(remaining))
        })
    }

    pub fn inspection_text(&self) -> String {
        let mut text = Vec::new();
        self.write_inspection(&mut text)
            .expect("writing tool JSON to memory cannot fail");
        String::from_utf8(text).expect("JSON inspection text is UTF-8")
    }

    pub fn write_inspection(&self, mut writer: impl Write) -> std::io::Result<()> {
        write!(writer, "Tool: {}\n\nArguments:\n", self.name)?;
        serde_json::to_writer_pretty(&mut writer, &self.arguments)?;
        if let Some(result) = &self.result {
            writer.write_all(b"\n\nResult:\n")?;
            serde_json::to_writer_pretty(&mut writer, result)?;
        }
        if let Some(native) = &self.metadata.native {
            writer.write_all(b"\n\nNative data:\n")?;
            serde_json::to_writer_pretty(&mut writer, native)?;
        }
        Ok(())
    }
}

impl TranscriptItem {
    pub fn tool_execution_state(&self) -> Option<ToolExecutionState> {
        if self.is_error {
            Some(ToolExecutionState::Failed)
        } else if self.streaming {
            Some(ToolExecutionState::Running)
        } else if let Some(details) = &self.tool_details {
            Some(details.state)
        } else {
            (!self.tool_output.is_empty()).then_some(ToolExecutionState::Succeeded)
        }
    }

    pub(super) fn finish_tool(&mut self, is_error: bool) {
        self.streaming = false;
        self.is_error = is_error;
        if let Some(details) = self.tool_details.as_mut().map(Arc::make_mut) {
            details.state = if is_error {
                ToolExecutionState::Failed
            } else {
                ToolExecutionState::Succeeded
            };
        }
    }
}

#[cfg(test)]
#[path = "tool_details_tests.rs"]
mod tests;

fn short_summary(text: &str) -> String {
    let mut summary = text
        .chars()
        .take_while(|ch| *ch != '\n')
        .take(96)
        .collect::<String>();
    if summary.len() < text.len() {
        summary.push('…');
    }
    summary
}
