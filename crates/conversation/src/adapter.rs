//! Translate provider-specific assistant markup at the display boundary.
//! The event stream and stored messages retain their original text.
use std::{path::PathBuf, sync::Arc};

use farcaster_agent_protocol::Backend;

use crate::{TranscriptItem, TranscriptKind};

mod codex;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct GitActions {
    pub cwd: PathBuf,
    pub staged: bool,
    /// An empty list means the reply reported a commit without naming it.
    pub commits: Option<Vec<String>>,
}

enum Presentation {
    Activity(String),
    Reply {
        text: String,
        git: Option<GitActions>,
    },
}

pub(super) fn candidate(backend: Option<Backend>, text: &str) -> bool {
    backend == Some(Backend::Codex) && codex::candidate(text)
}

pub(super) fn searchable_reply(backend: Option<Backend>, text: &str) -> Option<String> {
    match project(backend, text, false) {
        Some(Presentation::Activity(_)) => None,
        Some(Presentation::Reply { text, .. }) => Some(text),
        None => Some(text.to_owned()),
    }
}

fn project(backend: Option<Backend>, text: &str, streaming: bool) -> Option<Presentation> {
    if !candidate(backend, text) {
        return None;
    }
    codex::project(text, streaming)
}

impl TranscriptItem {
    pub(super) fn project_assistant(&mut self, backend: Option<Backend>) {
        if self.kind != TranscriptKind::Assistant {
            return;
        }
        // Only a live tail with possible markup needs its earlier Markdown context.
        let full = (!self.stream_chunks.is_empty() && candidate(backend, &self.text))
            .then(|| self.complete_text());
        let source = full.as_deref().unwrap_or(&self.text);
        let Some(presentation) = project(backend, source, self.streaming) else {
            return;
        };
        match presentation {
            Presentation::Activity(title) => {
                self.kind = TranscriptKind::Tool;
                self.label = title;
                self.stream_chunks = Arc::default();
                self.text.clear();
                self.streaming = false;
            }
            Presentation::Reply { mut text, git } => {
                // A footer arriving late should not replace the already rendered
                // chunks of a long reply. Only the live tail can contain markup.
                let frozen = source.len() - self.text.len();
                if frozen > 0 && text.starts_with(&source[..frozen]) {
                    text.drain(..frozen);
                } else if frozen > 0 {
                    self.stream_chunks = Arc::default();
                }
                self.text = text;
                self.git = git.map(Arc::new);
            }
        }
    }
}

#[cfg(test)]
#[path = "adapter_tests.rs"]
mod tests;
