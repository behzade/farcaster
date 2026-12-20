use super::*;
use crate::sessions::{
    AppSessionId,
    sidebar::{self, Placement, Row, Sections},
};

struct CatalogRow {
    session: Session,
    project: PathBuf,
    search: Arc<str>,
}

pub(super) struct Catalog {
    rows: Sections<CatalogRow>,
    query: String,
    offset: usize,
    sidebar: bool,
    counts: Option<link::SidebarCounts>,
}

impl FarcasterApp {
    // Expose an unbound draft under its negative ID until its root session
    // becomes available. Only an unsubmitted draft can accept a first prompt.
    fn mobile_sidebar_drafts(&self) -> impl Iterator<Item = &DraftSession> {
        self.sessions.drafts.iter().filter(|draft| {
            draft.app_session_id > 0
                && draft.harness.is_some()
                && self.sessions.all.by_app_id(draft.app_session_id).is_none()
        })
    }

    pub(super) fn mobile_catalog(&self, query: String, offset: usize, sidebar: bool) -> Work {
        if query.len() > 1024 {
            return Work::Ready(reject("Search is too long."));
        }
        let query = query.trim().to_lowercase();
        let drafts = self
            .mobile_sidebar_drafts()
            .filter(|draft| sidebar || draft.can_change_project())
            .cloned()
            .map(|mut draft| {
                self.present_rail_draft(&mut draft);
                draft
            });
        let catalog = sidebar::catalog(
            self.sessions
                .all
                .roots()
                .filter(|row| row.app_session_id > 0),
            drafts,
            &self.sessions.order,
            sidebar,
        );
        let rows = catalog
            .active
            .into_iter()
            .chain(catalog.archived)
            .enumerate()
            .map(|(index, row)| {
                let mut place = if sidebar {
                    self.sidebar_placement(row.id())
                } else {
                    Placement::default()
                };
                place.archived = row.archived();
                (index as u32, row, place)
            });
        let sections = Sections::split(rows, false, |(_, _, place)| *place);
        // Only convert the requested page on the UI thread. A search needs
        // all rows until the background thread has resolved project names.
        let waiting = self.waiting_roots();
        let (skip, limit, counts) = if query.is_empty() {
            (offset, CATALOG_PAGE_SIZE, Some(section_counts(&sections)))
        } else {
            (0, usize::MAX, None)
        };
        let prepare = |items: Vec<(u32, Row<'_>, Placement)>| {
            items
                .into_iter()
                .skip(skip)
                .take(limit)
                .filter_map(|(position, row, place)| {
                    let item = sidebar.then(|| self.sidebar_item(&row, position, place));
                    self.catalog_row(row, &waiting, item)
                })
                .collect()
        };
        Work::Catalog(Catalog {
            rows: Sections {
                pinned: prepare(sections.pinned),
                active: prepare(sections.active),
                working: prepare(sections.working),
                archived: prepare(sections.archived),
            },
            query,
            offset,
            sidebar,
            counts,
        })
    }

    fn catalog_row(
        &self,
        row: Row<'_>,
        waiting: &std::collections::HashSet<crate::sessions::SessionKey>,
        item: Option<link::SidebarItem>,
    ) -> Option<CatalogRow> {
        let (mut session, status, project, search) = match row {
            Row::Session(row) => (
                session_summary(row),
                self.rail_row_status(
                    row,
                    !waiting.is_empty() && waiting.contains(&row.catalog_key()),
                ),
                row.project.clone(),
                row.search.clone(),
            ),
            Row::Draft(draft) => (
                MobileTarget::draft(&draft)?.info,
                self.draft_rail_status(&draft),
                draft.project,
                Arc::from(""),
            ),
        };
        session.status = Some(status);
        session.sidebar = item;
        Some(CatalogRow {
            session,
            project,
            search,
        })
    }

