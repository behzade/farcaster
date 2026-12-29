use super::*;
use crate::storage::{TranscriptSession, TranscriptStamp};
use farcaster_conversation::{
    ConversationState, TranscriptItem, TranscriptKind, transcript_loading::TranscriptRead,
};
use link::{TRANSCRIPT_PAGE_SIZE, Transcript};
use std::sync::{Mutex, Weak};

// Weak references distinguish replacement and copy-on-write edits without
// retaining the desktop conversation, prompt attachments or streaming text.
struct Inputs {
    live: Weak<ConversationState>,
    // Distinguish complete live history from a suffix with no saved document.
    saved: Option<Option<TranscriptStamp>>,
    pending: Weak<TranscriptItem>,
    question: Option<link::QuestionRequest>,
    context_percent: Option<u8>,
    running: bool,
    status: crate::runtime::RunStatus,
    steering: u32,
    queued: u32,
}

impl Inputs {
    fn new(
        session: &SessionSummary,
        resident: Option<&RuntimeSnapshot>,
        saved: Option<&(Option<TranscriptStamp>, Arc<ConversationState>)>,
        question: Option<link::QuestionRequest>,
        status: crate::runtime::RunStatus,
    ) -> Self {
        let queue = resident
            .map(RuntimeSnapshot::prompt_queue)
            .or_else(|| saved.map(|(_, doc)| &doc.queue));
        Self {
            live: resident
                .filter(|s| s.document_ready)
                .map(|s| Arc::downgrade(&s.conversation))
                .unwrap_or_default(),
            saved: saved.map(|(stamp, _)| *stamp),
            pending: resident
                .and_then(|s| s.pending_user.as_ref())
                .filter(|(id, _)| id.starts_with("mobile-"))
                .map(|(_, item)| Arc::downgrade(item))
                .unwrap_or_default(),
            question,
            context_percent: resident.and_then(super::super::views::usage::context_percent),
            running: resident.map_or(session.is_running, |s| s.conversation.running),
            status,
            steering: queue.map_or(0, |q| q.steering.len() as u32),
            queued: queue.map_or(0, |q| q.follow_up.len() as u32),
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.live.ptr_eq(&other.live)
            && self.saved == other.saved
            && self.pending.ptr_eq(&other.pending)
            && self.question == other.question
            && self.context_percent == other.context_percent
            && self.running == other.running
            && self.status == other.status
            && self.steering == other.steering
            && self.queued == other.queued
    }
}

#[derive(Default)]
struct Receipts {
    head: Option<(i64, i64)>,
    ids: Vec<String>,
    clients: HashMap<String, String>,
}

struct Latest {
    session: i64,
    inputs: Inputs,
    receipts: Arc<Receipts>,
    revision: u64,
}

#[derive(Default)]
pub(super) struct SavedDisplay {
    document: Mutex<Option<(TranscriptStamp, Arc<ConversationState>)>>,
    latest: Mutex<VecDeque<Arc<Latest>>>,
    pages: link::TranscriptCache,
}

impl SavedDisplay {
    pub(super) fn transcript(
        &self,
        session: &SessionSummary,
        resident: Option<&RuntimeSnapshot>,
        question: Option<link::QuestionRequest>,
        status: crate::runtime::RunStatus,
        query: link::TranscriptQuery,
    ) -> Result<Response, String> {
        let before = query.before();
        let locator = locator(session);
        let live = resident.filter(|snapshot| snapshot.document_ready);
        let saved = if live.is_some_and(|snapshot| {
            snapshot.history_coverage() == Some(crate::agents::HistoryCoverage::Complete)
        }) {
            None
        } else {
            Some(self.saved_transcript(locator)?)
        };
        let inputs = Inputs::new(session, resident, saved.as_ref(), question, status);
        self.respond(session.app_session_id, locator, inputs, query, |inputs| {
            let saved = saved.as_ref().map(|(_, doc)| doc.as_ref());
            let (prefix, prefix_len, conversation) = match saved {
                None => (
                    None,
                    0,
                    live.expect("complete live document").conversation.as_ref(),
                ),
                Some(stored) => match live.filter(|snapshot| {
                    snapshot.conversation.running && !snapshot.conversation.items.is_empty()
                }) {
                    Some(snapshot) if stored.items.is_empty() => {
                        (None, 0, snapshot.conversation.as_ref())
                    }
                    Some(snapshot) => match saved_prefix(stored, &snapshot.conversation) {
                        Some(length) => (Some(stored), length, snapshot.conversation.as_ref()),
                        None => (None, 0, stored),
                    },
                    None => (None, 0, stored),
                },
            };
            // The phone shows its own pending bubble. Omit the desktop copy before
            // paging so the phone sees contiguous row indices until delivery.
            let mut items = conversation.items.clone();
            if let Some(index) =
                resident.and_then(|snapshot| pending_mobile_row(snapshot, conversation))
            {
                items.remove(index);
            }
            let total = prefix_len + items.len();
            let end = before.unwrap_or(total).min(total);
            let start = end.saturating_sub(TRANSCRIPT_PAGE_SIZE);
            let prefix_range = start.min(prefix_len)..end.min(prefix_len);
            let live_range = start.saturating_sub(prefix_len)..end.saturating_sub(prefix_len);
            Transcript {
                question: if before.is_none() {
                    inputs.question.clone()
                } else {
                    None
                },
                context_percent: inputs.context_percent,
                first: start,
                total,
                rows: prefix
                    .into_iter()
                    .flat_map(|saved| saved.items.iter_range(prefix_range.clone()))
                    .chain(items.iter_range(live_range))
                    .cloned()
                    .collect(),
                running: inputs.running,
                status: Some(inputs.status),
                steering: inputs.steering,
                queued: inputs.queued,
            }
        })
    }

