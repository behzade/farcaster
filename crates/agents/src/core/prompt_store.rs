use super::super::contract::QueuedPrompt;

pub trait PromptStore {
    fn queued(&self) -> Result<Vec<QueuedPrompt>, String>;
    fn begin(&self, id: i64) -> Result<(), String>;
}

pub fn queued(store: &impl PromptStore) -> Result<Vec<QueuedPrompt>, String> {
    store.queued()
}

pub fn begin(store: &impl PromptStore, id: i64) -> Result<(), String> {
    store.begin(id)
}
