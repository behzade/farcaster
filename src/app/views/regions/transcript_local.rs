use super::*;
use crate::app::infrastructure::performance::{SwitchPaintStage, SwitchPaintTrace};
use crate::sessions::{SessionKey, SessionSummary};
use crate::storage::{
    SessionRepository as _, TranscriptDisplay, TranscriptSession, TranscriptStamp,
};
use farcaster_conversation::transcript_loading::{TranscriptRead, load_transcript};
use gpui::AppContext as _;

// A known revision without a preview still invalidates stale runtime snapshots.
pub(in crate::app) type DisplayRead = TranscriptRead<Option<TranscriptStamp>, Option<PreparedPage>>;

#[derive(Clone)]
pub(in crate::app) struct DisplayQuery {
    pub trace: Arc<SwitchPaintTrace>,
    pub path: PathBuf,
    pub project: PathBuf,
    pub harness: crate::agents::Backend,
    pub profile: Option<String>,
}

impl DisplayQuery {
    pub(in crate::app) fn matches(&self, row: &SessionSummary) -> bool {
        row.path == self.path
            && row.project == self.project
            && row.harness == self.harness
            && row
                .profile_id
                .clone()
                .or_else(|| crate::agents::profile_id_from_locator(&row.path))
                == self.profile
    }

    pub(in crate::app) fn read(
        self,
        resident: Option<Option<TranscriptStamp>>,
        full: bool,
        cx: &mut Context<FarcasterApp>,
    ) -> gpui::Task<DisplayRead> {
        cx.background_spawn(async move {
            self.trace.mark(SwitchPaintStage::ReaderStart);
            let result = self.read_page(resident, full).await;
            self.trace.mark(SwitchPaintStage::PagePrepared);
            result.unwrap_or_else(|error| {
                zlog::warn!("Read local transcript: {error}");
                DisplayRead::Missing
            })
        })
    }

    async fn read_page(
        &self,
        resident: Option<Option<TranscriptStamp>>,
        full: bool,
    ) -> Result<DisplayRead, String> {
        let session = TranscriptSession {
            path: &self.path,
            project: &self.project,
            harness: self.harness,
            profile_id: self.profile.as_deref(),
        };
        let repository = crate::app::persistence::shared()?;
        self.trace.mark(SwitchPaintStage::RepositoryReady);
        let read = load_transcript(
            resident,
            full,
            |revision, full| {
                let mode = if full {
                    TranscriptDisplay::Restore
                } else {
                    TranscriptDisplay::Preview
                };
                let result =
                    crate::app::persistence::read_display(&repository, session, revision, mode);
                self.trace.mark(SwitchPaintStage::ReadDone);
                std::future::ready(result)
            },
            |page| PreparedPage::from_store(page, &self.project).map(Some),
        )
        .await;
        match read {
            Ok(DisplayRead::Missing) => {}
            Ok(display) => return Ok(display),
            Err(error) => {
                zlog::warn!("Read local transcript viewport: {error}");
            }
        }
        // Validate the runtime's snapshot even when only it can build the document.
        Ok(match repository.transcript_stamp(session)? {
            Some(stamp) => DisplayRead::Page(Some(stamp), None),
            None => DisplayRead::Missing,
        })
    }
}

pub(super) struct LocalTranscript {
    request: u64,
    buffer: String,
    stamp: Option<TranscriptStamp>,
    pub(super) page: Option<HistoryTail>,
    _read: Option<gpui::Task<()>>,
}

impl LocalTranscript {
    fn matches(&self, app: &FarcasterApp) -> bool {
        self.request == app.lifecycle.switch_sequence
            && self.buffer == app.composer.sessions.current_buffer()
    }
}