    fn sidebar_item(&self, row: &Row<'_>, position: u32, place: Placement) -> link::SidebarItem {
        let (path, awaiting_session) = match row {
            Row::Draft(draft) => (&draft.project, !draft.can_change_project()),
            Row::Session(chat) => (&chat.project, false),
        };
        let folders = &self.sessions.folders;
        let folder = folders
            .folder_for(row.id())
            .and_then(|id| folders.folders.iter().enumerate().find(|(_, f)| f.id == id))
            .map(|(position, folder)| link::SidebarFolder {
                position: position as u32,
                name: folder.name.clone(),
            });
        let project = self.project.default_for(path);
        link::SidebarItem {
            position,
            pin: place.pin.map(|i| i as u32),
            working: place.working.map(|i| i as u32),
            archived: place.archived,
            awaiting_session,
            folder,
            project_position: folders
                .project_order
                .iter()
                .position(|path| path == project)
                .map(|i| i as u32),
        }
    }

    fn mobile_sidebar_draft(&self, id: i64) -> Option<&DraftSession> {
        let id = id.checked_neg().filter(|id| *id > 0)?;
        self.mobile_sidebar_drafts()
            .find(|draft| draft.app_session_id == id)
    }

    pub(super) fn mobile_session_info(&self, id: i64) -> Work {
        let (mut session, archived, awaiting_session) =
            if let Some(row) = self.mobile_root(id).filter(|row| row.archived) {
                (session_summary(row), true, false)
            } else if let Some(mut draft) = self.mobile_sidebar_draft(id).cloned() {
                self.present_rail_draft(&mut draft);
                if !draft.archived && draft.can_change_project() {
                    return self.mobile_controls(id, None);
                }
                let Some(mut target) = MobileTarget::draft(&draft) else {
                    return Work::Ready(reject(UNAVAILABLE));
                };
                target.info.status = Some(self.draft_rail_status(&draft));
                (target.info, draft.archived, !draft.can_change_project())
            } else {
                return self.mobile_controls(id, None);
            };
        session.sidebar = Some(link::SidebarItem {
            archived,
            awaiting_session,
            ..Default::default()
        });
        Work::Ready(Response::SessionInfo {
            session,
            controls: Default::default(),
        })
    }

    pub(super) fn set_mobile_archived(
        &mut self,
        id: i64,
        archived: bool,
        cx: &mut Context<Self>,
    ) -> Work {
        let target = if let Some(row) = self.mobile_root(id).filter(|row| row.archived != archived)
        {
            if archived
                && crate::app::session::activity::session_row_family_has_active_work(
                    &self.sessions.all,
                    Some(row),
                    &row.path,
                    &self.activity.run_statuses,
                    &self.activity.agents,
                    &self.snapshot,
                    &self.composer.pending_submissions,
                )
            {
                return Work::Ready(reject(
                    "This chat has active work. Stop it before archiving.",
                ));
            }
            AppSessionId::new(id)
        } else if !archived {
            self.mobile_sidebar_draft(id)
                .filter(|draft| draft.archived)
                .and_then(|draft| AppSessionId::new(draft.app_session_id))
        } else {
            None
        };
        let Some(target) = target else {
            return Work::Ready(reject(UNAVAILABLE));
        };
        match self.queue_archive_write(
            crate::runtime::ArchiveTarget::App(target),
            !archived,
            archived,
            None,
            cx,
        ) {
            Ok(sequence) => {
                let (reply, result) = async_channel::bounded(1);
                self.mobile_sessions.archives.insert(sequence, reply);
                Work::Controls(
                    result,
                    if archived {
                        Response::Archived
                    } else {
                        Response::SidebarUpdated
                    },
                )
            }
            Err(error) => Work::Ready(reject(&error)),
        }
    }

    fn mobile_order_id(&self, id: i64) -> Option<i64> {
        if id < 0 {
            self.mobile_sidebar_draft(id)
                .filter(|draft| !draft.archived)
                .map(|draft| draft.app_session_id)
        } else {
            self.mobile_session(id).map(|row| row.app_session_id)
        }
    }