    fn saved_transcript(
        &self,
        locator: TranscriptSession<'_>,
    ) -> Result<(Option<TranscriptStamp>, Arc<ConversationState>), String> {
        let repository = persistence::shared()?;
        let cached = self.document.lock().ok().and_then(|cache| cache.clone());
        let revision = cached.as_ref().map(|(stamp, _)| Some(*stamp));
        match persistence::read_display(
            &repository,
            locator,
            revision,
            persistence::TranscriptDisplay::Document,
        )? {
            TranscriptRead::Resident(stamp) => Ok((stamp, cached.expect("validated resident").1)),
            TranscriptRead::Missing => Ok((None, Arc::default())),
            TranscriptRead::Page(_, page) => {
                let stamp = page.stamp;
                let conversation = Arc::new(page.content);
                if let Ok(mut cache) = self.document.lock() {
                    *cache = Some((stamp, conversation.clone()));
                }
                Ok((Some(stamp), conversation))
            }
        }
    }

    fn respond(
        &self,
        session: i64,
        locator: TranscriptSession<'_>,
        inputs: Inputs,
        query: link::TranscriptQuery,
        assemble: impl FnOnce(&Inputs) -> Transcript<TranscriptItem>,
    ) -> Result<Response, String> {
        let previous = self
            .latest
            .lock()
            .ok()
            .and_then(|cache| cache.iter().find(|entry| entry.session == session).cloned());
        // The saved display read already verified its prompt event sequence.
        // A live-only page needs a separate event check, even without a document.
        let mut head = inputs
            .saved
            .flatten()
            .map(|stamp| Some((stamp.session_id, stamp.prompt_event_seq)));
        if let link::TranscriptQuery::Refresh { revision, .. } = query
            && let Some(old) = &previous
            && old.revision == revision
            && inputs.same(&old.inputs)
        {
            if head.is_some() || old.receipts.ids.is_empty() {
                return Ok(Response::Current);
            }
            let current = persistence::shared()?.transcript_event_head(locator)?;
            if old.receipts.head == current {
                return Ok(Response::Current);
            }
            head = Some(current);
        }
        let page = assemble(&inputs);
        let ids = page
            .rows
            .iter()
            .filter(|item| item.kind == TranscriptKind::User)
            .filter_map(|item| item.submission_id.as_deref())
            .collect::<Vec<_>>();
        let receipts = if ids.is_empty() {
            Arc::default()
        } else {
            let repository = persistence::shared()?;
            let head = match head {
                Some(head) => head,
                None => repository.transcript_event_head(locator)?,
            };
            if let Some(old) = &previous
                && old.receipts.head == head
                && old.receipts.ids == ids
            {
                old.receipts.clone()
            } else {
                Arc::new(Receipts {
                    head,
                    clients: match head {
                        Some((id, _)) => repository.transcript_client_submission_ids(id, &ids)?,
                        None => HashMap::new(),
                    },
                    ids: ids.into_iter().map(str::to_owned).collect(),
                })
            }
        };
        let (revision, response) = self
            .pages
            .respond_with_receipts(session, page, query, &receipts.clients)
            .map_err(|error| error.to_string())?;
        if query.before().is_none()
            && let Ok(mut cache) = self.latest.lock()
        {
            cache.retain(|entry| entry.session != session);
            cache.push_front(Arc::new(Latest {
                session,
                inputs,
                receipts,
                revision,
            }));
            cache.truncate(4);
        }
        Ok(response)
    }
}

fn locator(session: &SessionSummary) -> TranscriptSession<'_> {
    TranscriptSession {
        path: &session.path,
        project: &session.project,
        harness: session.harness,
        profile_id: session.profile_id.as_deref(),
    }
}

fn pending_mobile_row(
    snapshot: &RuntimeSnapshot,
    conversation: &ConversationState,
) -> Option<usize> {
    let (client, pending) = snapshot.pending_user.as_ref()?;
    if !client.starts_with("mobile-") {
        return None;
    }
    if std::ptr::eq(conversation, snapshot.conversation.as_ref()) {
        return conversation
            .items
            .rposition(|item| Arc::ptr_eq(item, pending));
    }
    // A saved copy can only match once the backend has assigned a receipt.
    let receipt = pending.submission_id.as_ref()?;
    conversation.items.rposition(|item| {
        item.kind == TranscriptKind::User && item.submission_id.as_ref() == Some(receipt)
    })
}

fn saved_prefix(saved: &ConversationState, live: &ConversationState) -> Option<usize> {
    // A suffix and the saved document have different row offsets. Only join them
    // when their rows agree where the live suffix begins.
    let tail = saved.items.len().saturating_sub(TRANSCRIPT_PAGE_SIZE);
    (tail..saved.items.len()).find(|&start| {
        let overlap = (saved.items.len() - start).min(live.items.len());
        let matching = saved
            .items
            .iter_range(start..start + overlap)
            .zip(live.items.iter_range(0..overlap))
            .take_while(|(stored, current)| stored == current)
            .count();
        matching == overlap || (matching >= 2 && matching + 1 == overlap)
    })
}

#[cfg(test)]
#[path = "projection_tests.rs"]
mod tests;
