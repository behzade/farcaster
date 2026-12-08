use gpui::{
    AnyElement, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};

use crate::{
    agents::{self, SessionStoreMigrationPreview, SessionStoreMigrationReport},
    app::{
        FarcasterApp, OVERLAY_KEY_CONTEXT,
        session::store_migration::SessionStoreMigrationPhase,
        ui::{
            primitives::{ButtonTone, FeedbackTone, button, feedback, modal},
            theme::theme,
        },
    },
};

const MAX_VISIBLE_FAILURES: usize = 5;

pub(in crate::app::views) fn render(
    app: &FarcasterApp,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    let dialog = app
        .sessions
        .store_migration
        .as_ref()
        .expect("visible session store migration");
    let backend_name = agents::backend_display_name(dialog.preview.backend);
    let title = format!("Migrate {backend_name} sessions");
    let dismiss = entity.clone();
    let preview = dialog.preview.clone();
    let copying = dialog.is_copying();
    let error = dialog.error.clone();
    let completed = match &dialog.phase {
        SessionStoreMigrationPhase::Completed(report) => Some(report.clone()),
        _ => None,
    };
    let failed = match &dialog.phase {
        SessionStoreMigrationPhase::Failed(message) => Some(message.clone()),
        _ => None,
    };

    modal(
        "session-store-migration",
        title.clone(),
        &dialog.focus,
        OVERLAY_KEY_CONTEXT,
        move |window, cx| {
            let _ = dismiss.update(cx, |this, cx| {
                this.close_session_store_migration(window, cx)
            });
        },
        move |surface| {
            let body = if let Some(report) = &completed {
                completed_body(&backend_name, report, entity.clone())
            } else {
                preview_body(
                    &backend_name,
                    &preview,
                    copying,
                    failed.as_deref().or(error.as_deref()),
                    entity.clone(),
                )
            };
            surface
                .debug_selector(|| "session-store-migration-dialog".into())
                .w(theme().size(560.0))
                .max_w_full()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme().space.md)
                        .p(crate::app::ui::grid::dialog_inset())
                        .child(
                            div()
                                .text_size(theme().type_scale.display)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme().colors.text)
                                .child(title.clone()),
                        )
                        .child(body),
                )
        },
    )
    .into_any_element()
}

