#[cfg(test)]
use super::repository_controls::selected_backend;
use super::{
    super::super::FarcasterApp,
    repository_controls::{repository_file_menu, repository_header},
    repository_presentation::{
        accessible_change_path, bounded_message, change_color, change_kind_label,
        change_status_label, display_change_path, file_path_labels, group_title, repository_row_id,
    },
};
use crate::app::ui::primitives::SelectionStyle as _;
#[cfg(test)]
use crate::repository::{BackendPreference, RepositoryKind};
use crate::{
    app::ui::primitives::{AppTooltip as _, ButtonTone, SearchField, activates_button, button},
    app::ui::theme::theme,
    repository::{WorkingCopyChange, WorkingCopySnapshot},
};
use gpui::{
    AnyElement, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Role,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};
use gpui_component::scroll::Scrollbar;

use super::{
    RepositoryView,
    change_tree::{self, TreeRow},
};
use crate::app::RunPanelView;

impl FarcasterApp {
    pub(super) fn render_repository(
        &self,
        entity: WeakEntity<Self>,
        panel: WeakEntity<RunPanelView>,
        browser: &RepositoryView<'_>,
        collapsed: bool,
    ) -> AnyElement {
        let snapshot = self.project.repository.snapshot.as_ref();
        let header = repository_header(
            self,
            snapshot,
            entity.clone(),
            panel.clone(),
            browser,
            collapsed,
        );
        if collapsed {
            return header;
        }
        let trust = entity.clone();

        div()
            .debug_selector(|| "run-panel-repository".into())
            .min_h_0()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(theme().space.sm)
            .child(
                div()
                    .debug_selector(|| "repository-header-and-filter".into())
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(theme().space.sm)
                    .child(header)
                    .when(
                        snapshot.is_some_and(|snapshot| !snapshot.changes.is_empty()),
                        |section| {
                            section.child(
                                div()
                                    .rounded(theme().size(6.))
                                    .bg(if theme().colors.canvas == theme().colors.composer {
                                        theme().colors.surface
                                    } else {
                                        theme().colors.canvas
                                    })
                                    .child(
                                        SearchField::new("repository-search", browser.search)
                                            .accessible_label("Filter changed files")
                                            .inset(theme().space.sm)
                                            .height(theme().size(32.)),
                                    ),
                            )
                        },
                    ),
            )
            .when(
                self.project.repository.loading && !self.project.repository.initialized,
                |section| {
                    section.child(
                        div()
                            .id("repository-loading")
                            .role(Role::Status)
                            .text_size(theme().type_scale.caption)
                            .text_color(theme().colors.accent)
                            .child("Reading working copy…"),
                    )
                },
            )
            .when_some(
                self.project.repository.preference_error.as_deref(),
                |section, error| {
                    section.child(repository_notice(
                        &format!("Backend choice was not saved: {}", bounded_message(error)),
                        theme().colors.warning,
                    ))
                },
            )
            .when_some(
                self.project.repository.watcher_error.as_deref(),
                |section, error| {
                    section.child(repository_error_notice(
                        "Auto-refresh unavailable. Use Refresh to try again.",
                        error,
                        theme().colors.warning,
                    ))
                },
            )
            .when_some(
                self.project.repository.sync.error.as_deref(),
                |section, error| {
                    section.child(repository_notice(
                        &format!("Repository sync failed: {}", bounded_message(error)),
                        theme().colors.error,
                    ))
                },
            )
            .when_some(
                self.project.repository.error.as_deref(),
                |section, error| {
                    let message = if self.project.repository.snapshot.is_some() {
                        "Could not refresh changes. Showing the previous result."
                    } else {
                        "Could not read this repository. Check the project folder and refresh."
                    };
                    section.child(repository_error_notice(
                        message,
                        error,
                        theme().colors.error,
                    ))
                },
            )
            .when_some(snapshot, |section, snapshot| {
                section
                    .child(self.repository_changes(
                        snapshot,
                        entity.clone(),
                        panel.clone(),
                        browser,
                    ))
                    .child(Scrollbar::vertical(browser.scroll))
            })
            .when(!self.project.repository.execution_allowed, |section| {
                section
                    .child(
                        div()
                            .id("repository-disabled")
                            .role(Role::Status)
                            .text_size(theme().type_scale.caption)
                            .text_color(theme().colors.warning)
                            .child("Repository integration is disabled for this untrusted project"),
                    )
                    .child(button(
                        "trust-repository-project",
                        "Trust project…",
                        ButtonTone::Quiet,
                        true,
                        move |window, cx| {
                            let _ = trust.update(cx, |this, cx| {
                                this.open_project_trust(window, cx);
                            });
                        },
                    ))
            })
            .when(
                self.project.repository.execution_allowed
                    && self.project.repository.snapshot.is_none()
                    && self.project.repository.error.is_none()
                    && self.project.repository.initialized,
                |section| {
                    section.child(
                        div()
                            .id("repository-not-found")
                            .role(Role::Status)
                            .text_size(theme().type_scale.caption)
                            .text_color(theme().colors.subtle)
                            .child("No repository found for this project"),
                    )
                },
            )
            .into_any_element()
    }

