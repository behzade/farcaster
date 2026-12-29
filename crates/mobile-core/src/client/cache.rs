//! Disposable, device-scoped copies of what the phone last displayed.
//! Drafts, uploads and delivery state live in the durable store, never here.
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use super::*;

const RESIDENT_PAGES: usize = 5;
const SAVED_PAGES: usize = 12;
const MAX_SAVED_BYTES: u64 = 16 * 1024 * 1024;
const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(10);

pub(super) struct Cache {
    root: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    generation: u64,
    recent: VecDeque<Arc<Tail>>,
}

#[derive(Encode, Decode)]
pub(super) struct Tail {
    #[cbor(n(0), with = "farcaster_pairing::storage::session_id")]
    session: MachineSessionId,
    #[n(1)]
    revision: u64,
    #[n(2)]
    first: usize,
    #[cbor(n(3), with = "sessions::shared_rows")]
    rows: Vec<Arc<Row>>,
    #[n(4)]
    context_percent: Option<u8>,
    #[n(5)]
    settled: bool,
    #[cbor(skip)]
    last_saved: Option<Instant>,
}

impl Tail {
    pub(super) fn last(&self) -> Option<&Row> {
        self.rows.last().map(Arc::as_ref)
    }

    fn valid(&self, session: MachineSessionId) -> bool {
        self.session == session
            && self.rows.len() <= sessions::TRANSCRIPT_PAGE_SIZE
            && self.first.checked_add(self.rows.len()).is_some()
            && self
                .rows
                .iter()
                .enumerate()
                .all(|(i, row)| row.index == (self.first + i) as u64)
    }

    fn display(&self) -> HistoryPage {
        HistoryPage {
            // A live page must fetch fresh controls even if its rows haven't changed.
            revision: self.settled.then_some(self.revision),
            first: self.first as u64,
            total: (self.first + self.rows.len()) as u64,
            rows: self.rows.iter().map(|row| row.as_ref().clone()).collect(),
            running: false,
            status: None,
            questions: None,
            context_percent: self.context_percent,
            queued: 0,
            steering: 0,
        }
    }
}

impl State {
    fn keep(&mut self, tail: Arc<Tail>) {
        self.recent.retain(|entry| entry.session != tail.session);
        self.recent.push_front(tail);
        self.recent.truncate(RESIDENT_PAGES);
    }
}

impl Cache {
    pub(super) fn new(directory: &Path) -> Self {
        Self {
            root: directory.join("sessions-v2"),
            state: Mutex::default(),
        }
    }

    fn directory(&self, owner: DeviceId) -> PathBuf {
        self.root.join(owner.to_string())
    }

    fn path(&self, session: MachineSessionId) -> PathBuf {
        self.directory(session.machine)
            .join(session.local.to_string())
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn generation(&self) -> u64 {
        self.state().generation
    }

    fn selection(&self, owner: DeviceId, id: i64) -> Option<Chat> {
        storage::read::<Chat>(&self.directory(owner).join("selection"))
            .ok()?
            .filter(|chat| chat.id == id)
    }

    pub(super) fn catalog(&self, owner: DeviceId, selected: Option<i64>) -> Option<CatalogPage> {
        let directory = self.directory(owner);
        let mut page = storage::read::<CatalogPage>(&directory.join("catalog"))
            .ok()
            .flatten();
        // Search and later pages can select an archived chat absent from page one.
        // Never show a composer for that cached transcript during offline startup.
        if let Some(id) = selected
            && page
                .as_ref()
                .is_none_or(|p| !p.chats.iter().any(|chat| chat.id == id))
            && let Some(chat) = self.selection(owner, id)
        {
            page.get_or_insert_default().chats.push(chat);
        }
        let mut page = page?;
        for chat in &mut page.chats {
            chat.running = false;
            chat.status = None;
            chat.drawer.working = None;
        }
        if let Some(counts) = &mut page.counts {
            counts.active = counts.active.saturating_add(counts.working);
            counts.working = 0;
        }
        Some(page)
    }

    pub(super) fn save_selection(&self, owner: DeviceId, generation: u64, chat: &Chat) {
        let state = self.state();
        if state.generation != generation {
            return;
        }
        if chat.drawer.archived || chat.drawer.awaiting_session {
            let directory = self.directory(owner);
            if fs::create_dir_all(&directory).is_ok() {
                let _ = storage::write(&directory.join("selection"), chat);
            }
        } else {
            self.forget_selection(owner, chat.id);
        }
    }

    fn forget_selection(&self, owner: DeviceId, id: i64) {
        if self.selection(owner, id).is_some() {
            let _ = fs::remove_file(self.directory(owner).join("selection"));
        }
    }

    pub(super) fn projects(&self, owner: DeviceId) -> Vec<Project> {
        storage::read(&self.directory(owner).join("projects"))
            .ok()
            .flatten()
            .unwrap_or_default()
    }

    pub(super) fn save_projects(&self, owner: DeviceId, generation: u64, projects: &[Project]) {
        self.save(owner, generation, "projects", projects);
    }

    pub(super) fn save_catalog(&self, owner: DeviceId, generation: u64, page: &CatalogPage) {
        self.save(owner, generation, "catalog", page);
    }

    fn save(
        &self,
        owner: DeviceId,
        generation: u64,
        name: &str,
        data: &(impl Encode<()> + ?Sized),
    ) {
        let state = self.state();
        let directory = self.directory(owner);
        if state.generation == generation && fs::create_dir_all(&directory).is_ok() {
            let _ = storage::write(&directory.join(name), data);
        }
    }

    pub(super) fn history(&self, session: MachineSessionId) -> Option<HistoryPage> {
        let mut state = self.state();
        let tail = match state.recent.iter().find(|entry| entry.session == session) {
            Some(tail) => tail.clone(),
            None => {
                let tail = storage::read::<Tail>(&self.path(session)).ok()??;
                if !tail.valid(session) {
                    return None;
                }
                let tail = Arc::new(tail);
                state.keep(tail.clone());
                tail
            }
        };
        drop(state);
        Some(tail.display())
    }

    pub(super) fn resident(
        &self,
        session: MachineSessionId,
        revision: Option<u64>,
    ) -> Option<Arc<Tail>> {
        let revision = revision?;
        self.state()
            .recent
            .iter()
            .find(|tail| tail.session == session && tail.revision == revision)
            .cloned()
    }

    pub(super) fn update(
        &self,
        session: MachineSessionId,
        generation: u64,
        previous: Option<&Tail>,
        revision: u64,
        page: &sessions::Transcript,
    ) -> Result<(), MobileError> {
        let start = page.total - page.rows.len();
        let mut rows = Vec::with_capacity(page.total - page.first);
        if page.first < start {
            let prefix = previous
                .and_then(|tail| {
                    let from = page.first.checked_sub(tail.first)?;
                    tail.rows.get(from..start.checked_sub(tail.first)?)
                })
                .ok_or_else(|| MobileError::message("Transcript changed. Reload this chat."))?;
            rows.extend_from_slice(prefix);
        }
        rows.extend_from_slice(&page.rows);
        let settled = history_status(page).is_none()
            && page.question.is_none()
            && page.queued == 0
            && page.steering == 0;
        let now = Instant::now();
        let checkpoint = !page.running
            || previous
                .and_then(|tail| tail.last_saved)
                .is_none_or(|saved| now.duration_since(saved) >= CHECKPOINT_INTERVAL);
        let tail = Tail {
            session,
            revision,
            first: page.first,
            rows,
            settled,
            context_percent: page.context_percent,
            last_saved: previous
                .filter(|_| !checkpoint)
                .map_or(Some(now), |tail| tail.last_saved),
        };
        let mut state = self.state();
        if state.generation != generation {
            return Ok(());
        }
        if checkpoint {
            let dir = self.directory(session.machine);
            if fs::create_dir_all(&dir).is_ok()
                && storage::write(&self.path(session), &tail).is_ok()
            {
                prune(&dir);
            }
        }
        state.keep(Arc::new(tail));
        Ok(())
    }

    // Prevent an older response from overwriting a confirmed change.
    fn begin_change(&self) -> std::sync::MutexGuard<'_, State> {
        let mut state = self.state();
        state.generation = state.generation.wrapping_add(1);
        state
    }

