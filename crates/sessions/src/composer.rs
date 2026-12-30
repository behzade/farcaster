use std::{collections::HashMap, future::Future, ops::Range, path::Path, pin::Pin, sync::Arc};

const MAX_HISTORY: usize = 100;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ComposerRecord<A> {
    pub target: String,
    pub text: String,
    pub text_revision: Option<String>,
    pub cursor: usize,
    pub selection_start: usize,
    pub selection_end: usize,
    pub history: Arc<Vec<String>>,
    pub attachments: Vec<A>,
}

impl<A> Default for ComposerRecord<A> {
    fn default() -> Self {
        Self {
            target: String::new(),
            text_revision: None,
            text: String::new(),
            cursor: 0,
            selection_start: 0,
            selection_end: 0,
            history: Arc::default(),
            attachments: Vec::new(),
        }
    }
}

pub trait ComposerPersistence<A>: Send {
    fn save(&self, record: ComposerRecord<A>);
    fn delete(&self, target: String);
    fn promote(&self, from: String, record: ComposerRecord<A>) {
        // Desktop draft and session names may resolve to the same storage row.
        self.delete(from);
        self.save(record);
    }
    fn flush(&self) -> Pin<Box<dyn Future<Output = Result<(), String>>>>;
    fn revision(&self) -> u64;
}

#[cfg(any(test, feature = "test-support"))]
struct NoopPersistence;