impl FarcasterApp {
    pub(in crate::app) fn present_or_read_transcript(
        &mut self,
        query: DisplayQuery,
        key: Option<SessionKey>,
        prepared: Option<DisplayRead>,
        cx: &mut Context<Self>,
    ) {
        let request = self.lifecycle.switch_sequence;
        let buffer = self.composer.sessions.current_buffer().to_owned();
        let view = &self.views.transcript;
        let full = view.read(cx).needs_full_display(&query.path, key.clone());
        if let Some(read) = prepared {
            let installed = view.update(cx, |view, _| {
                view.local = None;
                match read {
                    DisplayRead::Page(stamp, prepared) => {
                        let page = prepared
                            .and_then(|page| view.local_layout(page, &query.path, key.clone()));
                        view.local = Some(LocalTranscript {
                            request,
                            buffer: buffer.clone(),
                            stamp,
                            page,
                            _read: None,
                        });
                        true
                    }
                    DisplayRead::Resident(stamp) => self
                        .sidebar_catalog_row(&self.sessions.all)
                        .is_some_and(|row| view.authorize_resident(row, stamp, request)),
                    DisplayRead::Missing => true,
                }
            });
            if installed {
                return;
            }
        }
        let path = query.path.clone();
        let read = query.read(None, full, cx);
        let apply = cx.spawn(async move |weak, cx| {
            let DisplayRead::Page(stamp, prepared) = read.await else {
                return;
            };
            let _ = weak.update(cx, |app, cx| {
                if app.lifecycle.pending_session_switch.is_none() && !app.awaiting_history_rows(cx)
                {
                    return;
                }
                app.views.transcript.update(cx, |view, cx| {
                    let Some(mut local) = view
                        .local
                        .take_if(|local| local.request == request && local.matches(app))
                    else {
                        return;
                    };
                    local.stamp = stamp;
                    local.page = prepared.and_then(|page| view.local_layout(page, &path, key));
                    view.local = Some(local);
                    cx.notify();
                });
            });
        });
        self.views.transcript.update(cx, |view, _| {
            view.local = Some(LocalTranscript {
                request,
                buffer,
                stamp: None,
                page: None,
                _read: Some(apply),
            });
        });
    }
}

impl TranscriptView {
    pub(in crate::app) fn has_verified_display(&self, app: &FarcasterApp) -> bool {
        self.local
            .as_ref()
            .is_some_and(|local| local.matches(app) && local.stamp.is_some())
            || self.authorized_resident(app).is_some()
    }

    pub(in crate::app) fn needs_full_display(
        &self,
        path: &Path,
        record: Option<SessionKey>,
    ) -> bool {
        self.reading
            .get(&(path.to_owned(), record))
            .is_some_and(|state| !state.allows_history_tail())
    }

    pub(super) fn local_layout(
        &self,
        prepared: PreparedPage,
        path: &Path,
        record: Option<SessionKey>,
    ) -> Option<HistoryTail> {
        let full = prepared.full;
        let coverage = prepared.coverage;
        let mut page = HistoryTail::from_prepared(prepared);
        if full && let Some(saved) = self.reading.get(&(path.to_owned(), record)) {
            if let Some(start) = saved.source_offset(coverage, &page.presentation.items) {
                let mut saved = saved.clone();
                saved.rebase(start, &page.rows);
                saved.apply_to_local(&mut page);
            } else if coverage == crate::agents::HistoryCoverage::Suffix {
                return None;
            }
        }
        Some(page)
    }

    pub(super) fn selected_local_page(&self, app: &FarcasterApp) -> Option<&HistoryTail> {
        let local = self.local.as_ref().filter(|display| display.matches(app))?;
        local.page.as_ref()
    }

    #[cfg(test)]
    pub(crate) fn local_display_items(
        &self,
        app: &FarcasterApp,
    ) -> Option<&PersistentVec<Arc<crate::conversation::TranscriptItem>>> {
        Some(&self.selected_local_page(app)?.presentation.items)
    }

    #[cfg(test)]
    pub(crate) fn local_display_row_count(&self, app: &FarcasterApp) -> usize {
        self.selected_local_page(app)
            .map_or(0, |page| page.rows.len())
    }
}
