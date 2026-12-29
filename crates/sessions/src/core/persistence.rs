use std::path::Path;

use super::super::contract::SessionSummary;
use super::super::draft::DraftSession;

pub trait DraftStore {
    fn load_drafts(&self) -> Result<Vec<DraftSession>, String>;
    fn save_draft(&mut self, draft: &DraftSession) -> Result<i64, String>;
    fn remove_draft(&mut self, id: &str) -> Result<(), String>;
}

pub fn load_drafts(store: &impl DraftStore) -> Result<Vec<DraftSession>, String> {
    store.load_drafts()
}

pub fn save_draft(store: &mut impl DraftStore, draft: &DraftSession) -> Result<i64, String> {
    store.save_draft(draft)
}

pub fn remove_draft(store: &mut impl DraftStore, id: &str) -> Result<(), String> {
    store.remove_draft(id)
}

pub trait SessionStore {
    fn cached(&self, query: &str) -> Result<Vec<SessionSummary>, String>;
    fn index(&mut self, sessions: &[SessionSummary], prune_missing: bool) -> Result<(), String>;
    fn set_archived(&self, path: &Path, archived: bool) -> Result<(), String>;
}

pub fn cached(store: &impl SessionStore, query: &str) -> Result<Vec<SessionSummary>, String> {
    store.cached(query)
}

pub fn index(
    store: &mut impl SessionStore,
    sessions: &[SessionSummary],
    prune_missing: bool,
) -> Result<(), String> {
    store.index(sessions, prune_missing)
}

pub fn set_archived(store: &impl SessionStore, path: &Path, archived: bool) -> Result<(), String> {
    store.set_archived(path, archived)
}
