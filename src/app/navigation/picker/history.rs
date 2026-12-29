use super::*;
use crate::storage::MessageHit;
use std::sync::Arc;

pub(super) fn configure(delegate: &mut PickerDelegate, app: WeakEntity<FarcasterApp>) {
    delegate.on_search(Box::new(move |query, window, cx| {
        let query = query.to_owned();
        let app = app.clone();
        cx.spawn_in(window, async move |list, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            // Dropping the picker or typing another query cancels the next index batch.
            let lifetime = Arc::new(());
            let token = Arc::downgrade(&lifetime);
            let result = cx
                .background_executor()
                .spawn(async move {
                    crate::app::persistence::shared()?
                        .search_messages(&query, || token.upgrade().is_none())
                })
                .await;
            drop(lifetime);
            let _ = app.update_in(cx, |app, window, cx| {
                let Some(picker) = app
                    .navigation
                    .picker
                    .as_mut()
                    .filter(|p| p.list.downgrade() == list)
                else {
                    return;
                };
                let rows = picker.history_rows(&app.sessions.all, &app.project, result);
                picker.replace_rows(rows, window, cx);
            });
        })
    }));
}

impl PickerState {
    fn history_rows(
        &mut self,
        catalog: &crate::sessions::SessionCatalog,
        projects: &crate::app::project::ProjectState,
        result: Result<Vec<MessageHit>, String>,
    ) -> Vec<PickerRow> {
        self.commands.clear();
        let hits = match result {
            Ok(hits) => hits,
            Err(error) => {
                let row = PickerRow::new(
                    "error",
                    AppIcon::WarningCircle,
                    "Couldn’t search history",
                    Some(error),
                    None,
                    "",
                );
                return vec![row.disabled(true)];
            }
        };
        hits.into_iter()
            .enumerate()
            .filter_map(|(index, hit)| {
                let session = catalog.by_app_id(hit.session_id)?;
                let date = time::OffsetDateTime::from(session.modified).date();
                let project = projects.label(&session.project);
                let role = if hit.user { "You" } else { "Assistant" };
                let excerpt = hit.excerpt.split_whitespace().collect::<Vec<_>>().join(" ");
                Some(picker_row(
                    &mut self.commands,
                    &format!("history:{index}"),
                    PickerCommand::ShowMessage(hit),
                    AppIcon::ChatCircle,
                    &format!("{project} · {date} · {}", session.title),
                    Some(format!("{role} · {excerpt}")),
                    None,
                    "",
                ))
            })
            .collect()
    }
}

impl FarcasterApp {
    pub(super) fn open_message_hit(
        &mut self,
        hit: MessageHit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.sessions.all.by_app_id(hit.session_id) else {
            return;
        };
        let key = row.catalog_key();
        self.clear_session_filter(window, cx);
        self.select_rail_session(key, window, cx);
        self.navigation.message_hit = Some(hit);
        self.reveal_message_hit(cx);
    }

    pub(in crate::app) fn reveal_message_hit(&mut self, cx: &mut Context<Self>) {
        let Some(hit) = &self.navigation.message_hit else {
            return;
        };
        let catalog = &self.sessions.all;
        let Some(row) = catalog.by_app_id(hit.session_id) else {
            return;
        };
        if self.awaiting_selection_snapshot()
            || self.snapshot.selected_session.as_ref() != Some(&row.path)
            || !self.snapshot.matches_catalog_row(catalog, row)
        {
            return;
        }
        let presentation = self.snapshot.transcript_presentation();
        let found = self.views.transcript.update(cx, |view, cx| {
            let found = view.reveal_message_hit(hit, &presentation);
            if found {
                cx.notify();
            }
            found
        });
        if !found {
            if self.snapshot.history_coverage() != Some(crate::agents::HistoryCoverage::Complete) {
                return;
            }
            self.sessions.error = Some("The matching message is no longer available.".into());
            self.notify_session_rail_shell(cx);
        }
        self.navigation.message_hit = None;
    }
}
