use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque},
    fs,
    future::Future,
    io::{self, Write as _},
    path::{Path, PathBuf},
    pin::Pin,
    sync::mpsc,
};

use farcaster_sessions::{ComposerPersistence, ComposerRecord, ComposerSessions, ComposerSnapshot};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::{ConfirmedPeer, attachment::Upload, checkpoint::LegacyDraft};

#[derive(Default, Deserialize, Serialize)]
struct DraftText {
    text: String,
    cursor: usize,
    selection_start: usize,
    selection_end: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    promoted_from: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Promotion {
    from: String,
    to: String,
}

enum Update {
    Save(ComposerRecord<Upload>),
    Delete(String),
    Promote(String, ComposerRecord<Upload>),
    FinishPromotion(Promotion),
    Flush(async_channel::Sender<Result<(), String>>),
}

#[derive(Default)]
struct DraftStore {
    updates: Option<mpsc::Sender<Update>>,
    start_error: Option<String>,
    revision: Cell<u64>,
}

pub(super) struct Drafts {
    model: ComposerSessions<Upload>,
    directory: Option<PathBuf>,
    journal: Option<PathBuf>,
    loaded: HashSet<String>,
}

impl Drafts {
    pub(super) fn current(&self) -> ComposerSnapshot {
        self.model.current()
    }

    pub(super) fn current_buffer(&self) -> &str {
        self.model.current_buffer()
    }

    pub(super) fn current_upload(&self) -> Option<Upload> {
        self.model
            .attachments_for(self.current_buffer())
            .first()
            .cloned()
    }

    pub(super) fn set_upload(&mut self, upload: Option<Upload>) {
        let target = self.current_buffer().to_owned();
        self.loaded.insert(target.clone());
        self.model
            .set_attachments(&target, upload.into_iter().collect());
    }

    pub(super) fn capture_current(&mut self, snapshot: ComposerSnapshot) {
        self.model.capture_current(snapshot);
    }

    pub(super) fn switch_to(
        &mut self,
        target: String,
        current: ComposerSnapshot,
    ) -> ComposerSnapshot {
        self.load_attachments(&target);
        self.model.switch_to(target, current)
    }

    pub(super) fn promote(&mut self, from: &str, to: String) {
        if from == to {
            return;
        }
        if let Some(journal) = &self.journal {
            let promotion = Promotion {
                from: from.to_owned(),
                to: to.clone(),
            };
            if let Err(error) = record_promotion(journal, &promotion) {
                log::warn!("Could not record mobile draft promotion: {error}");
            }
        }
        self.load_attachments(from);
        self.load_attachments(&to);
        let source = self.model.attachments_for(from);
        if !source.is_empty() && source == self.model.attachments_for(&to) {
            // A failed move may already have written the destination upload.
            self.model.restore_attachments(&to, Vec::new());
        }
        if self.model.attachments_for(from).is_empty() {
            // Even an empty source needs to retire the move from the journal.
            self.model.restore_attachments(from, Vec::new());
        }
        self.model.promote(from, to);
    }

    #[cfg(any(target_os = "android", test))]
    pub(super) fn flush(&self) -> Pin<Box<dyn Future<Output = Result<(), String>>>> {
        self.model.flush()
    }