    fn repository_changes(
        &self,
        snapshot: &WorkingCopySnapshot,
        entity: WeakEntity<Self>,
        panel: WeakEntity<RunPanelView>,
        browser: &RepositoryView<'_>,
    ) -> AnyElement {
        let columns = crate::app::ui::primitives::DiffColumns::for_counts(
            snapshot.changes.iter().filter_map(|change| change.counts),
        );
        let (prefix, rows) = change_tree::grouped_rows(
            snapshot.changes.iter().enumerate().map(|(index, change)| {
                (
                    index,
                    change.relative_path.as_path(),
                    change.original_relative_path.as_deref(),
                    change.counts,
                )
            }),
            browser.query,
            &self.project.repository.project,
            browser.state,
        );
        let has_prefix = !prefix.as_os_str().is_empty();
        div()
            .id("repository-files")
            .debug_selector(|| "repository-files".into())
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .track_scroll(browser.scroll)
            .when(has_prefix, |list| {
                list.child(crate::app::ui::primitives::change_path_prefix(&prefix))
            })
            .children(rows.iter().enumerate().filter_map(|(position, row)| {
                match row {
                    TreeRow::Folder {
                        path,
                        label,
                        counts,
                        depth,
                        open,
                        ..
                    } => {
                        let project = self.project.repository.project.clone();
                        let path = path.clone();
                        let panel = panel.clone();
                        let accessible = format!(
                            "{} {}",
                            if *open { "Collapse" } else { "Expand" },
                            path.display()
                        );
                        Some(
                            crate::app::ui::primitives::tree_folder_row(
                                format!("repository-folder-{}", path.display()),
                                label.clone(),
                                *depth,
                                *open,
                                browser.query.trim().is_empty(),
                                move |_, cx| {
                                    let _ = panel.update(cx, |view, cx| {
                                        view.changes.toggle(&project, &path);
                                        cx.notify();
                                    });
                                },
                            )
                            .aria_label(accessible)
                            .when(position > 0 || has_prefix, |row| row.mt(theme().space.xs))
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme().colors.muted)
                            .when(!*open, |row| {
                                row.children(crate::app::ui::primitives::diff_count_columns(
                                    *counts, false, columns,
                                ))
                            })
                            .into_any_element(),
                        )
                    }
                    TreeRow::File { index, .. } => self
                        .repository_change_row(&snapshot.changes[*index], columns, entity.clone())
                        .map(|row| {
                            div()
                                .pl(crate::app::ui::grid::detail_indent())
                                .child(row)
                                .into_any_element()
                        }),
                }
            }))
            .when(
                rows.is_empty() && !browser.query.trim().is_empty(),
                |list| {
                    list.child(repository_notice(
                        "No matching files",
                        theme().colors.subtle,
                    ))
                },
            )
            .into_any_element()
    }

    fn repository_change_row(
        &self,
        change: &WorkingCopyChange,
        columns: crate::app::ui::primitives::DiffColumns,
        entity: WeakEntity<Self>,
    ) -> Option<AnyElement> {
        let focus = self
            .project
            .repository
            .row_focus
            .get(&change.target.key)?
            .clone();
        let click_entity = entity.clone();
        let click_path = change.target.absolute_path();
        let key_entity = entity.clone();
        let key_path = change.target.absolute_path();
        let row_id = repository_row_id(&change.target.key);
        let action_group: gpui::SharedString = format!("repository-actions-{row_id}").into();
        let selected = self
            .project
            .repository
            .edits
            .selection
            .paths
            .contains(&change.relative_path);
        let full_path = format!("{} · ⌥ Open diff", display_change_path(change));
        let (filename, _) = file_path_labels(&change.relative_path);
        let status = change_status_label(change).to_owned();
        let layer = group_title(change.layer);
        let state = change_kind_label(&change.kind);
        let accessible_path = accessible_change_path(change);
        let accessible = format!("Edit {layer} {state} file {accessible_path} in Neovim");
        let target = div()
            .id(("repository-change", row_id))
            .group(action_group.clone())
            .track_focus(&focus)
            .role(Role::Button)
            .aria_label(accessible)
            .app_tooltip(full_path.clone())
            .tab_index(0)
            .on_mouse_down(
                gpui::MouseButton::Left,
                crate::app::ui::primitives::preserve_pointer_focus,
            )
            .min_w_0()
            .w_full()
            .h(theme().size(24.0))
            .text_size(theme().type_scale.body_small)
            .px_0()
            .rounded(theme().radius)
            .flex()
            .items_center()
            .gap(theme().space.xs)
            .hover(|row| row.bg(theme().colors.highlight))
            .selection_style(selected)
            .focus(|row| {
                row.bg(theme().colors.highlight)
                    .shadow(crate::app::ui::primitives::focus_outline(
                        theme().colors.focus_border,
                    ))
            })
            .cursor_pointer()
            .on_click(move |event, window, cx| {
                let _ = click_entity.update(cx, |this, cx| {
                    this.open_file_editor_with_diff(
                        click_path.clone(),
                        None,
                        event.modifiers().alt,
                        window,
                        cx,
                    );
                });
            })
            .on_key_down(move |event, window, cx| {
                if activates_button(event) {
                    cx.stop_propagation();
                    let _ = key_entity.update(cx, |this, cx| {
                        this.open_file_editor(key_path.clone(), window, cx);
                    });
                }
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(theme().space.xs)
                    .child(
                        div()
                            .debug_selector(move || format!("repository-filename-{row_id}"))
                            .min_w_0()
                            .flex_1()
                            .text_size(theme().type_scale.body_small)
                            .text_color(theme().colors.text)
                            .truncate()
                            .child(filename),
                    )
                    .when(
                        change.layer == crate::repository::ChangeLayer::GitIndex,
                        |label| {
                            label.child(
                                div()
                                    .text_size(theme().type_scale.caption)
                                    .text_color(theme().colors.subtle)
                                    .child("Staged"),
                            )
                        },
                    ),
            )
            .when(
                change.kind != crate::repository::ChangeKind::Modified,
                |row| {
                    row.child(
                        div()
                            .debug_selector(move || format!("repository-status-{row_id}"))
                            .w(theme().size(14.0))
                            .text_right()
                            .flex_none()
                            .text_size(theme().type_scale.caption)
                            .text_color(change_color(&change.kind))
                            .child(status),
                    )
                },
            )
            .child(repository_file_menu(
                self,
                change,
                entity,
                selected,
                action_group,
            ))
            .child(
                div()
                    .debug_selector(move || format!("repository-counts-{row_id}"))
                    .flex_none()
                    .flex()
                    .gap(theme().space.xs)
                    .children(crate::app::ui::primitives::diff_count_columns(
                        change.counts,
                        false,
                        columns,
                    )),
            );
        Some(target.into_any_element())
    }
}

fn repository_error_notice(message: &str, detail: &str, color: gpui::Rgba) -> AnyElement {
    let detail = bounded_message(detail);
    repository_notice(message, color)
        .min_w_0()
        .app_tooltip(detail.clone())
        .into_any_element()
}

fn repository_notice(message: &str, color: gpui::Rgba) -> gpui::Stateful<gpui::Div> {
    div()
        .id(message.to_owned())
        .role(Role::Status)
        .text_size(theme().type_scale.caption)
        .text_color(color)
        .child(message.to_owned())
}

#[cfg(test)]
#[path = "repository_tests.rs"]
mod tests;