#[cfg(any(test, feature = "test-support"))]
impl<A> ComposerPersistence<A> for NoopPersistence {
    fn save(&self, _record: ComposerRecord<A>) {}
    fn delete(&self, _target: String) {}
    fn flush(&self) -> Pin<Box<dyn Future<Output = Result<(), String>>>> {
        Box::pin(async { Ok(()) })
    }
    fn revision(&self) -> u64 {
        0
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ComposerSnapshot {
    pub text: String,
    pub cursor: usize,
    pub selection: Range<usize>,
}

impl ComposerSnapshot {
    pub fn new(text: String, cursor: usize, selection: Range<usize>) -> Self {
        let len = text.len();
        let mut selection = selection.start.min(len)..selection.end.min(len);
        if selection.start > selection.end {
            selection = selection.end..selection.start;
        }
        Self {
            text,
            cursor: cursor.min(len),
            selection,
        }
    }

    pub fn restore_range(&self) -> Range<usize> {
        if !self.selection.is_empty() && self.cursor == self.selection.start {
            self.selection.end..self.selection.start
        } else if self.selection.is_empty() {
            self.cursor..self.cursor
        } else {
            self.selection.clone()
        }
    }
}

struct SessionComposer<A> {
    text_revision: uuid::Uuid,
    composer: ComposerSnapshot,
    attachments: Vec<A>,
    history: Arc<Vec<String>>,
    // Local submissions can be ahead of the transcript. Share its last
    // normalized history until a submission changes the local copy.
    transcript_history: Option<Arc<Vec<String>>>,
    history_index: Option<usize>,
    history_draft: Option<ComposerSnapshot>,
}

impl<A> Default for SessionComposer<A> {
    fn default() -> Self {
        Self {
            text_revision: uuid::Uuid::nil(),
            composer: ComposerSnapshot::default(),
            attachments: Vec::new(),
            history: Arc::default(),
            transcript_history: None,
            history_index: None,
            history_draft: None,
        }
    }
}

impl<A: Clone + Eq> SessionComposer<A> {
    fn from_record(record: ComposerRecord<A>) -> Self {
        Self {
            text_revision: record
                .text_revision
                .and_then(|v| v.parse().ok())
                .unwrap_or_default(),
            composer: ComposerSnapshot::new(
                record.text,
                record.cursor,
                record.selection_start..record.selection_end,
            ),
            history: record.history,
            transcript_history: None,
            attachments: record.attachments,
            history_index: None,
            history_draft: None,
        }
    }

    fn replace_snapshot(&mut self, snapshot: ComposerSnapshot) {
        if self.composer.text != snapshot.text {
            self.text_revision = uuid::Uuid::new_v4();
        }
        self.composer = snapshot;
    }

    fn record(&self, target: String) -> ComposerRecord<A> {
        ComposerRecord {
            target,
            text: self.composer.text.clone(),
            text_revision: Some(self.text_revision.to_string()),
            cursor: self.composer.cursor,
            selection_start: self.composer.selection.start,
            selection_end: self.composer.selection.end,
            history: self.history.clone(),
            attachments: self.attachments.clone(),
        }
    }

    fn exit_history(&mut self) {
        self.history_index = None;
        self.history_draft = None;
    }

    fn add_history(&mut self, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() || self.history.first().is_some_and(|entry| entry == text) {
            return false;
        }
        let history = Arc::make_mut(&mut self.history);
        history.insert(0, text.to_owned());
        history.truncate(MAX_HISTORY);
        true
    }
}

pub struct ComposerSessions<A> {
    current_buffer: String,
    sessions: HashMap<String, SessionComposer<A>>,
    persistence: Box<dyn ComposerPersistence<A>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HistoryNavigation {
    PassThrough,
    Handled(Option<ComposerSnapshot>),
}

impl<A: Clone + Eq> ComposerSessions<A> {
    pub fn new(
        current_target: String,
        records: Vec<ComposerRecord<A>>,
        persistence: Box<dyn ComposerPersistence<A>>,
    ) -> Self {
        let sessions = records
            .into_iter()
            .map(|record| (record.target.clone(), SessionComposer::from_record(record)))
            .collect();
        Self {
            current_buffer: current_target,
            sessions,
            persistence,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(current_target: String) -> Self {
        Self::new(current_target, Vec::new(), Box::new(NoopPersistence))
    }

    pub fn flush(&self) -> Pin<Box<dyn Future<Output = Result<(), String>>>> {
        self.persistence.flush()
    }

    pub fn persistence_revision(&self) -> u64 {
        self.persistence.revision()
    }

    pub fn current(&self) -> ComposerSnapshot {
        self.sessions
            .get(&self.current_buffer)
            .map(|session| session.composer.clone())
            .unwrap_or_default()
    }

    /// Runtime command address. Several harnesses may use the same locator.
    pub fn current_target(&self) -> &str {
        composer_command_target(&self.current_buffer)
    }

    pub fn current_buffer(&self) -> &str {
        &self.current_buffer
    }

    /// Both names address the same SQLite row. Deleting the old name would erase it.
    pub fn bind_legacy_buffer(&mut self, from: &str, buffer: &str) {
        if let Some(session) = self.sessions.remove(from) {
            self.sessions.entry(buffer.to_owned()).or_insert(session);
        }
        if self.current_buffer == from {
            self.current_buffer = buffer.to_owned();
        }
    }

    pub fn buffers_for_target(&self, target: &str) -> Vec<String> {
        self.sessions
            .keys()
            .filter(|buffer| *buffer != &self.current_buffer)
            .chain(std::iter::once(&self.current_buffer))
            .filter(|buffer| composer_command_target(buffer) == target)
            .cloned()
            .collect()
    }

    pub fn saved_attachments(&self) -> impl Iterator<Item = (&String, &[A])> {
        self.sessions
            .iter()
            .filter(|(_, session)| !session.attachments.is_empty())
            .map(|(target, session)| (target, session.attachments.as_slice()))
    }

    pub fn text_for(&self, target: &str) -> &str {
        self.sessions
            .get(target)
            .map_or("", |session| session.composer.text.as_str())
    }

    pub fn attachments_for(&self, target: &str) -> &[A] {
        self.sessions
            .get(target)
            .map_or(&[], |session| session.attachments.as_slice())
    }

    pub fn set_attachments(&mut self, target: &str, attachments: Vec<A>) {
        let session = self.sessions.entry(target.to_owned()).or_default();
        if session.attachments != attachments {
            session.attachments = attachments;
            self.persistence.save(session.record(target.to_owned()));
        }
    }

    /// Populate attachments already in storage without writing the record back.
    pub fn restore_attachments(&mut self, target: &str, attachments: Vec<A>) {
        self.sessions
            .entry(target.to_owned())
            .or_default()
            .attachments = attachments;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn snapshot_for(&self, target: &str) -> ComposerSnapshot {
        self.sessions
            .get(target)
            .map(|session| session.composer.clone())
            .unwrap_or_default()
    }

    /// Compare and replace text without changing attachments, history or another buffer.
    pub fn sync_text(
        &mut self,
        buffer: &str,
        change: Option<(&str, &str)>,
    ) -> (String, String, bool) {
        let session = self.sessions.entry(buffer.to_owned()).or_default();
        let mut changed = false;
        if let Some((revision, text)) = change
            && uuid::Uuid::parse_str(revision).ok() == Some(session.text_revision)
            && session.composer.text != text
        {
            session.replace_snapshot(ComposerSnapshot::new(
                text.into(),
                text.len(),
                text.len()..text.len(),
            ));
            session.exit_history();
            self.persistence.save(session.record(buffer.to_owned()));
            changed = true;
        }
        (
            session.text_revision.to_string(),
            session.composer.text.clone(),
            changed,
        )
    }

    pub fn buffer_record(&self, target: &str) -> Option<ComposerRecord<A>> {
        self.sessions
            .get(target)
            .map(|session| session.record(target.to_owned()))
    }

    pub fn resave_buffer(&self, target: &str) {
        if let Some(record) = self.buffer_record(target) {
            self.persistence.save(record);
        }
    }

    pub fn capture_current(&mut self, snapshot: ComposerSnapshot) {
        let target = self.current_buffer.clone();
        let session = self.sessions.entry(target.clone()).or_default();
        if session.composer == snapshot {
            return;
        }
        session.replace_snapshot(snapshot);
        self.persistence.save(session.record(target));
    }

    pub fn switch_to(&mut self, target: String, current: ComposerSnapshot) -> ComposerSnapshot {
        self.capture_current(current);
        self.exit_history();
        self.current_buffer = target;
        self.current()
    }

    pub fn discard_and_switch(&mut self, target: &str, next: String) -> ComposerSnapshot {
        self.sessions.remove(target);
        self.persistence.delete(target.to_owned());
        self.current_buffer = next;
        self.current()
    }

    pub fn remove(&mut self, target: &str) {
        self.sessions.remove(target);
        self.persistence.delete(target.to_owned());
    }

    pub fn promote(&mut self, from: &str, to: String) {
        if from == to {
            return;
        }
        let Some(source) = self.sessions.remove(from) else {
            if self.current_buffer == from {
                self.current_buffer = to;
            }
            self.persistence.delete(from.to_owned());
            return;
        };
        let target = self.sessions.entry(to.clone()).or_default();
        if !source.composer.text.is_empty() || target.composer.text.is_empty() {
            target.replace_snapshot(source.composer);
        }
        if !source.history.is_empty() {
            target.history = source.history;
            target.transcript_history = source.transcript_history;
        }
        target.attachments.extend(source.attachments);
        if self.current_buffer == from {
            self.current_buffer = to.clone();
        }
        self.persistence.promote(from.to_owned(), target.record(to));
    }

    pub fn record_submission(&mut self, target: &str, text: &str) {
        let session = self.sessions.entry(target.to_owned()).or_default();
        let changed = session.add_history(text);
        session.exit_history();
        if changed {
            self.persistence.save(session.record(target.to_owned()));
        }
    }

    pub fn clear_submitted_text(&mut self, target: &str, text: &str) -> bool {
        let Some(session) = self.sessions.get_mut(target) else {
            return false;
        };
        if session.composer.text != text {
            return false;
        }
        session.replace_snapshot(ComposerSnapshot::default());
        session.exit_history();
        self.persistence.save(session.record(target.to_owned()));
        true
    }

    pub fn restore_submitted_text(
        &mut self,
        target: &str,
        text: String,
    ) -> Option<ComposerSnapshot> {
        let session = self.sessions.entry(target.to_owned()).or_default();
        if !session.composer.text.is_empty() {
            return None;
        }
        let cursor = text.len();
        session.replace_snapshot(ComposerSnapshot::new(text, cursor, cursor..cursor));
        self.persistence.save(session.record(target.to_owned()));
        Some(session.composer.clone())
    }

    pub fn append_to_draft(&mut self, target: &str, text: &str) -> ComposerSnapshot {
        let session = self.sessions.entry(target.to_owned()).or_default();
        if !session.composer.text.is_empty() {
            session.composer.text.push_str("\n\n");
        }
        session.composer.text.push_str(text);
        session.text_revision = uuid::Uuid::new_v4();
        session.exit_history();
        self.persistence.save(session.record(target.to_owned()));
        session.composer.clone()
    }

    pub fn sync_history<'a>(
        &mut self,
        target: &str,
        messages_newest_first: impl Iterator<Item = &'a str>,
    ) {
        let mut messages = messages_newest_first.peekable();
        if messages.peek().is_none() {
            return;
        }
        let mut history = Vec::with_capacity(MAX_HISTORY);
        for message in messages {
            let message = message.trim();
            if !message.is_empty() && history.last().is_none_or(|entry| *entry != message) {
                history.push(message);
                if history.len() == MAX_HISTORY {
                    break;
                }
            }
        }
        let session = self.sessions.entry(target.to_owned()).or_default();
        if session
            .transcript_history
            .as_ref()
            .is_some_and(|previous| previous.as_slice() == history.as_slice())
        {
            return;
        }
        if session.history.as_slice() != history.as_slice() {
            session.history = Arc::new(history.into_iter().map(str::to_owned).collect());
            session.exit_history();
            self.persistence.save(session.record(target.to_owned()));
        }
        session.transcript_history = Some(session.history.clone());
    }

    pub fn exit_history(&mut self) {
        if let Some(session) = self.sessions.get_mut(&self.current_buffer) {
            session.exit_history();
        }
    }

    fn is_browsing_history(&self) -> bool {
        self.sessions
            .get(&self.current_buffer)
            .is_some_and(|session| session.history_index.is_some())
    }

    pub fn navigate_history(&mut self, key: &str, current: ComposerSnapshot) -> HistoryNavigation {
        let before_cursor = current.text.get(..current.cursor).unwrap_or_default();
        let after_cursor = current.text.get(current.cursor..).unwrap_or_default();
        let browsing = self.is_browsing_history();
        match key {
            "up" if !before_cursor.contains('\n') => {
                HistoryNavigation::Handled(self.previous_history(current))
            }
            "down" if browsing && !after_cursor.contains('\n') => {
                HistoryNavigation::Handled(self.next_history())
            }
            _ => HistoryNavigation::PassThrough,
        }
    }

    pub fn previous_history(&mut self, current: ComposerSnapshot) -> Option<ComposerSnapshot> {
        let target = self.current_buffer.clone();
        let session = self.sessions.entry(target.clone()).or_default();
        let next = session
            .history_index
            .map_or(0, |index| index.saturating_add(1));
        if next >= session.history.len() {
            return None;
        }
        if session.history_index.is_none() {
            session.history_draft = Some(current);
        }
        session.history_index = Some(next);
        let text = session.history[next].clone();
        session.replace_snapshot(ComposerSnapshot::new(text, 0, 0..0));
        self.persistence.save(session.record(target));
        Some(session.composer.clone())
    }

    fn next_history(&mut self) -> Option<ComposerSnapshot> {
        let target = self.current_buffer.clone();
        let session = self.sessions.get_mut(&target)?;
        let index = session.history_index?;
        let snapshot = if index == 0 {
            session.history_index = None;
            session.history_draft.take().unwrap_or_default()
        } else {
            let next = index - 1;
            session.history_index = Some(next);
            let text = session.history[next].clone();
            let cursor = text.len();
            ComposerSnapshot::new(text, cursor, cursor..cursor)
        };
        session.replace_snapshot(snapshot);
        self.persistence.save(session.record(target));
        Some(session.composer.clone())
    }
}

pub fn draft_target(id: &str) -> String {
    format!("draft:{id}")
}

pub fn session_target(path: &Path) -> String {
    format!("session:{}", path.display())
}

pub fn session_buffer(harness: farcaster_contracts::Backend, path: &Path) -> String {
    format!("composer:{harness}:session:{}", path.display())
}

pub fn composer_buffer_parts(buffer: &str) -> Option<(farcaster_contracts::Backend, &str)> {
    let (harness, target) = buffer.strip_prefix("composer:")?.split_once(':')?;
    session_path(target)?;
    Some((harness.parse().ok()?, target))
}

pub fn composer_command_target(buffer: &str) -> &str {
    composer_buffer_parts(buffer).map_or(buffer, |(_, target)| target)
}

pub fn project_target(path: &Path) -> String {
    format!("project:{}", path.display())
}

pub fn draft_id(target: &str) -> Option<&str> {
    target.strip_prefix("draft:")
}

pub fn session_path(target: &str) -> Option<&Path> {
    target.strip_prefix("session:").map(Path::new)
}

#[cfg(test)]
#[path = "composer_tests.rs"]
mod tests;