    fn load_attachments(&mut self, target: &str) {
        if !self.loaded.insert(target.to_owned()) {
            return;
        }
        if let Some(directory) = self.directory.as_deref() {
            match load_uploads(directory, target) {
                Ok(uploads) if !uploads.is_empty() => {
                    self.model.restore_attachments(target, uploads)
                }
                Ok(_) => {}
                Err(error) => log::warn!("Could not read mobile draft attachments: {error}"),
            }
        }
    }
}

pub(super) fn open(
    checkpoint: Option<&Path>,
    peer: Option<&ConfirmedPeer>,
    session: Option<farcaster_pairing::sessions::MachineSessionId>,
    legacy: &mut Option<LegacyDraft>,
) -> Drafts {
    let target = session
        .filter(|key| Some(key.machine) == peer.and_then(ConfirmedPeer::device_id))
        .map_or(0, |key| key.local)
        .to_string();
    let directory = checkpoint
        .zip(peer)
        .map(|(path, peer)| path.with_file_name("composer-drafts").join(&peer.peer_id));
    let journal = checkpoint.zip(peer).map(|(path, peer)| {
        path.with_file_name("composer-promotions")
            .join(&peer.peer_id)
    });
    let (saved, pending): (Vec<_>, Vec<_>) = journal
        .as_deref()
        .map_or_else(Vec::new, load_promotions)
        .into_iter()
        .partition(|promotion| {
            directory
                .as_ref()
                .is_some_and(|dir| promotion_saved(dir, promotion))
        });
    let mut records = directory.as_deref().map_or_else(Vec::new, load);
    let mut uploads = HashMap::new();
    let mut loaded = HashSet::new();
    if let Some(previous) = legacy.as_ref()
        && previous.peer_id.as_deref() == peer.map(|peer| peer.peer_id.as_str())
    {
        let previous_target = previous.session.to_string();
        let saved = directory.as_deref().is_some_and(|directory| {
            read::<DraftText>(&directory.join(&previous_target).with_extension("draft")).is_some()
        });
        if saved {
            *legacy = None;
        } else {
            let cursor = previous.text.len();
            let record = ComposerRecord {
                target: previous_target,
                text: previous.text.clone(),
                cursor,
                selection_start: cursor,
                selection_end: cursor,
                attachments: previous.upload.iter().cloned().collect(),
                ..Default::default()
            };
            if let Some(directory) = directory.as_deref() {
                match save_record(directory, &record, None, &mut uploads) {
                    Ok(()) => *legacy = None,
                    Err(error) => log::warn!("Could not migrate mobile draft: {error}"),
                }
            }
            records.retain(|existing| existing.target != record.target);
            loaded.insert(record.target.clone());
            records.push(record);
        }
    }
    let store = directory
        .clone()
        .zip(journal.clone())
        .map_or_else(DraftStore::default, |(directory, journal)| {
            DraftStore::start(directory, journal, uploads)
        });
    for promotion in saved {
        records.retain(|record| record.target != promotion.from);
        loaded.insert(promotion.from.clone());
        store.update(Update::FinishPromotion(promotion));
    }
    let mut drafts = Drafts {
        model: ComposerSessions::new(target.clone(), records, Box::new(store)),
        directory,
        journal,
        loaded,
    };
    for promotion in pending {
        drafts.promote(&promotion.from, promotion.to);
    }
    drafts.load_attachments(&target);
    drafts
}

impl DraftStore {
    fn start(
        directory: PathBuf,
        journal: PathBuf,
        mut uploads: HashMap<String, Vec<Upload>>,
    ) -> Self {
        let (send, receive) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("farcaster-mobile-drafts".into())
            .spawn(move || {
                let mut pending = VecDeque::new();
                for update in receive {
                    let reply = match update {
                        Update::Flush(reply) => Some(reply),
                        update => {
                            if let Update::Save(record) = &update {
                                let preceding_save = pending.iter().enumerate().rev()
                                    .take_while(|(_, entry)| matches!(entry, Update::Save(_)))
                                    .find_map(|(index, entry)| {
                                        matches!(entry, Update::Save(saved) if saved.target == record.target)
                                            .then_some(index)
                                    });
                                if let Some(index) = preceding_save {
                                    pending.remove(index);
                                }
                            }
                            pending.push_back(update);
                            None
                        }
                    };
                    let result = write_pending(&directory, &journal, &mut uploads, &mut pending);
                    if let Err(error) = &result {
                        log::warn!("Could not save mobile draft: {error}");
                    }
                    if let Some(reply) = reply {
                        let _ = reply.try_send(result.map_err(|error| error.to_string()));
                    }
                }
            });
        match worker {
            Ok(_) => Self {
                updates: Some(send),
                ..Self::default()
            },
            Err(error) => {
                log::warn!("Could not start mobile draft writer: {error}");
                Self {
                    start_error: Some(error.to_string()),
                    ..Self::default()
                }
            }
        }
    }

