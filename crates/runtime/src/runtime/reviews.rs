use super::*;
use crate::reviews::{artifact, presentation::TranscriptPresentation};

#[derive(Default)]
pub(super) struct ReviewProjection {
    source: crate::conversation::TranscriptCursor,
    project: PathBuf,
    document: Arc<TranscriptPresentation>,
}

impl ReviewProjection {
    pub(super) fn apply(&mut self, snapshot: &mut RuntimeSnapshot) {
        let source = &snapshot.conversation;
        let mut changed = source.items.read_changes(&mut self.source);
        if self.project != snapshot.project {
            self.project.clone_from(&snapshot.project);
            changed = Some(0);
        }
        if let Some(start) = changed {
            let document = Arc::make_mut(&mut self.document);
            let suffix = source
                .items
                .iter_from(start)
                .map(|item| artifact::hydrated_row(item, &self.project));
            document.items.splice(start..document.items.len(), suffix);
        }
        if self.document.active_start != source.active_run_start()
            || !Arc::ptr_eq(&self.document.completed_runs, &source.completed_runs)
        {
            Arc::make_mut(&mut self.document).update_runs(source);
        }
        snapshot.transcript = Some(self.document.clone());
    }
}

#[cfg(test)]
#[path = "reviews_tests.rs"]
mod tests;
