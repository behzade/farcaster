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
    pending: usize,
    drain: Option<futures::channel::oneshot::Sender<Result<(), String>>>,
}

struct DraftReceipt {
    snapshot: DraftSession,
    revision: u64,
    receipt: async_channel::Receiver<DraftIdentity>,
}

impl DraftReceipts {
    pub(super) fn save(
        &mut self,
        writer: &SessionStateWriter,
        draft: &DraftSession,
    ) -> Result<u64, String> {
        let receipt = writer.save_draft_with_identity(draft.clone())?;
        let revision = writer.revision();
        self.sender
            .try_send(DraftReceipt {
                snapshot: draft.clone(),
                revision,
                receipt,
            })
            .map_err(|_| "Draft save observer stopped".to_owned())?;
        self.pending += 1;
        Ok(revision)
    }

    pub(in crate::app) fn drain(&mut self) -> impl Future<Output = Result<(), String>> + use<> {
        let (done, drafts) = futures::channel::oneshot::channel();
        if self.pending == 0 {
            let _ = done.send(Ok(()));
        } else {
            self.drain = Some(done);
        }
        async move {
            drafts
                .await
                .map_err(|_| "Draft save observer stopped".to_owned())?
        }
    }

    // Quit must see the actual outcome even if a failed edit queued a successful rollback.
    fn finish(&mut self, result: Result<(), String>) {
        self.pending -= 1;
        if (self.pending == 0 || result.is_err())
            && let Some(done) = self.drain.take()
        {
            let _ = done.send(result);
        }
    }
}

pub(in crate::app) fn observe_draft_receipts(
    window: &mut gpui::Window,
    cx: &mut gpui::Context<FarcasterApp>,
) -> DraftReceipts {
    let (sender, receipts) = async_channel::unbounded::<DraftReceipt>();
    cx.spawn_in(window, async move |weak, cx| {
        while let Ok(save) = receipts.recv().await {
            let result = save
                .receipt
                .recv()
                .await
                .unwrap_or_else(|_| Err("Session state writer stopped before saving".into()));
            if weak
                .update_in(cx, |app, window, cx| {
                    let outcome =
                        app.finish_draft_save(save.snapshot, save.revision, result, window, cx);
                    app.sessions.draft_receipts.finish(outcome);
                })
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
    DraftReceipts {
        sender,
        pending: 0,
        drain: None,
    }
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