    fn update(&self, update: Update) {
        if let Some(updates) = &self.updates {
            if updates.send(update).is_ok() {
                self.revision.set(self.revision.get().wrapping_add(1));
            } else {
                log::warn!("Mobile draft writer stopped");
            }
        }
    }
}

impl ComposerPersistence<Upload> for DraftStore {
    fn save(&self, record: ComposerRecord<Upload>) {
        self.update(Update::Save(record));
    }

    fn delete(&self, target: String) {
        self.update(Update::Delete(target));
    }

    fn promote(&self, from: String, record: ComposerRecord<Upload>) {
        self.update(Update::Promote(from, record));
    }

    fn flush(&self) -> Pin<Box<dyn Future<Output = Result<(), String>>>> {
        let Some(updates) = &self.updates else {
            let error = self.start_error.clone();
            return Box::pin(async move { error.map_or(Ok(()), Err) });
        };
        let (reply, result) = async_channel::bounded(1);
        let sent = updates.send(Update::Flush(reply)).is_ok();
        Box::pin(async move {
            if !sent {
                return Err("Mobile draft writer stopped".into());
            }
            result.recv().await.map_err(|error| error.to_string())?
        })
    }

    fn revision(&self) -> u64 {
        self.revision.get()
    }
}

fn write_pending(
    directory: &Path,
    journal: &Path,
    uploads: &mut HashMap<String, Vec<Upload>>,
    pending: &mut VecDeque<Update>,
) -> io::Result<()> {
    let mut blocked = HashSet::new();
    let mut first_error = None;
    for _ in 0..pending.len() {
        let update = pending.pop_front().unwrap();
        let (target, source) = match &update {
            Update::Save(record) => (record.target.as_str(), None),
            Update::Delete(target) => (target.as_str(), None),
            Update::Promote(from, record) => (record.target.as_str(), Some(from.as_str())),
            Update::FinishPromotion(promotion) => {
                (promotion.to.as_str(), Some(promotion.from.as_str()))
            }
            Update::Flush(_) => unreachable!("flush is a barrier"),
        };
        if blocked.contains(target) || source.is_some_and(|source| blocked.contains(source)) {
            blocked.insert(target.to_owned());
            blocked.extend(source.map(str::to_owned));
            pending.push_back(update);
            continue;
        }
        let written = match &update {
            Update::Save(record) => save_record(directory, record, None, uploads),
            Update::Delete(target) => delete_record(directory, target, uploads),
            Update::Promote(from, record) => {
                let promotion = Promotion {
                    from: from.clone(),
                    to: record.target.clone(),
                };
                record_promotion(journal, &promotion)
                    .and_then(|()| {
                        if promotion_saved(directory, &promotion) {
                            return Ok(());
                        }
                        load_uploads(directory, from)?;
                        save_record(directory, record, Some(from), uploads)
                    })
                    .and_then(|()| finish_promotion(directory, journal, uploads, &promotion))
            }
            Update::FinishPromotion(promotion) => {
                finish_promotion(directory, journal, uploads, promotion)
            }
            Update::Flush(_) => unreachable!("flush is a barrier"),
        };
        if let Err(error) = written {
            first_error.get_or_insert(error);
            blocked.insert(target.to_owned());
            blocked.extend(source.map(str::to_owned));
            pending.push_back(update);
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn promotion_path(journal: &Path, target: &str) -> PathBuf {
    journal.join(target).with_extension("promotion")
}

fn record_promotion(journal: &Path, promotion: &Promotion) -> io::Result<()> {
    fs::create_dir_all(journal)?;
    let path = promotion_path(journal, &promotion.to);
    if path.is_file() {
        return Ok(());
    }
    write(&path, promotion)
}

fn load_promotions(journal: &Path) -> Vec<Promotion> {
    let Ok(entries) = fs::read_dir(journal) else {
        return Vec::new();
    };
    let mut pending: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()?.to_str()? != "promotion" {
                return None;
            }
            let promotion: Promotion = read(&path)?;
            (promotion.from.parse::<i64>().ok()? < 0
                && promotion.to.parse::<i64>().ok()? > 0
                && path.file_stem()?.to_str()? == promotion.to)
                .then_some(promotion)
        })
        .collect();
    pending.sort_by_key(|promotion| promotion.to.parse::<i64>().unwrap_or_default());
    pending
}

fn promotion_saved(directory: &Path, promotion: &Promotion) -> bool {
    read::<DraftText>(&directory.join(&promotion.to).with_extension("draft"))
        .is_some_and(|draft| draft.promoted_from.as_deref() == Some(&promotion.from))
}

fn finish_promotion(
    directory: &Path,
    journal: &Path,
    uploads: &mut HashMap<String, Vec<Upload>>,
    promotion: &Promotion,
) -> io::Result<()> {
    delete_record(directory, &promotion.from, uploads)?;
    remove(&promotion_path(journal, &promotion.to))
}

fn load(directory: &Path) -> Vec<ComposerRecord<Upload>> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !matches!(path.extension()?.to_str()?, "draft" | "uploads") {
                return None;
            }
            let target = path.file_stem()?.to_str()?;
            target.parse::<i64>().ok()?;
            Some(target.to_owned())
        })
        .collect::<HashSet<_>>()
        .into_iter()
        .map(|target| {
            let path = directory.join(&target);
            let draft: DraftText = read(&path.with_extension("draft")).unwrap_or_default();
            ComposerRecord {
                target,
                text: draft.text,
                cursor: draft.cursor,
                selection_start: draft.selection_start,
                selection_end: draft.selection_end,
                ..Default::default()
            }
        })
        .collect()
}

