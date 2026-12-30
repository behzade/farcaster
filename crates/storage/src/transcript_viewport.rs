use super::*;
use crate::conversation_store::{TRANSCRIPT_SELECT, split_tool_calls, viewport_turn_start};
use farcaster_conversation::{ConversationState, TranscriptItem, TranscriptKind};
use std::{collections::HashMap, io, sync::LazyLock};

use farcaster_conversation::markdown_structure::{MarkdownIndex, MarkdownStructure};

type Error = Box<dyn std::error::Error>;
// Bump when projection or handoff identity changes independently of the schema.
const VIEWPORT_VERSION: u8 = 4;
const TAIL_MESSAGES: usize = 64;
const REPAIR_QUIET_PERIOD: Duration = Duration::from_millis(150);
const MAX_INPUT_BYTES: usize = 8 * 1024 * 1024;
// A long edit group may repeat a file in many small calls and results. The
// cache writer can read more of those rows without raising any display limit.
const MAX_PREPARATION_BYTES: usize = 32 * 1024 * 1024;
const MAX_VIEWPORT_BYTES: usize = 1024 * 1024;
const MAX_VIEWPORT_ITEMS: usize = 1024;

struct EncodedPage {
    from_beginning: bool,
    body: ViewportBody,
    bytes: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewportInput {
    Selection,
    Cache,
    Restore,
}

/// Navigation never requests an unbounded document. A bounded read can return
/// no page, in which case the runtime supplies the history after selection.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TranscriptDisplay {
    Preview,
    Restore,
    Document,
}

pub struct StoredViewport {
    pub markdown: MarkdownIndex,
    pub content: ConversationState,
    pub coverage: agents::HistoryCoverage,
    pub revision: i64,
    pub stamp: TranscriptStamp,
    pub full_document: bool,
}

pub(super) const PRESENTATION_STAMP: &str =
    "SELECT coalesce(max(seq),0) FROM session_events WHERE session_id=?1
     AND json_extract(body,'$.type') IN ('accepted_prompt','prompt_presentation','prompt_delivery_receipt','prompt_delivery_resolution')";

#[derive(Default)]
struct Preparation {
    backfill: bool,
    changed: HashSet<i64>,
    repairs: HashSet<i64>,
    repair_after: Option<Instant>,
}

impl Preparation {
    // Let live writes update their own previews during rapid navigation. Do
    // not let one active chat flush every repair and trigger a WAL checkpoint.
    fn take_ready(&mut self, now: Instant) -> Result<Self, Duration> {
        if !self.backfill
            && let Some(deadline) = self.repair_after
            && now < deadline
        {
            if self.changed.is_empty() {
                return Err(deadline - now);
            }
            let changed = std::mem::take(&mut self.changed);
            let repairs = self.repairs.extract_if(|id| changed.contains(id)).collect();
            return Ok(Self {
                changed,
                repairs,
                ..Self::default()
            });
        }
        Ok(std::mem::take(self))
    }
}

enum ViewportWork {
    Backfill,
    Changed(i64),
    Repair(i64),
}

static QUEUES: LazyLock<Mutex<HashMap<PathBuf, Preparation>>> = LazyLock::new(Mutex::default);
static TRACE: LazyLock<bool> = LazyLock::new(|| {
    matches!(
        std::env::var("FARCASTER_PERF_TRACE").as_deref(),
        Ok("1" | "true" | "yes")
    )
});

