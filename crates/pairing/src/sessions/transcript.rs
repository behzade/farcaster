use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex, Weak},
};

use farcaster_conversation::{RunStatus, TranscriptItem, display::Row};
use serde::{Deserialize, Serialize};

use super::{MAX_RESPONSE_BYTES, QuestionRequest, Response};

// Leave space for the response envelope and the final pagination index.
const PAGE_BUDGET: usize = MAX_RESPONSE_BYTES - 128;
// Includes the escaped label and submission id of a Row::oversized placeholder.
const MIN_ROW_BUDGET: usize = 4 * 1024;

#[derive(Serialize, Deserialize)]
pub struct Transcript<R = Arc<Row>> {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<QuestionRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_percent: Option<u8>,
    pub first: usize,
    pub total: usize,
    pub rows: Vec<R>,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<RunStatus>,
    pub steering: u32,
    pub queued: u32,
}

#[derive(Clone)]
struct CachedRow {
    source: Weak<TranscriptItem>,
    row: Arc<Row>,
    bytes: usize,
    fingerprint: u64,
}

impl CachedRow {
    fn project(index: usize, item: &Arc<TranscriptItem>) -> Result<Self, serde_json::Error> {
        // Avoid parsing megabytes of Markdown when the plain text alone
        // already exceeds the wire limit.
        let text_len = item.text.len() + item.stream_chunks.iter().map(|s| s.len()).sum::<usize>();
        let row = if text_len >= MAX_RESPONSE_BYTES || item.tool_output.len() >= MAX_RESPONSE_BYTES
        {
            Row::oversized(index, item)
        } else {
            Row::from_item(index, item)
        };
        Self::new(Arc::downgrade(item), row)
    }

    fn new(source: Weak<TranscriptItem>, row: Row) -> Result<Self, serde_json::Error> {
        let bytes = serde_json::to_vec(&row)?;
        let mut hash = DefaultHasher::new();
        bytes.hash(&mut hash);
        Ok(Self {
            source,
            row: Arc::new(row),
            bytes: bytes.len(),
            fingerprint: hash.finish(),
        })
    }
}

struct Tail {
    session: i64,
    revision: u64,
    first: usize,
    rows: Vec<CachedRow>,
}

impl Tail {
    fn cached(&self, index: usize, item: &Arc<TranscriptItem>) -> Option<&CachedRow> {
        self.rows
            .get(index.checked_sub(self.first)?)
            .filter(|row| row.source.as_ptr() == Arc::as_ptr(item))
    }

    fn project(
        session: i64,
        source: Transcript<Arc<TranscriptItem>>,
        previous: Option<&Self>,
    ) -> Result<(Self, Transcript), serde_json::Error> {
        let mut page = Transcript {
            first: source.first,
            total: source.total,
            rows: Vec::new(),
            question: source.question,
            context_percent: source.context_percent,
            running: source.running,
            status: source.status,
            steering: source.steering,
            queued: source.queued,
        };
        // Budget the full page even for a delta, so its revision and the next
        // pagination boundary don't depend on which rows the client already has.
        let mut metadata = serde_json::to_vec(&page)?;
        // Never ask the phone to approve a truncated command or set of choices.
        let reserve = if source.rows.is_empty() {
            0
        } else {
            MIN_ROW_BUDGET
        };
        if metadata.len() + reserve > PAGE_BUDGET
            && let Some(request) = page.question.take()
        {
            if request.blocking {
                page.status = Some(RunStatus::NeedsInput);
            }
            metadata = serde_json::to_vec(&page)?;
        }
        let mut remaining = PAGE_BUDGET.saturating_sub(metadata.len());
        let mut prepared = Vec::with_capacity(source.rows.len());
        for (offset, item) in source.rows.iter().enumerate().rev() {
            let index = page.first + offset;
            let row = match previous.and_then(|old| old.cached(index, item)) {
                Some(row) => row.clone(),
                None => CachedRow::project(index, item)?,
            };
            let Some(left) = remaining.checked_sub(row.bytes + 1) else {
                if prepared.is_empty() {
                    // This placeholder only applies to the current page budget.
                    prepared.push(CachedRow::new(Weak::new(), Row::oversized(index, item))?);
                }
                break;
            };
            remaining = left;
            prepared.push(row);
        }
        prepared.reverse();
        if prepared.len() < source.rows.len() {
            page.first += source.rows.len() - prepared.len();
            metadata = serde_json::to_vec(&page)?;
        }
        let mut hash = DefaultHasher::new();
        session.hash(&mut hash);
        metadata.hash(&mut hash);
        for row in &prepared {
            row.fingerprint.hash(&mut hash);
        }
        let tail = Self {
            session,
            revision: hash.finish(),
            first: page.first,
            rows: prepared,
        };
        Ok((tail, page))
    }

    // A sliding window can retain overlapping rows. A shorter transcript or
    // an older start replaces the resident page in full.
    fn retained_prefix(&self, previous: &Self) -> usize {
        let Some(offset) = self.first.checked_sub(previous.first) else {
            return 0;
        };
        let Some(overlap) = previous.rows.get(offset..) else {
            return 0;
        };
        if overlap.len() > self.rows.len() {
            return 0;
        }
        overlap
            .iter()
            .zip(&self.rows)
            .take_while(|(old, new)| old.fingerprint == new.fingerprint)
            .count()
    }
}

/// Keep only the last few display pages. Weak references don't pin the desktop's
/// conversation or its attachments when the user switches sessions.
#[derive(Default)]
pub struct TranscriptCache(Mutex<VecDeque<Arc<Tail>>>);

impl TranscriptCache {
    pub fn respond(
        &self,
        session: i64,
        source: Transcript<Arc<TranscriptItem>>,
        revision: Option<u64>,
    ) -> Result<Response, serde_json::Error> {
        let previous = self
            .0
            .lock()
            .ok()
            .and_then(|cache| cache.iter().find(|entry| entry.session == session).cloned());
        let latest = source.first + source.rows.len() == source.total;
        let (tail, mut page) = Tail::project(session, source, previous.as_deref())?;
        let current = tail.revision;
        let response = if revision == Some(current) {
            Response::Current
        } else {
            let retained = previous
                .filter(|old| latest && Some(old.revision) == revision)
                .map_or(0, |old| tail.retained_prefix(&old));
            page.rows = tail.rows[retained..]
                .iter()
                .map(|row| row.row.clone())
                .collect();
            Response::Transcript {
                revision: current,
                page,
            }
        };
        // Reseed even an unchanged page after desktop restart or eviction.
        if latest && let Ok(mut cache) = self.0.lock() {
            cache.retain(|entry| entry.session != session);
            cache.push_front(Arc::new(tail));
            cache.truncate(4);
        }
        Ok(response)
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;