    pub(super) fn pin_mobile_session(
        &mut self,
        id: i64,
        pinned: bool,
        cx: &mut Context<Self>,
    ) -> Work {
        let Some(id) = self.mobile_order_id(id) else {
            return Work::Ready(reject(UNAVAILABLE));
        };
        let saved = self.set_session_pinned(id, pinned, cx);
        self.confirm_mobile_order(saved)
    }

    pub(super) fn move_mobile_session(
        &mut self,
        id: i64,
        target: i64,
        after: bool,
        grouped: bool,
        cx: &mut Context<Self>,
    ) -> Work {
        let (Some(id), Some(target)) = (self.mobile_order_id(id), self.mobile_order_id(target))
        else {
            return Work::Ready(reject(UNAVAILABLE));
        };
        if id == target
            || self
                .sidebar_placement(target)
                .working_position(grouped)
                .is_some()
        {
            return Work::Ready(reject("Choose an Active or pinned session."));
        }
        let saved = self.move_session_relative(id, target, after, grouped, cx);
        self.confirm_mobile_order(saved)
    }

    fn confirm_mobile_order(&self, saved: bool) -> Work {
        if saved {
            Work::SaveOrder(Box::pin(self.sessions.writer.flush()))
        } else {
            Work::Ready(reject("Could not save the session order."))
        }
    }
}

fn section_counts<T>(sections: &Sections<T>) -> link::SidebarCounts {
    link::SidebarCounts {
        pinned: sections.pinned.len() as u32,
        active: sections.active.len() as u32,
        working: sections.working.len() as u32,
        archived: sections.archived.len() as u32,
    }
}

impl Catalog {
    pub(super) fn finish(self) -> Response {
        let Self {
            mut rows,
            query,
            offset,
            sidebar,
            counts,
        } = self;
        let mut store = crate::app::project::locations::open_store().ok();
        let mut locations = HashMap::new();
        let words = query.split_whitespace().collect::<Vec<_>>();
        for section in [
            &mut rows.pinned,
            &mut rows.active,
            &mut rows.working,
            &mut rows.archived,
        ] {
            section.retain_mut(|row| {
                let session = &mut row.session;
                let path = &row.project;
                if let Some(location) = locations.entry(path.clone()).or_insert_with(|| {
                    let s = store.as_mut()?;
                    s.known_project_location(path)
                        .ok()
                        .flatten()
                        .or_else(|| s.project_location(path).ok())
                }) {
                    session.project_uid = Some(link::ProjectId(location.uid));
                    session.project.clone_from(&location.name);
                }
                if words.is_empty() {
                    return true;
                }
                let title = session.title.to_lowercase();
                let project = session.project.to_lowercase();
                let path = path.to_string_lossy().to_lowercase();
                words.iter().all(|word| {
                    row.search.contains(*word)
                        || title.contains(*word)
                        || project.contains(*word)
                        || path.contains(*word)
                })
            });
        }
        let skip = if counts.is_some() { 0 } else { offset };
        let counts = counts.unwrap_or_else(|| section_counts(&rows));
        let more = [
            counts.pinned,
            counts.active,
            counts.working,
            counts.archived,
        ]
        .into_iter()
        .any(|count| count as usize > offset.saturating_add(CATALOG_PAGE_SIZE));
        let sessions = [rows.pinned, rows.active, rows.working, rows.archived]
            .into_iter()
            .flat_map(|section| section.into_iter().skip(skip).take(CATALOG_PAGE_SIZE))
            .map(|row| row.session)
            .collect();
        Response::Catalog {
            machine_name: machine_name(),
            sessions,
            more,
            counts: sidebar.then_some(counts),
        }
    }
}

#[cfg(test)]
#[path = "sidebar_tests.rs"]
mod tests;
