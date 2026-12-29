use std::{
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::{Arc, Mutex, Weak},
};

use farcaster_conversation::{RunStatus, TranscriptItem, TranscriptKind, display::Row};
use minicbor::{Decode, Encode};

use super::{Error, MAX_RESPONSE_BYTES, QuestionRequest, Response, fingerprint};

// Leave space for the response envelope and the final pagination index.
const PAGE_BUDGET: usize = MAX_RESPONSE_BYTES - 128;
// Includes the label and submission id of a Row::oversized placeholder.
const MIN_ROW_BUDGET: usize = 4 * 1024;

#[derive(Clone, Copy, Default, Encode, Decode)]
pub enum TranscriptQuery {
    #[default]
    #[n(0)]
    Latest,
    #[n(1)]
    Before(#[n(0)] usize),
    #[n(2)]
    Refresh {
        #[n(0)]
        revision: u64,
        /// Only a reader holding the last row can apply an edit to it.
        #[n(1)]
        edit_last: bool,
    },
}

impl TranscriptQuery {
    pub fn before(self) -> Option<usize> {
        match self {
            Self::Before(end) => Some(end),
            _ => None,
        }
    }
}

#[derive(Encode, Decode)]
pub struct Transcript<R = Row> {
    #[n(0)]
    pub question: Option<QuestionRequest>,
    #[n(1)]
    pub context_percent: Option<u8>,
    #[n(2)]
    pub first: usize,
    #[n(3)]
    pub total: usize,
    #[cbor(
        n(4),
        with = "shared_rows",
        encode_bound = "R: Encode<Ctx>",
        decode_bound = "R: Decode<'bytes, Ctx>"
    )]
    pub rows: Vec<Arc<R>>,
    #[n(5)]
    pub running: bool,
    #[n(6)]
    pub status: Option<RunStatus>,
    #[n(7)]
    pub steering: u32,
    #[n(8)]
    pub queued: u32,
}

#[derive(Encode, Decode)]
pub struct TranscriptDelta {
    #[n(0)]
    base: u64,
    #[n(1)]
    revision: u64,
    #[n(2)]
    first: usize,
    #[cbor(n(3), with = "minicbor::bytes")]
    checksum: [u8; 8],
    #[n(4)]
    running: bool,
    #[n(5)]
    status: Option<RunStatus>,
    #[n(6)]
    context_percent: Option<u8>,
    #[n(7)]
    steering: u32,
    #[n(8)]
    queued: u32,
    #[n(9)]
    streaming: bool,
    #[n(10)]
    text: Edit,
    #[n(11)]
    output: Edit,
    #[n(12)]
    html: Option<Edit>,
}

#[derive(Encode, Decode)]
struct Edit {
    #[n(0)]
    keep: usize,
    #[n(1)]
    suffix: String,
}

impl Edit {
    fn between(old: &str, new: &str) -> Self {
        if let Some(suffix) = new.strip_prefix(old) {
            return Self {
                keep: old.len(),
                suffix: suffix.to_owned(),
            };
        }
        let bytes = old
            .bytes()
            .zip(new.bytes())
            .take_while(|(a, b)| a == b)
            .count();
        let keep = new.floor_char_boundary(bytes);
        Self {
            keep,
            suffix: new[keep..].to_owned(),
        }
    }

    fn apply(mut self, old: &str) -> Result<String, Error> {
        let prefix = old.get(..self.keep).ok_or(Error::Protocol)?;
        self.suffix.insert_str(0, prefix);
        Ok(self.suffix)
    }
}

// Plain paragraphs omit their HTML. If formatting starts halfway through
// a reply, the existing text still supplies the start of the paragraph.
fn html_base(row: &Row) -> std::borrow::Cow<'_, str> {
    match &row.html {
        Some(html) => html.as_str().into(),
        None => format!("<p>{}", row.text).into(),
    }
}