fn preview_body(
    backend_name: &str,
    preview: &SessionStoreMigrationPreview,
    copying: bool,
    error: Option<&str>,
    entity: WeakEntity<FarcasterApp>,
) -> gpui::Div {
    let dont_ask = entity.clone();
    let not_now = entity.clone();
    let confirm = entity;
    let copy_label = if copying {
        format!("Copying {}…", session_count(preview.copyable_sessions))
    } else {
        format!("Copy {}", session_count(preview.copyable_sessions))
    };
    let mut copy_detail = session_count(preview.copyable_sessions);
    if preview.already_present_sessions > 0 {
        copy_detail.push_str(&format!(
            " ({} already in shared store, skipped)",
            preview.already_present_sessions
        ));
    }
    let after_total = preview.target_sessions_after();

    div()
        .flex()
        .flex_col()
        .gap(theme().space.md)
        .child(
            div()
                .text_size(theme().type_scale.body)
                .text_color(theme().colors.text)
                .child(format!(
                    "Farcaster now uses {backend_name}’s shared CLI store instead of a separate Farcaster directory. Review the counts below to copy your previous sessions into the shared store. Original files will not be deleted."
                )),
        )
        .child(summary_card(vec![
            SummaryRow {
                label: "Previous Farcaster store",
                sublabel: Some(preview.source_dir.display().to_string()),
                value: session_count(preview.source_sessions),
                emphasized: false,
            },
            SummaryRow {
                label: "Shared CLI store (before)",
                sublabel: Some(preview.target_dir.display().to_string()),
                value: session_count(preview.target_sessions_before),
                emphasized: false,
            },
            SummaryRow {
                label: "Will copy",
                sublabel: None,
                value: copy_detail,
                emphasized: false,
            },
            SummaryRow {
                label: "Shared CLI store (after)",
                sublabel: None,
                value: session_count(after_total),
                emphasized: true,
            },
        ]))
        .when_some(error, |content, message| {
            content.child(feedback(
                "session-store-migration-error",
                message.to_owned(),
                FeedbackTone::Error,
            ))
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(theme().space.sm)
                .child(button(
                    "dismiss-session-store-migration",
                    "Don’t ask again",
                    ButtonTone::Quiet,
                    !copying,
                    move |window, cx| {
                        let _ = dont_ask.update(cx, |this, cx| {
                            this.dismiss_session_store_migration(window, cx)
                        });
                    },
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(theme().space.sm)
                        .child(button(
                            "cancel-session-store-migration",
                            "Not now",
                            ButtonTone::Neutral,
                            !copying,
                            move |window, cx| {
                                let _ = not_now.update(cx, |this, cx| {
                                    this.close_session_store_migration(window, cx)
                                });
                            },
                        ))
                        .child(button(
                            "confirm-session-store-migration",
                            copy_label,
                            ButtonTone::Accent,
                            !copying && preview.copyable_sessions > 0,
                            move |_, cx| {
                                let _ = confirm.update(cx, |this, cx| {
                                    this.confirm_session_store_migration(cx)
                                });
                            },
                        )),
                ),
        )
}

fn completed_body(
    backend_name: &str,
    report: &SessionStoreMigrationReport,
    entity: WeakEntity<FarcasterApp>,
) -> gpui::Div {
    let has_failures = !report.failed_sessions.is_empty();
    let retry = entity.clone();
    let done = entity;
    let (tone, banner) = if has_failures {
        (
            FeedbackTone::Warning,
            format!(
                "Copied {} into the shared {backend_name} CLI store; {} could not be copied. Previous files were kept intact.",
                session_count(report.copied_sessions),
                session_count(report.failed_sessions.len())
            ),
        )
    } else {
        (
            FeedbackTone::Info,
            format!(
                "Copied {} into the shared {backend_name} CLI store. Previous files were kept intact.",
                session_count(report.copied_sessions)
            ),
        )
    };
    let mut copied_detail = session_count(report.copied_sessions);
    if report.skipped_existing_sessions > 0 {
        copied_detail.push_str(&format!(
            " ({} already present, skipped)",
            report.skipped_existing_sessions
        ));
    }

    div()
        .flex()
        .flex_col()
        .gap(theme().space.md)
        .child(feedback("session-store-migration-result", banner, tone))
        .child(summary_card(vec![
            SummaryRow {
                label: "Previous Farcaster store",
                sublabel: Some(report.source_dir.display().to_string()),
                value: format!("{} (kept intact)", session_count(report.source_sessions)),
                emphasized: false,
            },
            SummaryRow {
                label: "Shared CLI store (before)",
                sublabel: Some(report.target_dir.display().to_string()),
                value: session_count(report.target_sessions_before),
                emphasized: false,
            },
            SummaryRow {
                label: "Copied",
                sublabel: None,
                value: copied_detail,
                emphasized: false,
            },
            SummaryRow {
                label: "Shared CLI store (after)",
                sublabel: None,
                value: session_count(report.target_sessions_after),
                emphasized: true,
            },
        ]))
        .when(has_failures, |content| {
            let hidden = report
                .failed_sessions
                .len()
                .saturating_sub(MAX_VISIBLE_FAILURES);
            content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(theme().space.xs)
                    .p(theme().space.sm)
                    .rounded(theme().radius)
                    .bg(theme().colors.surface)
                    .border(theme().border)
                    .border_color(theme().colors.border)
                    .children(
                        report
                            .failed_sessions
                            .iter()
                            .take(MAX_VISIBLE_FAILURES)
                            .map(|(id, error)| {
                                div()
                                    .text_size(theme().type_scale.caption)
                                    .text_color(theme().colors.muted)
                                    .child(format!("{id}: {error}"))
                            }),
                    )
                    .when(hidden > 0, |list| {
                        list.child(
                            div()
                                .text_size(theme().type_scale.caption)
                                .text_color(theme().colors.subtle)
                                .child(format!("…and {hidden} more")),
                        )
                    }),
            )
        })
        .child(
            div()
                .flex()
                .justify_end()
                .gap(theme().space.sm)
                .when(has_failures, |actions| {
                    actions.child(button(
                        "retry-session-store-migration",
                        "Retry failed",
                        ButtonTone::Neutral,
                        true,
                        move |_, cx| {
                            let _ = retry
                                .update(cx, |this, cx| this.confirm_session_store_migration(cx));
                        },
                    ))
                })
                .child(button(
                    "done-session-store-migration",
                    "Done",
                    ButtonTone::Accent,
                    true,
                    move |window, cx| {
                        let _ = done.update(cx, |this, cx| {
                            this.close_session_store_migration(window, cx)
                        });
                    },
                )),
        )
}

struct SummaryRow {
    label: &'static str,
    sublabel: Option<String>,
    value: String,
    emphasized: bool,
}

fn summary_card(rows: Vec<SummaryRow>) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(theme().space.sm)
        .p(theme().space.md)
        .rounded(theme().radius)
        .bg(theme().colors.surface)
        .border(theme().border)
        .border_color(theme().colors.border)
        .children(rows.into_iter().map(|row| {
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(theme().space.md)
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(theme().size(2.0))
                        .child(
                            div()
                                .text_size(theme().type_scale.body_small)
                                .font_weight(if row.emphasized {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(theme().colors.text)
                                .child(row.label),
                        )
                        .when_some(row.sublabel, |column, path| {
                            column.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(theme().type_scale.caption)
                                    .text_color(theme().colors.subtle)
                                    .child(path),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(theme().type_scale.body_small)
                        .font_weight(if row.emphasized {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if row.emphasized {
                            theme().colors.text
                        } else {
                            theme().colors.muted
                        })
                        .child(row.value),
                )
        }))
}

pub(super) fn session_count(count: usize) -> String {
    if count == 1 {
        "1 session".into()
    } else {
        format!("{count} sessions")
    }
}

#[cfg(test)]
#[path = "session_store_migration_tests.rs"]
mod tests;