fn save_record(
    directory: &Path,
    record: &ComposerRecord<Upload>,
    promoted_from: Option<&str>,
    uploads: &mut HashMap<String, Vec<Upload>>,
) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    let path = directory.join(&record.target);
    // Composer edits rewrite text only. Attachment bytes can be several MiB.
    if !uploads.contains_key(&record.target) {
        uploads.insert(
            record.target.clone(),
            load_uploads(directory, &record.target)?,
        );
    }
    if record.attachments != uploads[&record.target] {
        let path = path.with_extension("uploads");
        if record.attachments.is_empty() {
            remove(&path)?;
            uploads.insert(record.target.clone(), Vec::new());
        } else {
            write(&path, &record.attachments)?;
            uploads.insert(record.target.clone(), record.attachments.clone());
        }
    }
    write(
        &path.with_extension("draft"),
        &DraftText {
            text: record.text.clone(),
            cursor: record.cursor,
            selection_start: record.selection_start,
            selection_end: record.selection_end,
            promoted_from: promoted_from.map(str::to_owned),
        },
    )
}

fn load_uploads(directory: &Path, target: &str) -> io::Result<Vec<Upload>> {
    match fs::read(directory.join(target).with_extension("uploads")) {
        Ok(data) => Ok(serde_json::from_slice(&data)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

fn delete_record(
    directory: &Path,
    target: &str,
    uploads: &mut HashMap<String, Vec<Upload>>,
) -> io::Result<()> {
    let path = directory.join(target);
    remove(&path.with_extension("draft"))?;
    remove(&path.with_extension("uploads"))?;
    uploads.remove(target);
    Ok(())
}

fn read<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub(super) fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut writer = io::BufWriter::new(&mut temporary);
        serde_json::to_writer(&mut writer, value)?;
        writer.flush()?;
    }
    temporary.persist(path)?;
    Ok(())
}

#[cfg(test)]
#[path = "drafts_tests.rs"]
mod tests;

fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}