impl TranscriptDelta {
    fn between(base: u64, old: &Row, tail: &Tail, page: &Transcript) -> Option<Self> {
        let [new] = page.rows.as_slice() else {
            return None;
        };
        // Questions, new rows and changes to tool state use the regular page.
        if page.question.is_some()
            || old.index != new.index
            || old.kind != new.kind
            || old.label != new.label
            || old.attachments != new.attachments
            || old.activity != new.activity
            || old.tool != new.tool
            || old.submission_id != new.submission_id
        {
            return None;
        }
        let text = Edit::between(&old.text, &new.text);
        let output = Edit::between(&old.output, &new.output);
        let html = new
            .html
            .as_ref()
            .map(|markup| Edit::between(&html_base(old), markup));
        if text.keep + output.keep + html.as_ref().map_or(0, |edit| edit.keep) == 0 {
            return None;
        }
        Some(Self {
            base,
            revision: tail.revision,
            first: page.first,
            checksum: tail.rows.last()?.fingerprint,
            running: page.running,
            status: page.status,
            context_percent: page.context_percent,
            steering: page.steering,
            queued: page.queued,
            streaming: new.streaming,
            text,
            output,
            html,
        })
    }

    pub fn expand(self, revision: u64, old: &Row) -> Result<(u64, Transcript), Error> {
        if self.base != revision {
            return Err(Error::Protocol);
        }
        let total = usize::try_from(old.index)
            .ok()
            .and_then(|i| i.checked_add(1))
            .ok_or(Error::Protocol)?;
        let row = Row {
            index: old.index,
            kind: old.kind,
            label: old.label.clone(),
            attachments: old.attachments.clone(),
            activity: old.activity.clone(),
            tool: old.tool.clone(),
            submission_id: old.submission_id.clone(),
            streaming: self.streaming,
            text: self.text.apply(&old.text)?,
            output: self.output.apply(&old.output)?,
            html: self
                .html
                .map(|edit| edit.apply(&html_base(old)))
                .transpose()?,
        };
        let (bytes, checksum) = measure_row(&row)?;
        let mut page = Transcript {
            first: self.first,
            total,
            rows: Vec::new(),
            question: None,
            context_percent: self.context_percent,
            running: self.running,
            status: self.status,
            steering: self.steering,
            queued: self.queued,
        };
        let metadata = metadata_bytes(&page)?;
        if bytes + metadata.len() > PAGE_BUDGET || checksum != self.checksum {
            return Err(Error::Protocol);
        }
        page.rows.push(Arc::new(row));
        Ok((self.revision, page))
    }
}

fn metadata_bytes(page: &Transcript) -> Result<Vec<u8>, Error> {
    minicbor::to_vec(page).map_err(|_| Error::Protocol)
}

// Measure the actual CBOR row without copying a growing reply. An older
// reader that dropped new fields can still fall back to a full page.
fn measure_row(row: &Row) -> Result<(usize, [u8; 8]), Error> {
    let mut hash = blake3::Hasher::new();
    minicbor::encode(row, minicbor::encode::write::Writer::new(&mut hash))
        .map_err(|_| Error::Protocol)?;
    Ok((hash.count() as usize, fingerprint(hash.finalize())))
}

#[derive(Clone)]
struct CachedRow {
    source: Weak<TranscriptItem>,
    row: Arc<Row>,
    bytes: usize,
    fingerprint: [u8; 8],
}

impl CachedRow {
    fn project(
        index: usize,
        item: &Arc<TranscriptItem>,
        client: Option<&String>,
    ) -> Result<Self, Error> {
        // Avoid parsing megabytes of Markdown when the plain text alone
        // already exceeds the wire limit.
        let text_len = item.text.len() + item.stream_chunks.iter().map(|s| s.len()).sum::<usize>();
        let row = if text_len >= MAX_RESPONSE_BYTES || item.tool_output.len() >= MAX_RESPONSE_BYTES
        {
            Row::oversized(index, item)
        } else {
            Row::from_item(index, item)
        };
        Self::new(Arc::downgrade(item), row, client)
    }

