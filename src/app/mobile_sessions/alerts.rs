use super::*;
use crate::{app::notification_text, runtime::NotificationKind, sessions::SessionCatalog};
use link::{AlertKind, SessionAlert};
use std::time::Instant;

const MAX_ALERTS: usize = 64;
const RESULT_LIFETIME: Duration = Duration::from_secs(10 * 60);

// Phones retain seen ids across reconnects and desktop restarts.
fn new_id() -> u64 {
    uuid::Uuid::new_v4().as_u64_pair().0
}

struct Entry {
    id: u64,
    created: Instant,
    target: (PathBuf, PathBuf),
    kind: AlertKind,
    preview: Option<String>,
    input_id: Option<u64>,
}

#[derive(Default)]
pub(in crate::app) struct SessionAlerts {
    entries: VecDeque<Entry>,
    current: tokio::sync::watch::Sender<(u64, Vec<SessionAlert<i64>>)>,
}

impl SessionAlerts {
    pub(in crate::app) fn record(
        &mut self,
        target: &(PathBuf, PathBuf),
        kind: NotificationKind,
        viewing_on_desktop: bool,
        preview: &str,
    ) {
        let input_id = kind.input_id();
        let kind = match kind {
            NotificationKind::General => return,
            NotificationKind::Input(_) => AlertKind::Input,
            NotificationKind::Question(_) => AlertKind::Question,
            NotificationKind::Completed => AlertKind::Completed,
            NotificationKind::Failed => AlertKind::Failed,
        };
        // Clear stale results even when the user saw the new one on desktop.
        if input_id.is_none() {
            self.entries
                .retain(|entry| &entry.target != target || entry.input_id.is_some());
        }
        if viewing_on_desktop {
            return;
        }
        self.entries.push_back(Entry {
            id: new_id(),
            created: Instant::now(),
            target: target.clone(),
            kind,
            preview: (!preview.is_empty()).then(|| preview.to_owned()),
            input_id,
        });
        if self.entries.len() > MAX_ALERTS {
            // Drop the oldest result first, even if it's the one just added.
            let oldest = self
                .entries
                .iter()
                .position(|e| e.input_id.is_none())
                .unwrap_or(0);
            self.entries.remove(oldest);
        }
    }

    pub(in crate::app) fn resolve(&mut self, id: u64) {
        self.entries.retain(|entry| entry.input_id != Some(id));
    }

    pub(in crate::app) fn publish_if_watched(&mut self, catalog: &SessionCatalog) {
        if self.current.receiver_count() > 0 {
            self.refresh(catalog);
        }
    }

    fn refresh(&mut self, catalog: &SessionCatalog) {
        self.entries
            .retain(|e| e.input_id.is_some() || e.created.elapsed() < RESULT_LIFETIME);
        let items: Vec<_> = self
            .entries
            .iter()
            .filter_map(|entry| {
                let (path, project) = &entry.target;
                let mut rows = catalog.at_path(path).filter(|row| &row.project == project);
                let row = rows.next()?;
                if rows.next().is_some()
                    || row.archived
                    || row.app_session_id <= 0
                    || !catalog.is_root_row(row)
                {
                    return None;
                }
                Some(SessionAlert {
                    id: entry.id,
                    session: row.app_session_id,
                    title: notification_text::title(&row.title),
                    preview: entry.preview.clone(),
                    kind: entry.kind,
                })
            })
            .collect();
        self.current.send_if_modified(|(revision, previous)| {
            if *previous == items {
                return false;
            }
            *revision = new_id();
            *previous = items;
            true
        });
    }

    pub(super) fn watch(
        &mut self,
        catalog: &SessionCatalog,
        watch: link::AlertWatch,
        cx: &Context<FarcasterApp>,
    ) -> Work {
        // The catalog can learn the session id after the notification arrived.
        self.refresh(catalog);
        let mut updates = self.current.subscribe();
        // Refresh when the oldest result expires even during a long, quiet watch.
        let mut duration = watch.wait();
        if let Some(result) = self.entries.iter().find(|e| e.input_id.is_none()) {
            duration = duration.min(RESULT_LIFETIME.saturating_sub(result.created.elapsed()));
        }
        let wait = cx.background_executor().timer(duration);
        Work::Alerts(Box::pin(async move {
            if Some(updates.borrow().0) == watch.revision {
                tokio::select! {
                    _ = wait => return Response::Current,
                    changed = updates.changed() => if changed.is_err() { return Response::Rejected(Rejection::SessionMissing); }
                }
            }
            let (revision, items) = updates.borrow().clone();
            Response::Alerts { revision, items }
        }))
    }
}

#[cfg(test)]
#[path = "alerts_tests.rs"]
mod tests;
