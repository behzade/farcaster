use crate::app::ui::primitives::SelectionStyle as _;
use crate::{app::session::status::run_status_label, runtime::RunStatus};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, CursorStyle, InteractiveElement as _, IntoElement,
    ParentElement as _, RenderOnce, Role, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    Window, div,
};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use std::time::{Duration, SystemTime};

use super::{
    drag::DraggedSession,
    groups::SessionRailKind,
    hover::{draft_hover_details, session_tooltip_content},
    rows::{
        RowLayout, archive_action, archived_options, project_badge, project_label,
        project_metadata, relative_age, row_context_menu, session_row_content, session_row_height,
        session_row_trailing, session_status_icon, session_title,
    },
};
use crate::{
    app::FarcasterApp,
    app::ui::primitives::{AppTooltip as _, DeleteButton, ReorderPosition, ReorderTargetExt as _},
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

fn draft_title(draft: &DraftSession, text: &str) -> String {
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

fn archive_draft_action(
    id: &str,
    archived: bool,
    action_group: String,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    let draft_id = id.to_owned();
    archive_action(id, archived, action_group, move |apply, window, cx| {
        let _ = entity.update(cx, |this, cx| {
            this.request_draft_archive(draft_id.clone(), apply, window, cx);
        });
    })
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
        let drag = DraggedSession {
            app_session_id: target_app_session_id,
            kind: if archived {
                SessionRailKind::Archived
            } else {
                SessionRailKind::Project
            },
            title: title.clone(),
            project: project_label(&draft.project),
        };
        let drag_move_entity = entity.clone();
        let drop_entity = entity.clone();
        let drag_entity = entity.clone();
        let action_group = format!("draft-actions-{id}");
        let hover_details = draft_hover_details(&draft, title.clone(), status_text);
        let discard_id = id.clone();
        let discard_entity = entity.clone();
        let discard = move |window: &mut Window, cx: &mut App| {
            let _ = discard_entity.update(cx, |this, cx| {
                this.discard_draft(&discard_id, window, cx);
            });
        };
        let discard_menu = {
            let discard = discard.clone();
            move |menu: PopupMenu, _: &mut Window, _: &mut gpui::Context<PopupMenu>| {
                let discard = discard.clone();
                menu.item(
                    PopupMenuItem::new("Discard draft")
                        .icon(crate::app::ui::assets::AppIcon::Trash)
                        .on_click(move |_, window, cx| discard(window, cx)),
                )
            }
        };
        let options =
            archived.then(|| archived_options(&identity, &action_group, discard_menu.clone()));
        let action = if draft.submitted || archived {
            archive_draft_action(&id, archived, action_group.clone(), entity.clone())
        } else {
            div()
                .debug_selector(|| "session-delete-action".into())
                .child(
                    DeleteButton::new(format!("discard-{id}"), "Discard draft")
                        .reveal_on(action_group.clone())
                        .on_delete(discard),
                )
                .into_any_element()
        };
        div()
            .when(!variable_height, |row| row.h(session_row_height()))
            .w_full()
            .child(
                div()
                    .id(format!("session-{id}"))
                    .debug_selector(|| format!("draft-row:{title}"))
                    .app_tooltip_element(move |_, _| session_tooltip_content(&hover_details))
                    .role(Role::Button)
                    .aria_label(format!(
                        "Open {status_text} session: {title} in {}. {}",
                        project.display(),
                        layout.detail.as_deref().unwrap_or_default()
                    ))
                    .aria_selected(selected)
                    .tab_index(0)
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        crate::app::ui::primitives::preserve_pointer_focus,
                    )
                    .w_full()
                    .when(!variable_height, |row| row.h(session_row_height()))
                    .relative()
                    .flex()
                    .items_stretch()
                    .px(super::rail_inset())
                    .rounded(theme().radius)
                    .group(action_group.clone())
                    .bg(theme().colors.panel)
                    .selection_style(selected)
                    .hover(|row| row.bg(theme().colors.highlight))
                    .focus(|row| {
                        row.shadow(crate::app::ui::primitives::focus_outline(
                            theme().colors.indicator,
                        ))
                    })
                    .cursor(CursorStyle::PointingHand)
                    .when(!layout.filtered, |row| {
                        row.on_drag(drag, move |drag, _, _, cx| {
                            let _ = drag_entity.update(cx, |this, cx| this.begin_session_drag(cx));
                            cx.new(|_| drag.clone())
                        })
                        .can_drop(move |value, _, _| {
                            value.downcast_ref::<DraggedSession>().is_some_and(|drag| {
                                drag.can_drop_on(SessionRailKind::Project, target_app_session_id)
                            })
                        })
                        .reorder_target::<DraggedSession>(
                            drop_position,
                            theme().colors.indicator,
                            theme().colors.highlight,
                            move |position, _, cx| {
                                let _ = drag_move_entity.update(cx, |this, cx| {
                                    this.update_session_drop_target(
                                        target_app_session_id,
                                        position,
                                        cx,
                                    );
                                });
                            },
                            move |drag, window, cx| {
                                cx.stop_propagation();
                                let _ = drop_entity.update(cx, |this, cx| {
                                    this.complete_session_row_drop(
                                        drag,
                                        SessionRailKind::Project,
                                        window,
                                        cx,
                                    );
                                });
                            },
                        )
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
                        project_metadata(
                            (!layout.grouped).then(|| project_badge(&draft.project)),
                            age,
                        ),
                        session_row_trailing(
                            draft.harness,
                            session_status_icon(
                                &identity,
                                layout.status(Some(status)),
                                layout.working.as_ref(),
                            ),
                            action,
                            options,
                            action_group,
                        ),
                    ))
                    .into_any_element()
                    .when(!draft.submitted || archived, |row| {
                        row_context_menu(&identity, row, discard_menu)
                    }),
            )
            .into_any_element()
    }
}
