use std::path::Path;

use crate::sessions::{
    DraftSession, SessionOrder, SessionSummary,
    sidebar::{self, Row},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::app) enum SessionRailKind {
    Project,
    Archived,
}

#[derive(Clone, Debug)]
pub(super) struct SessionRailItem {
    pub(super) session: SessionSummary,
    pub(super) kind: SessionRailKind,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub(super) enum ActiveSessionItem {
    Draft(DraftSession),
    Session(SessionRailItem),
}

impl ActiveSessionItem {
    pub(super) fn app_session_id(&self) -> i64 {
        match self {
            Self::Draft(draft) => draft.app_session_id,
            Self::Session(item) => item.session.app_session_id,
        }
    }

    pub(super) fn order_key(&self, order: &SessionOrder) -> sidebar::ActiveKey {
        order.active_key(
            self.app_session_id(),
            matches!(self, Self::Draft(draft) if !draft.submitted),
        )
    }

    pub(super) fn project(&self) -> &Path {
        match self {
            Self::Draft(draft) => draft.project.as_path(),
            Self::Session(item) => item.session.project.as_path(),
        }
    }
}

pub(super) use crate::sessions::sidebar::{draft_archive_order, session_archive_order};

#[derive(Clone, Debug, Default)]
pub(super) struct SessionRailLists {
    pub(super) active: Vec<ActiveSessionItem>,
    pub(super) archived: Vec<ActiveSessionItem>,
    pub(super) archived_count: usize,
}

#[cfg(test)]
pub(super) fn session_rail_lists(
    sessions: &[SessionSummary],
    drafts: &[DraftSession],
    project_filter: Option<&Path>,
    manual_order: &[i64],
) -> SessionRailLists {
    session_rail_lists_for_roots(
        crate::sessions::root_sessions(sessions),
        drafts,
        project_filter,
        manual_order,
    )
}

#[cfg(test)]
pub(super) fn session_rail_lists_for_roots<'a>(
    roots: impl IntoIterator<Item = &'a SessionSummary>,
    drafts: &[DraftSession],
    project_filter: Option<&Path>,
    manual_order: &[i64],
) -> SessionRailLists {
    build_session_rail_lists(
        roots,
        drafts,
        |p| project_filter.is_none_or(|f| f == p),
        &SessionOrder::from_legacy(manual_order),
        true,
        |_| {},
    )
}

pub(super) fn active_session_rail_lists_for_roots<'a, 'd>(
    roots: impl IntoIterator<Item = &'a SessionSummary>,
    drafts: impl IntoIterator<Item = &'d DraftSession>,
    project_filter: impl Fn(&Path) -> bool,
    order: &SessionOrder,
    present_draft: impl Fn(&mut DraftSession),
) -> SessionRailLists {
    build_session_rail_lists(roots, drafts, project_filter, order, false, present_draft)
}

pub(super) fn archived_session_rows_for_roots<'a, 'd>(
    roots: impl IntoIterator<Item = &'a SessionSummary>,
    drafts: impl IntoIterator<Item = &'d DraftSession>,
    project_filter: impl Fn(&Path) -> bool,
) -> Vec<ActiveSessionItem> {
    build_session_rail_lists(
        roots.into_iter().filter(|row| row.archived),
        drafts.into_iter().filter(|draft| draft.archived),
        project_filter,
        &SessionOrder::default(),
        true,
        |_| {},
    )
    .archived
}

fn build_session_rail_lists<'a, 'd>(
    roots: impl IntoIterator<Item = &'a SessionSummary>,
    drafts: impl IntoIterator<Item = &'d DraftSession>,
    project_filter: impl Fn(&Path) -> bool,
    order: &SessionOrder,
    include_archived: bool,
    present_draft: impl Fn(&mut DraftSession),
) -> SessionRailLists {
    #[cfg(test)]
    tests::record_list_build();
    let drafts = drafts
        .into_iter()
        .filter(|draft| project_filter(&draft.project))
        .cloned()
        .map(|mut draft| {
            if !draft.archived {
                present_draft(&mut draft);
            }
            draft
        });
    let catalog = sidebar::catalog(
        roots.into_iter().filter(|row| project_filter(&row.project)),
        drafts,
        order,
        include_archived,
    );
    let item = |row| match row {
        Row::Draft(draft) => ActiveSessionItem::Draft(draft),
        Row::Session(session) => ActiveSessionItem::Session(SessionRailItem {
            kind: if session.archived {
                SessionRailKind::Archived
            } else {
                SessionRailKind::Project
            },
            session: session.clone(),
        }),
    };
    SessionRailLists {
        active: catalog.active.into_iter().map(item).collect(),
        archived: catalog.archived.into_iter().map(item).collect(),
        archived_count: catalog.archived_count,
    }
}

#[cfg(test)]
#[path = "groups_scale_tests.rs"]
mod scale_tests;
#[cfg(test)]
#[path = "groups_tests.rs"]
mod tests;
