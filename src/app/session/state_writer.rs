use crate::{
    app::{FarcasterApp, persistence},
    sessions::DraftSession,
    storage::SessionStateWriter as StorageWriter,
};

pub(in crate::app) struct SessionStateWriter {
    worker: StorageWriter,
    errors: [Option<SaveFailure>; 2],
}

struct SaveFailure {
    detail: String,
    dismissed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum PersistenceSource {
    Session,
    Composer,
}

impl std::ops::Deref for SessionStateWriter {
    type Target = StorageWriter;

    fn deref(&self) -> &Self::Target {
        &self.worker
    }
}

impl SessionStateWriter {
    pub(in crate::app) fn new(cx: &mut gpui::Context<FarcasterApp>) -> Self {
        let (writer, updates) = StorageWriter::spawn(persistence::shared);
        observe_updates(PersistenceSource::Session, updates, cx);
        Self {
            worker: writer,
            errors: Default::default(),
        }
    }

    #[cfg(test)]
    fn spawn(
        open: impl Fn() -> Result<crate::storage::SharedStateStore, String> + Send + 'static,
    ) -> (Self, async_channel::Receiver<Result<(), String>>) {
        let (writer, updates) = StorageWriter::spawn(open);
        (
            Self {
                worker: writer,
                errors: Default::default(),
            },
            updates,
        )
    }

    pub(in crate::app) fn warning(&self) -> Option<(PersistenceSource, &str)> {
        [PersistenceSource::Composer, PersistenceSource::Session]
            .into_iter()
            .find_map(|source| {
                let failure = self.errors[source as usize].as_ref()?;
                (!failure.dismissed).then_some((source, failure.detail.as_str()))
            })
    }

    pub(in crate::app) fn dismiss_warning(&mut self, source: PersistenceSource, detail: &str) {
        if let Some(failure) = &mut self.errors[source as usize]
            && failure.detail == detail
        {
            failure.dismissed = true;
        }
    }

    fn update_error(&mut self, source: PersistenceSource, result: Result<(), String>) {
        let current = &mut self.errors[source as usize];
        match result {
            Err(detail)
                if current
                    .as_ref()
                    .is_none_or(|failure| failure.detail != detail) =>
            {
                zlog::warn!("Failed to persist session or composer state: {detail}");
                *current = Some(SaveFailure {
                    detail,
                    dismissed: false,
                });
            }
            Err(_) => {}
            Ok(()) => *current = None,
        }
    }
}

pub(super) type DraftIdentity = Result<crate::sessions::AppSessionId, String>;

pub(in crate::app) struct DraftReceipts {
    sender: async_channel::Sender<DraftReceipt>,
}

enum DraftReceipt {
    Save {
        snapshot: DraftSession,
        revision: u64,
        receipt: async_channel::Receiver<DraftIdentity>,
    },
    Drain(futures::channel::oneshot::Sender<Result<(), String>>),
}

impl super::SessionState {
    pub(super) fn save_draft_with_receipt(&self, draft: &DraftSession) -> Result<u64, String> {
        let receipt = self.writer.save_draft_with_identity(draft.clone())?;
        let revision = self.writer.revision();
        self.draft_receipts
            .sender
            .try_send(DraftReceipt::Save {
                snapshot: draft.clone(),
                revision,
                receipt,
            })
            .map_err(|_| "Draft save observer stopped".to_owned())?;
        Ok(revision)
    }

    pub(in crate::app) fn drain_draft_receipts(
        &self,
    ) -> impl Future<Output = Result<(), String>> + use<> {
        let (done, drafts) = futures::channel::oneshot::channel();
        let _ = self
            .draft_receipts
            .sender
            .try_send(DraftReceipt::Drain(done));
        async move {
            drafts
                .await
                .map_err(|_| "Draft save observer stopped".to_owned())?
        }
    }

    fn draft_save_result(&self) -> Result<(), String> {
        if self
            .pending_draft_saves
            .iter()
            .any(|id| !self.submitted_drafts.contains_key(id))
        {
            return Err(self
                .error
                .clone()
                .unwrap_or_else(|| "Draft save failed".into()));
        }
        Ok(())
    }
}

pub(in crate::app) fn observe_draft_receipts(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<FarcasterApp>,
) -> DraftReceipts {
    let (sender, receipts) = async_channel::unbounded();
    cx.spawn_in(window, async move |weak, cx| {
        while let Ok(next) = receipts.recv().await {
            let update = match next {
                DraftReceipt::Save {
                    snapshot,
                    revision,
                    receipt,
                } => {
                    let result = receipt.recv().await.unwrap_or_else(|_| {
                        Err("Session state writer stopped before saving".into())
                    });
                    weak.update_in(cx, |app, window, cx| {
                        app.finish_draft_save(snapshot, revision, result, window, cx);
                    })
                }
                DraftReceipt::Drain(done) => weak.update(cx, |app, _| {
                    let _ = done.send(app.sessions.draft_save_result());
                }),
            };
            if update.is_err() {
                break;
            }
        }
    })
    .detach();
    DraftReceipts { sender }
}

pub(in crate::app) fn observe_updates(
    source: PersistenceSource,
    updates: async_channel::Receiver<Result<(), String>>,
    cx: &mut gpui::Context<FarcasterApp>,
) {
    cx.spawn(async move |weak, cx| {
        while let Ok(result) = updates.recv().await {
            if weak
                .update(cx, |app, cx| {
                    app.sessions.writer.update_error(source, result);
                    app.notify_session_rail_shell(cx);
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
pub(in crate::app) use tests::paused_writer;

#[cfg(test)]
#[path = "state_writer_tests.rs"]
mod tests;
