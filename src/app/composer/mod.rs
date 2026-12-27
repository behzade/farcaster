use super::*;

mod app_state;
pub(in crate::app) use app_state::ComposerState;

pub(in crate::app) mod attachments;

pub(in crate::app) mod completion;
pub(in crate::app) mod file_mentions;
pub(in crate::app) mod highlighting;
mod history;
pub(in crate::app) mod images;
pub(in crate::app) mod pastes;
pub(crate) mod prompt_fragments;
pub(in crate::app) mod queue;
pub(crate) mod sessions;
pub(in crate::app) mod slash_commands;
mod state;
pub(in crate::app) mod submissions;
pub(crate) mod user_invocations;

pub(crate) use images::ComposerImage;
pub(crate) use pastes::ComposerPaste;