    fn new(
        source: Weak<TranscriptItem>,
        mut row: Row,
        client: Option<&String>,
    ) -> Result<Self, Error> {
        if let Some(client) = client {
            row.submission_id = Some(client.clone());
        }
        let (bytes, fingerprint) = measure_row(&row)?;
        Ok(Self {
            source,
            row: Arc::new(row),
            bytes,
            fingerprint,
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
        source: Transcript<TranscriptItem>,
        previous: Option<&Self>,
        clients: &HashMap<String, String>,
    ) -> Result<(Self, Transcript), Error> {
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
        let mut metadata = metadata_bytes(&page)?;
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
            metadata = metadata_bytes(&page)?;
        }
        let mut remaining = PAGE_BUDGET.saturating_sub(metadata.len());
        let mut prepared = Vec::with_capacity(source.rows.len());
        for (offset, item) in source.rows.iter().enumerate().rev() {
            let index = page.first + offset;
            // Keep the original item as the cache key even for a mobile receipt.
            let client = item
                .submission_id
                .as_ref()
                .filter(|_| item.kind == TranscriptKind::User)
                .and_then(|id| clients.get(id))
                .filter(|id| id.starts_with("mobile-") && id.len() <= 128);
            let row = match previous.and_then(|old| old.cached(index, item)) {
                Some(row)
                    if row.row.submission_id.as_ref() == client.or(item.submission_id.as_ref()) =>
                {
                    row.clone()
                }
                _ => CachedRow::project(index, item, client)?,
            };
            let Some(left) = remaining.checked_sub(row.bytes + 1) else {
                if prepared.is_empty() {
                    // This placeholder only applies to the current page budget.
                    prepared.push(CachedRow::new(
                        Weak::new(),
                        Row::oversized(index, item),
                        client,
                    )?);
                }
                break;
            };
            remaining = left;
            prepared.push(row);
        }
        prepared.reverse();
        if prepared.len() < source.rows.len() {
            page.first += source.rows.len() - prepared.len();
            metadata = metadata_bytes(&page)?;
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
        source: Transcript<TranscriptItem>,
        query: TranscriptQuery,
    ) -> Result<Response, Error> {
        self.respond_with_receipts(session, source, query, &HashMap::new())
            .map(|(_, response)| response)
    }

    pub fn respond_with_receipts(
        &self,
        session: i64,
        source: Transcript<TranscriptItem>,
        query: TranscriptQuery,
        clients: &HashMap<String, String>,
    ) -> Result<(u64, Response), Error> {
        let (revision, edit_last) = match query {
            TranscriptQuery::Refresh {
                revision,
                edit_last,
            } => (Some(revision), edit_last),
            _ => (None, false),
        };
        let previous = self
            .0
            .lock()
            .ok()
            .and_then(|cache| cache.iter().find(|entry| entry.session == session).cloned());
        let latest = source.first + source.rows.len() == source.total;
        let (tail, mut page) = Tail::project(session, source, previous.as_deref(), clients)?;
        let current = tail.revision;
        let response = if revision == Some(current) {
            Response::Current
        } else {
            let previous = previous
                .as_deref()
                .filter(|old| latest && Some(old.revision) == revision);
            let retained = previous.map_or(0, |old| tail.retained_prefix(old));
            page.rows = tail.rows[retained..]
                .iter()
                .map(|row| row.row.clone())
                .collect();
            if edit_last
                && let Some(previous) = previous
                && let Some(old) = previous.rows.last()
                && let Some(delta) =
                    TranscriptDelta::between(previous.revision, &old.row, &tail, &page)
            {
                Response::TranscriptDelta(delta)
            } else {
                Response::Transcript {
                    revision: current,
                    page,
                }
            }
        };
        // Reseed even an unchanged page after desktop restart or eviction.
        if latest && let Ok(mut cache) = self.0.lock() {
            cache.retain(|entry| entry.session != session);
            cache.push_front(Arc::new(tail));
            cache.truncate(4);
        }
        Ok((current, response))
    }
}

#[cfg(test)]
#[path = "transcript_tests.rs"]
mod tests;

// Arc is local ownership. Encode just the array items, with no wire wrapper.
pub mod shared_rows {
    use super::*;
    pub fn encode<C, T: Encode<C>, W: minicbor::encode::Write>(
        rows: &[Arc<T>],
        encoder: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        encoder.array(rows.len() as u64)?;
        for row in rows {
            encoder.encode_with(row.as_ref(), ctx)?;
        }
        Ok(())
    }

    pub fn decode<'b, C, T: Decode<'b, C>>(
        decoder: &mut minicbor::Decoder<'b>,
        ctx: &mut C,
    ) -> Result<Vec<Arc<T>>, minicbor::decode::Error> {
        let mut rows = Vec::new();
        for row in decoder.array_iter_with::<C, T>(ctx)? {
            if rows.len() == crate::sessions::TRANSCRIPT_PAGE_SIZE {
                return Err(minicbor::decode::Error::message("too many transcript rows"));
            }
            rows.push(Arc::new(row?));
        }
        Ok(rows)
    }
}