    pub(super) fn order_changed(&self) {
        // Keep the last usable list until the next refresh succeeds.
        drop(self.begin_change());
    }

    // Archive and restore keep the transcript readable even if the desktop
    // disconnects before the next refresh.
    pub(super) fn set_archived(&self, session: MachineSessionId, archived: bool) {
        let _guard = self.begin_change();
        if !archived {
            self.forget_selection(session.machine, session.local);
        }
        let Some(mut page) = self.catalog(session.machine, None) else {
            return;
        };
        if let Some(chat) = page.chats.iter_mut().find(|chat| chat.id == session.local) {
            if chat.drawer.archived == archived {
                return;
            }
            chat.drawer.archived = archived;
            if let Some(counts) = &mut page.counts {
                let active = if chat.drawer.pin.is_some() {
                    &mut counts.pinned
                } else {
                    &mut counts.active
                };
                let (from, to) = if archived {
                    (active, &mut counts.archived)
                } else {
                    (&mut counts.archived, active)
                };
                *from = from.saturating_sub(1);
                *to = to.saturating_add(1);
            }
        } else {
            // Search results can include chats outside this cached page.
            page.counts = None;
        }
        page.next_offset = None;
        let _ = storage::write(&self.directory(session.machine).join("catalog"), &page);
    }

    pub(super) fn invalidate(&self, owner: DeviceId, session: Option<i64>) {
        let mut state = self.begin_change();
        state.recent.retain(|tail| {
            tail.session.machine != owner || session.is_some_and(|id| id != tail.session.local)
        });
        if let Some(id) = session {
            let _ = fs::remove_file(self.path(MachineSessionId::new(owner, id)));
            self.forget_selection(owner, id);
            if let Some(mut page) = self.catalog(owner, None) {
                page.chats.retain(|chat| chat.id != id);
                page.next_offset = None;
                page.counts = None;
                let _ = storage::write(&self.directory(owner).join("catalog"), &page);
            }
        } else {
            let _ = fs::remove_dir_all(self.directory(owner));
        }
    }
}

fn prune(directory: &Path) {
    let Ok(files) = fs::read_dir(directory) else {
        return;
    };
    let mut pages = files
        .flatten()
        .filter_map(|file| {
            file.file_name().to_str()?.parse::<i64>().ok()?;
            let meta = file.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), file.path()))
        })
        .collect::<Vec<_>>();
    pages.sort_unstable_by_key(|(time, ..)| std::cmp::Reverse(*time));
    let mut total = 0;
    for (i, (_, bytes, path)) in pages.into_iter().enumerate() {
        total += bytes;
        if i >= SAVED_PAGES || total > MAX_SAVED_BYTES {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "cache_tests.rs"]
mod tests;