impl StateStore {
    pub(super) fn read_display(
        &self,
        session: TranscriptSession<'_>,
        display: TranscriptDisplay,
    ) -> Result<Option<StoredViewport>, Error> {
        let tx = self.connection.unchecked_transaction()?;
        let Some(id) = session.find(&tx)? else {
            return Ok(None);
        };
        let (stamp, complete, messages) = match display {
            TranscriptDisplay::Preview => return self.read_viewport(&tx, id, session),
            TranscriptDisplay::Restore => {
                // Saved positions and disclosures require exact row indices and details.
                let Some(head) = self.transcript_head(id)? else {
                    return Ok(None);
                };
                if head.total == 0
                    || head.total > MAX_VIEWPORT_ITEMS
                    || self.has_unresolved_delivery(Some(id))?
                {
                    return Ok(None);
                }
                let messages = self.viewport_messages(
                    &tx,
                    id,
                    0..head.total,
                    ViewportInput::Restore,
                    Some(session.harness),
                )?;
                if messages.is_empty() {
                    return Ok(None);
                }
                (head.stamp, head.complete, Arc::new(messages))
            }
            TranscriptDisplay::Document => {
                let Some(doc) =
                    self.read_conversation_transaction(&tx, id, session.harness, None, false)?
                else {
                    return Ok(None);
                };
                let mut messages = Arc::new(doc.messages);
                self.prompt_overlay_for_id(Some(id))?.apply(&mut messages);
                (doc.stamp, doc.complete, messages)
            }
        };
        let content = ConversationState::from_history(Some(session.harness), &messages);
        if display == TranscriptDisplay::Restore && content.items.len() > MAX_VIEWPORT_ITEMS {
            return Ok(None);
        }
        Ok(Some(StoredViewport {
            content,
            coverage: coverage(complete),
            revision: stamp.revision,
            stamp,
            full_document: true,
            markdown: MarkdownIndex::new(),
        }))
    }

