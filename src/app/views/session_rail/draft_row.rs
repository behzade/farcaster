use crate::{app::session::status::run_status_label, runtime::RunStatus};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use std::time::{Duration, SystemTime};

use super::{
    drag::DraggedSession,
    groups::SessionRailKind,
    hover::{draft_hover_details, session_tooltip_content},
    rows::{
        RowActions, RowLayout, pin_menu_item, project_badge, project_metadata, relative_age,
        row_context_menu, session_row, session_row_content, session_row_height,
        session_row_trailing, session_title,
    },
};
use crate::{
    app::FarcasterApp,
    app::ui::assets::AppIcon,
    app::ui::primitives::{AppIconSize, AppTooltip as _, ReorderPosition, app_icon},
    app::ui::theme::theme,
    sessions::DraftSession,
};

fn prompt_line(text: &str) -> &str {
    text.trim_start()
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end()
}

impl FarcasterApp {
    pub(in crate::app) fn notify_rail_for_draft_edit(
        &self,
        text: &str,
        cx: &mut gpui::Context<Self>,
    ) {
        let buffers = &self.composer.sessions;
        if let Some(id) = crate::sessions::draft_id(buffers.current_target())
            && !self.sessions.submitted_drafts.contains_key(id)
        {
            let previous = buffers.text_for(buffers.current_buffer());
            if !self.navigation.session_filter.is_empty() && previous != text {
                self.invalidate_active_rail_rows(cx);
            } else if prompt_line(previous) != prompt_line(text) {
                self.notify_session_rail_shell(cx);
            }
        }
    }
}

pub(in crate::app::views) fn draft_title(draft: &DraftSession, text: &str) -> String {
    if let Some(title) = draft
        .title
        .as_ref()
        .filter(|title| !title.trim().is_empty())
    {
        return title.clone();
    }
    if !draft.submitted {
        let line = prompt_line(text);
        if !line.is_empty() {
            return line.chars().take(160).collect();
        }
    }
    "New session".into()
}

pub(super) struct DraftRowInput {
    pub(super) selected: bool,
    pub(super) status: RunStatus,
    pub(super) archived: bool,
    pub(super) drop_position: Option<ReorderPosition>,
    pub(super) layout: RowLayout,
}

#[derive(IntoElement)]
pub(super) struct DraftRow {
    draft: DraftSession,
    input: DraftRowInput,
    entity: WeakEntity<FarcasterApp>,
}

impl DraftRow {
    pub(super) fn new(
        draft: &DraftSession,
        input: DraftRowInput,
        entity: WeakEntity<FarcasterApp>,
    ) -> Self {
        Self {
            draft: draft.clone(),
            input,
            entity,
        }
    }
}

impl RenderOnce for DraftRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Self {
            draft,
            input:
                DraftRowInput {
                    selected,
                    status,
                    archived,
                    drop_position,
                    layout,
                },
            entity,
        } = self;
        let question = layout.question(Some(status));
        let variable_height = layout.detail.is_some();
        let status_text = run_status_label(status);
        let id = draft.id.clone();
        let identity = crate::sessions::draft_target(&id);
        let project = draft.project.clone();
        let app = entity.upgrade();
        let text = app
            .as_ref()
            .map_or("", |app| app.read(cx).composer.sessions.text_for(&identity));
        let title = draft_title(&draft, text);
        let age = relative_age(SystemTime::UNIX_EPOCH + Duration::from_millis(draft.created_ms));
        let target_app_session_id = draft.app_session_id;
        let label = crate::app::views::project_label(app, &project, cx);
        let drag = DraggedSession {
            app_session_id: target_app_session_id,
            kind: if archived {
                SessionRailKind::Archived
            } else {
                SessionRailKind::Project
            },
            title: title.clone(),
            project: label.clone(),
        };
        let actions = RowActions::new(&identity, selected, archived);
        let hover_details = draft_hover_details(&draft, &label, title.clone(), status_text);
        let discard_id = id.clone();
        let discard_entity = entity.clone();
        let discard = move |window: &mut Window, cx: &mut App| {
            let _ = discard_entity.update(cx, |this, cx| {
                this.discard_draft(&discard_id, window, cx);
            });
        };
        let menu = {
            let discard = discard.clone();
            let pin = entity.clone();
            let submitted = draft.submitted;
            move |menu: PopupMenu, _: &mut Window, cx: &mut gpui::Context<PopupMenu>| {
                let menu = pin_menu_item(menu, target_app_session_id, archived, pin.clone(), cx);
                if submitted && !archived {
                    return menu;
                }
                let discard = discard.clone();
                menu.item(
                    PopupMenuItem::new("Discard draft")
                        .icon(AppIcon::Trash)
                        .on_click(move |_, window, cx| discard(window, cx)),
                )
            }
        };
        let options = actions.archived_menu(&menu);
        let pin = actions.pin(target_app_session_id, layout.pinned, entity.clone());
        let action = if draft.submitted || archived {
            let draft_id = id.clone();
            let entity = entity.clone();
            actions.archive(&id, move |apply, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.request_draft_archive(draft_id.clone(), apply, window, cx);
                });
            })
        } else {
            actions
                .button(format!("discard-{id}"), "Discard draft")
                .debug_selector(|| "session-delete-action".into())
                .text_color(theme().colors.danger)
                .child(app_icon(AppIcon::Trash, AppIconSize::Control))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    discard(window, cx);
                })
                .into_any_element()
        };
        div()
            .when(!variable_height, |row| row.h(session_row_height()))
            .w_full()
            .px(theme().space.xs)
            .child(
                session_row(format!("session-{id}"), selected, variable_height)
                    .debug_selector(|| format!("draft-row:{title}"))
                    .app_tooltip_element(move |_, _| session_tooltip_content(&hover_details))
                    .aria_label(format!(
                        "Open {status_text} session: {title} in {label}. {}{}",
                        if layout.pinned { "Pinned. " } else { "" },
                        layout.detail.as_deref().unwrap_or_default()
                    ))
                    .group(actions.group)
                    .when(!layout.filtered, |row| {
                        drag.bind(row, layout.working, drop_position, &entity)
                    })
                    .on_click(move |_, window, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.resume_draft_and_focus(id.clone(), project.clone(), window, cx);
                        });
                    })
                    .child(session_row_content(
                        &layout,
                        question,
                        session_title(title, selected, archived, question).into_any_element(),
                        pin,
                        project_metadata(
                            (!layout.grouped).then(|| project_badge(&draft.project, label)),
                            age,
                        ),
                        session_row_trailing(layout.status(Some(status)), action, options),
                    ))
                    .into_any_element()
                    .when(
                        !draft.submitted || archived || target_app_session_id > 0,
                        |row| row_context_menu(&identity, row, menu),
                    ),
            )
            .into_any_element()
    }
}