    fn read_viewport(
        &self,
        tx: &Transaction<'_>,
        id: i64,
        session: TranscriptSession<'_>,
    ) -> Result<Option<StoredViewport>, Error> {
        let sql_started = TRACE.then(Instant::now);
        let Some(head) = self.transcript_head(id)? else {
            return Ok(None);
        };
        let stamp = head.stamp;
        let select = "SELECT from_beginning, items FROM transcript_viewports
             WHERE session_id=?1 AND revision=?2 AND event_seq=?3
             AND typeof(items)='blob' AND octet_length(items)<=?4";
        let cached: Option<(bool, Vec<u8>)> = tx
            .prepare_cached(select)?
            .query_row(
                params![
                    id,
                    stamp.revision,
                    stamp.prompt_event_seq,
                    MAX_VIEWPORT_BYTES
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some(start) = sql_started {
            log::info!(
                "PERF operation=transcript.viewport.sql elapsed_ms={:.3} bytes={}",
                start.elapsed().as_secs_f64() * 1000.0,
                cached.as_ref().map_or(0, |(_, bytes)| bytes.len())
            );
        }
        let decode_started = TRACE.then(Instant::now);
        let decoded = cached.and_then(|(complete, bytes)| {
            self.decode_viewport(&bytes)
                .inspect_err(|error| log::debug!("Refresh saved transcript viewport: {error}"))
                .ok()
                .map(|content| (complete, content))
        });
        let hit = decoded.is_some();
        let (from_beginning, body) = if let Some(page) = decoded {
            page
        } else {
            let page = self.prepare_page(
                tx,
                id,
                head.total,
                ViewportInput::Selection,
                session.project,
                Some(session.harness),
            )?;
            // Even when a late result has no matching call in the selection
            // budget, the writer may still be able to recover the whole turn.
            if head.total > 0 && !self.connection.is_readonly("main")? {
                self.queue_viewport_preparation(ViewportWork::Repair(id));
            }
            let Some(page) = page else {
                if let Some(start) = decode_started {
                    log::info!(
                        "PERF operation=transcript.viewport.defer session={id} elapsed_ms={:.3} messages={}",
                        start.elapsed().as_secs_f64() * 1000.0,
                        head.total
                    );
                }
                return Ok(None);
            };
            // Cold rows already have images. Don't parse the new bytes again.
            (page.from_beginning, page.body)
        };
        let (mut content, markdown) = body.into_content();
        content.set_backend(Some(session.harness));
        if let Some(start) = decode_started {
            log::info!(
                "PERF operation=transcript.viewport.decode elapsed_ms={:.3} items={} session={id} hit={hit}",
                start.elapsed().as_secs_f64() * 1000.0,
                content.items.len()
            );
        }
        Ok(Some(StoredViewport {
            revision: stamp.revision,
            content,
            coverage: coverage(head.complete && from_beginning),
            stamp,
            full_document: false,
            markdown,
        }))
    }

    pub(super) fn refresh_viewport_for_session(&self, session: TranscriptSession<'_>) {
        let result = (|| -> Result<(), Error> {
            if let Some(id) = session.find(&self.connection)? {
                self.prepare_viewport(id, false)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            log::warn!("Prepare transcript viewport: {error}");
        }
    }

    pub(super) fn schedule_session_viewport(&self, session: TranscriptSession<'_>) {
        if self.connection.path().is_none_or(str::is_empty) {
            self.refresh_viewport_for_session(session);
            return;
        }
        match session.find(&self.connection) {
            Ok(Some(id)) => self.queue_viewport_preparation(ViewportWork::Changed(id)),
            Ok(None) => {}
            Err(error) => log::warn!("Queue transcript viewport: {error}"),
        }
    }

    fn prepare_viewport(&self, id: i64, repair: bool) -> Result<(), Error> {
        let tx = self.connection.unchecked_transaction()?;
        let Some(head) = self.transcript_head(id)? else {
            return Ok(());
        };
        let revision = head.stamp.revision;
        let event_seq = head.stamp.prompt_event_seq;
        let current = "SELECT 1 FROM transcript_viewports WHERE session_id=?1
                       AND revision=?2 AND event_seq=?3 AND items IS NOT NULL";
        if !repair
            && tx
                .prepare_cached(current)?
                .exists((id, revision, event_seq))?
        {
            return Ok(());
        }
        let (project, harness): (String, String) = tx.query_row(
            "SELECT p.path, s.harness FROM sessions s JOIN projects p ON p.id=s.project_id WHERE s.id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let page = self.prepare_page(
            &tx,
            id,
            head.total,
            ViewportInput::Cache,
            Path::new(&project),
            harness.parse().ok(),
        )?;
        if repair && page.is_none() {
            return Ok(());
        }
        let from_beginning = head.complete && page.as_ref().is_some_and(|page| page.from_beginning);
        tx.commit()?;
        if let Some(page) = &page {
            self.save_viewport_images(&page.body)?;
        }
        let bytes = page.map(|page| page.bytes);
        self.connection.execute(
            &format!("INSERT INTO transcript_viewports(session_id,revision,event_seq,from_beginning,items)
             SELECT session_id,revision,?3,?4,?5 FROM transcript_documents WHERE session_id=?1 AND revision=?2
             AND ({PRESENTATION_STAMP})=?3
             ON CONFLICT(session_id) DO UPDATE SET revision=excluded.revision,event_seq=excluded.event_seq,
               from_beginning=excluded.from_beginning,items=excluded.items"),
            params![id,revision,event_seq,from_beginning,bytes],
        )?;
        Ok(())
    }

    fn prepare_page(
        &self,
        tx: &Transaction<'_>,
        id: i64,
        total: usize,
        input: ViewportInput,
        project: &Path,
        harness: Option<Backend>,
    ) -> Result<Option<EncodedPage>, Error> {
        // A pending prompt may duplicate a message outside the preview.
        if total == 0 || self.has_unresolved_delivery(Some(id))? {
            return Ok(None);
        }
        let tail = total.saturating_sub(TAIL_MESSAGES);
        let mut start = if input == ViewportInput::Cache {
            viewport_turn_start(tx, id, tail)?
        } else {
            tail
        };
        loop {
            let messages = self.viewport_messages(tx, id, start..total, input, harness)?;
            if messages.is_empty() {
                return Ok(None);
            }
            let source = ConversationState::from_history(harness, &messages);
            let first = total - messages.len();
            let split = split_tool_calls(tx, id, first, &messages)?;
            let rows = viewport_rows(&source, project, first == 0, &split);
            // The UI hides a leading activity group until its start is known.
            // Expand once if the entire first window fit but no row is visible.
            let boundary = rows.iter().rposition(|row| !row.groupable);
            if boundary.is_none()
                && input == ViewportInput::Selection
                && start == tail
                && first == start
            {
                let aligned = viewport_turn_start(tx, id, start)?;
                if aligned < start {
                    start = aligned;
                    continue;
                }
            }
            let complete = first == 0 && rows.len() == source.items.len();
            return EncodedPage::fit(&rows, boundary, complete);
        }
    }

    fn viewport_messages(
        &self,
        tx: &Transaction<'_>,
        id: i64,
        range: std::ops::Range<usize>,
        input: ViewportInput,
        harness: Option<Backend>,
    ) -> Result<Vec<serde_json::Value>, Error> {
        let mut remaining = match input {
            ViewportInput::Selection => MAX_INPUT_BYTES,
            ViewportInput::Cache => MAX_PREPARATION_BYTES,
            ViewportInput::Restore => MAX_VIEWPORT_BYTES,
        };
        // Read newest first. Stop at a gap, unreadable attachment, or the byte
        // limit, so an earlier failure never hides newer messages or causes retries.
        let mut stmt = tx.prepare_cached(&format!(
            "{TRANSCRIPT_SELECT} WHERE m.session_id=?1 AND m.ordinal>=?2
             AND octet_length(m.body)<=?3 ORDER BY m.ordinal DESC"
        ))?;
        let mut rows = stmt.query(params![id, range.start, remaining.min(MAX_INPUT_BYTES)])?;
        let mut messages = Vec::new();
        let mut image_budget = MAX_INPUT_BYTES;
        let mut has_prompt = false;
        while let Some(row) = rows.next()? {
            if row.get::<_, usize>(6)? + messages.len() + 1 != range.end {
                break;
            }
            let Some(left) = remaining.checked_sub(row.get_ref(0)?.as_str()?.len()) else {
                break;
            };
            // Once we have a whole turn, don't spend the extra selection
            // budget on an older tool payload. The writer can fill it in.
            if input == ViewportInput::Selection
                && has_prompt
                && MAX_INPUT_BYTES - left > MAX_VIEWPORT_BYTES
            {
                break;
            }
            remaining = left;
            // Legacy receipts can contain inline base64. Check before parsing,
            // then charge the selected images as we load them.
            let mut link_bytes = 0;
            for column in [1, 3] {
                if let rusqlite::types::ValueRef::Text(json) = row.get_ref(column)?
                    && json != b"[]"
                {
                    link_bytes += json.len();
                }
            }
            if link_bytes > remaining {
                break;
            }
            match self.decode_message_with_images(row, harness, |image| {
                let mut available = image_budget.min(remaining);
                let before = available;
                let image = inline_viewport_image(image, &mut available)?;
                remaining -= before - available;
                image_budget -= before - available;
                Ok(image)
            }) {
                Ok(message) => {
                    has_prompt |= message["role"] == "user";
                    messages.push(message);
                }
                Err(error) => {
                    log::debug!("Shorten transcript viewport: {error}");
                    break;
                }
            }
        }
        if messages.len() < range.len() {
            if input == ViewportInput::Restore {
                return Ok(Vec::new());
            }
            messages.truncate(TAIL_MESSAGES);
        }
        messages.reverse();
        if !messages.is_empty() {
            self.annotate_viewport(id, range.end - messages.len(), &mut messages)?;
        }
        Ok(messages)
    }

    pub(super) fn schedule_viewport_backfill(&self) {
        let pending = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='transcript_viewport_backfill')",
            [],
            |r| r.get::<_, bool>(0),
        );
        if matches!(pending, Ok(true)) {
            self.queue_viewport_preparation(ViewportWork::Backfill);
        }
    }

    fn queue_viewport_preparation(&self, request: ViewportWork) {
        let Some(path) = self
            .connection
            .path()
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
        else {
            return;
        };
        let mut queues = QUEUES.lock().unwrap_or_else(|e| e.into_inner());
        let running = queues.contains_key(&path);
        let work = queues.entry(path.clone()).or_default();
        match request {
            ViewportWork::Backfill => work.backfill = true,
            ViewportWork::Changed(id) => {
                work.changed.insert(id);
            }
            ViewportWork::Repair(id) => {
                work.repairs.insert(id);
                work.repair_after = Some(Instant::now() + REPAIR_QUIET_PERIOD);
            }
        }
        if running {
            return;
        }
        let key = path.clone();
        let images = self.image_directory.clone();
        if let Err(error) = thread::Builder::new()
            .name("transcript-viewport-preparation".into())
            .spawn(move || {
                let result = drain_preparation(&path, images);
                if let Err(err) = result {
                    QUEUES
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .remove(&path);
                    log::warn!("Prepare transcript viewports: {err}");
                }
            })
        {
            queues.remove(&key);
            log::warn!("Start transcript viewport preparation: {error}");
        }
    }
}

fn inline_viewport_image(image: PromptImage, remaining: &mut usize) -> io::Result<PromptImage> {
    use base64::Engine as _;

    if let Some(path) = &image.path {
        let bytes = read_viewport_image_file(path, remaining)?;
        return Ok(PromptImage::new(
            base64::engine::general_purpose::STANDARD.encode(bytes),
            image.mime_type,
        ));
    }
    *remaining = remaining
        .checked_sub(image.data.len())
        .ok_or(io::ErrorKind::FileTooLarge)?;
    Ok(image)
}

fn read_viewport_image_file(path: &Path, remaining: &mut usize) -> io::Result<Vec<u8>> {
    use io::Read as _;
    let file = std::fs::File::open(path)?;
    let max_raw = *remaining / 4 * 3;
    if file.metadata()?.len() > max_raw as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let mut bytes = Vec::new();
    file.take(max_raw as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max_raw {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    charge_viewport_image(bytes.len(), remaining)?;
    Ok(bytes)
}

fn charge_viewport_image(raw_bytes: usize, remaining: &mut usize) -> io::Result<()> {
    let encoded = base64::encoded_len(raw_bytes, true).ok_or(io::ErrorKind::FileTooLarge)?;
    *remaining = remaining
        .checked_sub(encoded)
        .ok_or(io::ErrorKind::FileTooLarge)?;
    Ok(())
}

fn drain_preparation(path: &Path, images: PathBuf) -> Result<(), Error> {
    let connection = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    connection.busy_timeout(DATABASE_BUSY_TIMEOUT)?;
    connection.pragma_update(None, "foreign_keys", true)?;
    let store = StateStore {
        connection,
        image_directory: images,
    };
    loop {
        let mut work = {
            let mut queues = QUEUES.lock().unwrap_or_else(|e| e.into_inner());
            let Some(entry) = queues.get_mut(path) else {
                return Ok(());
            };
            if !entry.backfill && entry.changed.is_empty() && entry.repairs.is_empty() {
                queues.remove(path);
                return Ok(());
            }
            match entry.take_ready(Instant::now()) {
                Ok(work) => work,
                Err(delay) => {
                    drop(queues);
                    thread::sleep(delay);
                    continue;
                }
            }
        };
        if work.backfill {
            let mut ids = store
                .connection
                .prepare("SELECT session_id FROM transcript_documents")?;
            for id in ids.query_map([], |r| r.get::<_, i64>(0))? {
                work.changed.insert(id?);
            }
        }
        let mut succeeded = true;
        for &id in work.changed.union(&work.repairs) {
            if let Err(error) = store.prepare_viewport(id, work.repairs.contains(&id)) {
                succeeded = false;
                log::warn!("Prepare session viewport: {error}");
            }
        }
        if work.backfill && succeeded {
            store.connection.execute(
                "DELETE FROM meta WHERE key='transcript_viewport_backfill'",
                [],
            )?;
        }
    }
}

fn coverage(complete: bool) -> agents::HistoryCoverage {
    if complete {
        agents::HistoryCoverage::Complete
    } else {
        agents::HistoryCoverage::Suffix
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ViewportImage {
    row: usize,
    hash: String,
    mime_type: String,
}

impl ViewportImage {
    fn new(row: usize, image: &farcaster_conversation::EncodedImage) -> Self {
        use sha2::{Digest, Sha256};
        Self {
            row,
            hash: Sha256::digest(image.bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            mime_type: image.mime_type().to_owned(),
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct ViewportBody {
    #[serde(default)]
    version: u8,
    #[serde(default, skip_serializing_if = "MarkdownIndex::is_empty")]
    markdown: MarkdownIndex,
    items: Vec<Arc<TranscriptItem>>,
    images: Vec<ViewportImage>,
}

impl ViewportBody {
    fn encode(&mut self, budget: usize) -> Result<Option<Vec<u8>>, Error> {
        if self
            .items
            .iter()
            .map(|item| item.text.len() + item.tool_output.len())
            .sum::<usize>()
            > budget
        {
            return Ok(None);
        }
        // Avoid parsing over-budget text or parsing it twice on the summary retry.
        if self.markdown.is_empty() {
            self.markdown = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    matches!(item.kind, TranscriptKind::Assistant | TranscriptKind::User)
                        && (item.text.len() > 2048 || item.text.lines().nth(64).is_some())
                })
                .filter_map(|(i, item)| {
                    MarkdownStructure::parse(&item.text).map(|structure| (i, structure))
                })
                .collect();
        }
        let bytes = serde_json::to_vec(self)?;
        Ok((bytes.len() <= budget).then_some(bytes))
    }

    fn into_content(self) -> (ConversationState, MarkdownIndex) {
        let mut content = ConversationState::default();
        content.items = self.items.into_iter().collect();
        (content, self.markdown)
    }
}

impl StateStore {
    fn decode_viewport(&self, bytes: &[u8]) -> Result<ViewportBody, Error> {
        if bytes.len() > MAX_VIEWPORT_BYTES {
            return Err(io::Error::from(io::ErrorKind::FileTooLarge).into());
        }
        let mut remaining = MAX_INPUT_BYTES - bytes.len();
        let mut body: ViewportBody = serde_json::from_slice(bytes)?;
        let items = &mut body.items;
        if body.version != VIEWPORT_VERSION {
            return Err("outdated transcript viewport".into());
        }
        if items.is_empty() || items.len() > MAX_VIEWPORT_ITEMS {
            return Err("invalid viewport item count".into());
        }
        let mut decoded: HashMap<_, Arc<farcaster_conversation::EncodedImage>> = HashMap::new();
        for link in std::mem::take(&mut body.images) {
            let item = items
                .get_mut(link.row)
                .ok_or("invalid viewport image row")?;
            let key = (link.hash, link.mime_type);
            let image = if let Some(image) = decoded.get(&key) {
                charge_viewport_image(image.bytes().len(), &mut remaining)?;
                Arc::clone(image)
            } else {
                let stored = crate::images::StoredImage::File {
                    attachment: key.0.clone(),
                    mime_type: key.1.clone(),
                };
                let prompt = self.decode_prompt_image(stored)?;
                let path = prompt
                    .path
                    .as_deref()
                    .ok_or("missing viewport image path")?;
                let image = Arc::new(
                    farcaster_conversation::EncodedImage::new(
                        read_viewport_image_file(path, &mut remaining)?,
                        &key.1,
                    )
                    .ok_or("invalid viewport image")?,
                );
                decoded.insert(key, Arc::clone(&image));
                image
            };
            Arc::make_mut(&mut Arc::make_mut(item).images).push(image);
        }
        body.markdown.retain(|index, structure| {
            items
                .get(*index)
                .is_some_and(|item| structure.valid_for(&item.text))
        });
        Ok(body)
    }

    // Older inline images may need a file. Only the writer should create it.
    fn save_viewport_images(&self, body: &ViewportBody) -> Result<(), Error> {
        use base64::Engine as _;
        let images = body.items.iter().flat_map(|item| item.images.iter());
        for (link, image) in body.images.iter().zip(images) {
            if !self.image_directory.join(&link.hash).is_file() {
                let data = base64::engine::general_purpose::STANDARD.encode(image.bytes());
                self.encode_prompt_image(&PromptImage::new(data, link.mime_type.clone()))?;
            }
        }
        Ok(())
    }
}

struct ViewportRow<'a> {
    item: &'a Arc<TranscriptItem>,
    groupable: bool,
}

// Only the contiguous rows after the last split tool call match full history.
fn viewport_rows<'a>(
    source: &'a ConversationState,
    project: &Path,
    from_start: bool,
    split: &HashSet<&str>,
) -> Vec<ViewportRow<'a>> {
    use farcaster_reviews::artifact::{hydration_result, is_groupable_activity};
    let mut rows = Vec::new();
    for item in source.items.iter_rev().take(MAX_VIEWPORT_ITEMS) {
        if !from_start
            && item.kind == TranscriptKind::Tool
            && let Some(id) = &item.tool_call_id
            && (item.tool_details.is_none() || split.contains(id.as_str()))
        {
            break;
        }
        rows.push(ViewportRow {
            item,
            groupable: is_groupable_activity(item) && hydration_result(item, project).is_none(),
        });
    }
    rows.reverse();
    rows
}

impl EncodedPage {
    // Shrink after projection so a tool and its result stay together. Try
    // retaining the last visible boundary before cutting into an activity group.
    fn fit(
        rows: &[ViewportRow<'_>],
        boundary: Option<usize>,
        complete: bool,
    ) -> Result<Option<Self>, Error> {
        let mut start = 0;
        while start < rows.len() {
            if let Some(page) = Self::encode(&rows[start..], complete && start == 0)? {
                return Ok(Some(page));
            }
            let count = rows.len() - start;
            let keep = if count > TAIL_MESSAGES {
                TAIL_MESSAGES
            } else {
                count / 2
            };
            let next = rows.len() - keep;
            start = boundary.filter(|&i| i > start && i < next).unwrap_or(next);
        }
        Ok(None)
    }

    fn encode(rows: &[ViewportRow<'_>], from_beginning: bool) -> Result<Option<Self>, Error> {
        let mut images = Vec::new();
        let mut items = Vec::with_capacity(rows.len());
        let mut standalone = Vec::new();
        let mut image_budget = MAX_INPUT_BYTES;
        for (index, row) in rows.iter().enumerate() {
            let item = row.item;
            for image in item.images.iter() {
                if charge_viewport_image(image.bytes().len(), &mut image_budget).is_err() {
                    return Ok(None);
                }
                images.push(ViewportImage::new(index, image));
            }
            if row.groupable && item.kind == TranscriptKind::Tool {
                let grouped = (index > 0 && rows[index - 1].groupable)
                    || rows.get(index + 1).is_some_and(|next| next.groupable);
                if grouped || !item.images.is_empty() {
                    items.push(Arc::new(item.for_collapsed_viewport(!grouped)));
                    continue;
                }
                standalone.push(index);
            }
            items.push(item.clone());
        }
        let mut body = ViewportBody {
            version: VIEWPORT_VERSION,
            items,
            images,
            markdown: MarkdownIndex::new(),
        };
        let budget = MAX_VIEWPORT_BYTES.min(image_budget);
        let mut bytes = body.encode(budget)?;
        if bytes.is_none() && !standalone.is_empty() {
            // Preserve standalone details when they fit. Try summary rows
            // before dropping any conversation context for bulky output.
            for index in standalone {
                body.items[index] = Arc::new(body.items[index].for_collapsed_viewport(true));
            }
            bytes = body.encode(budget)?;
        }
        Ok(bytes.map(|bytes| EncodedPage {
            from_beginning,
            bytes,
            body,
        }))
    }
}

#[cfg(test)]
#[path = "transcript_viewport_tests.rs"]
mod tests;
