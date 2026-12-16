use super::{
    super::super::FarcasterApp,
    repository_presentation::{git_identity, repository_row_id, repository_sync_metadata},
};
use crate::app::ui::primitives::DropdownMenu as _;
use crate::{
    app::{
        RunPanelView,
        ui::{
            assets::AppIcon,
            primitives::{
                AppTooltip as _, ButtonPressExt as _, ButtonTone, Dropdown, DropdownItem,
                dropdown_button, icon_button,
            },
            theme::theme,
        },
    },
    repository::{
        BackendPreference, RepositoryBackend, RepositoryEdit, RepositoryKind, RepositorySyncAction,
        SnapshotIdentity, WorkingCopyChange, WorkingCopySnapshot,
    },
};
use gpui::{
    AnyElement, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, WeakEntity,
    div, prelude::FluentBuilder as _,
};

use gpui_component::{
    Disableable as _, Sizable as _, Size,
    button::{Button, ButtonVariants as _},
    menu::PopupMenuItem,
};

pub(super) fn repository_file_menu(
    app: &FarcasterApp,
    change: &WorkingCopyChange,
    entity: WeakEntity<FarcasterApp>,
    selected: bool,
    action_group: gpui::SharedString,
) -> impl IntoElement {
    let editable = app.project.repository.execution_allowed
        && app.project.repository.sync.action.is_none()
        && app.project.repository.edits.pending.is_none()
        && change.kind != crate::repository::ChangeKind::Conflict;
    let mut items = Vec::new();
    for (label, diff) in [("Open file", false), ("View diff", true)] {
        let entity = entity.clone();
        let path = change.target.absolute_path();
        items.push(DropdownItem::new(label, move |window, cx| {
            let _ = entity.update(cx, |app, cx| {
                app.open_file_editor_with_diff(path.clone(), None, diff, window, cx);
            });
        }));
    }
    let select = entity.clone();
    let path = change.relative_path.clone();
    items.push(
        DropdownItem::new(
            if selected {
                "Deselect for commit"
            } else {
                "Select for commit"
            },
            move |_, cx| {
                if editable {
                    let _ =
                        select.update(cx, |app, cx| app.toggle_repository_file(path.clone(), cx));
                }
            },
        )
        .disabled(!editable),
    );
    let path = change.relative_path.clone();
    items.push(
        DropdownItem::new(
            if matches!(
                change.kind,
                crate::repository::ChangeKind::Added | crate::repository::ChangeKind::Untracked
            ) {
                "Delete file…"
            } else {
                "Discard file changes…"
            },
            move |window, cx| {
                if editable {
                    let _ = entity.update(cx, |app, cx| {
                        app.review_repository_edit(
                            RepositoryEdit::Discard,
                            Some(path.clone()),
                            window,
                            cx,
                        );
                    });
                }
            },
        )
        .disabled(!editable),
    );
    Dropdown::with_content(
        (
            "repository-file-actions",
            repository_row_id(&change.target.key),
        ),
        "⋯",
        div().text_color(theme().colors.muted).child("⋯"),
        items,
    )
    .tone(ButtonTone::Quiet)
    .caret(false)
    .accessibility_label(format!("Actions for {}", change.relative_path.display()))
    .auto_menu_width()
    .w(theme().size(20.0))
    .h(theme().size(22.0))
    .px(gpui::px(0.0))
    .flex_none()
    .opacity(0.0)
    .group_hover(action_group, |menu| menu.opacity(1.0))
    .focus_visible(|menu| menu.opacity(1.0))
}

pub(super) fn repository_header(
    app: &FarcasterApp,
    snapshot: Option<&WorkingCopySnapshot>,
    entity: WeakEntity<FarcasterApp>,
    panel: WeakEntity<RunPanelView>,
    browser: &super::RepositoryView<'_>,
    collapsed: bool,
) -> AnyElement {
    let refresh = entity.clone();
    let selected_count = app.project.repository.edits.selection.paths.len();
    let enabled = app.project.repository.execution_allowed;
    let syncing = app.project.repository.sync.action;
    let count = snapshot.map_or(0, |snapshot| {
        snapshot
            .changes
            .iter()
            .map(|change| &change.relative_path)
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    });
    let selecting = snapshot.is_some() && selected_count > 0;
    let selection_row = selecting && browser.compact && !collapsed;
    let error = collapsed
        && (app.project.repository.error.is_some() || app.project.repository.sync.error.is_some());
    let detail = if error {
        Some("Needs attention".to_owned())
    } else if selecting && !selection_row {
        Some(format!("{selected_count} selected"))
    } else {
        snapshot.map(|_| count.to_string())
    };
    let header =
        super::Section::Changes.heading(panel.clone(), collapsed, "Changes", detail, error);
    if collapsed {
        return header.into_any_element();
    }
    let menu = repository_actions(
        app,
        snapshot,
        entity.clone(),
        panel,
        !browser.query.trim().is_empty(),
    );
    div()
        .flex_none()
        .flex()
        .flex_col()
        .child(
            header
                .when(selecting && !selection_row, |row| {
                    row.child(selection_actions(app, entity.clone()))
                })
                .when(enabled, |row| {
                    row.child(icon_button(
                        "refresh-working-copy",
                        AppIcon::ArrowsClockwise,
                        "Refresh working copy",
                        ButtonTone::Quiet,
                        move |_, cx| {
                            let _ =
                                refresh.update(cx, |this, cx| this.request_repository_refresh(cx));
                        },
                    ))
                })
                .child(menu),
        )
        .when_some(snapshot, |section, snapshot| {
            let row = crate::app::ui::grid::row()
                .text_size(theme().type_scale.caption)
                .when(browser.compact, |row| row.min_h(theme().size(24.)));
            if selection_row {
                return section.child(
                    row.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_ellipsis()
                            .child(format!("{selected_count} selected")),
                    )
                    .child(selection_actions(app, entity)),
                );
            }
            let metadata = repository_sync_metadata(&snapshot.identity);
            let identity = repository_identity_label(snapshot);
            let detail = format!("{identity} · {metadata}");
            section.child(
                row.gap(theme().size(6.))
                    .h(theme().size(24.))
                    .child(
                        crate::app::ui::primitives::app_icon(
                            AppIcon::GitBranch,
                            crate::app::ui::primitives::AppIconSize::Inline,
                        )
                        .text_color(theme().colors.subtle),
                    )
                    .child(
                        div()
                            .id("repository-identity")
                            .min_w_0()
                            .text_ellipsis()
                            .text_color(theme().colors.muted)
                            .app_tooltip(detail)
                            .child(identity),
                    )
                    .child(div().flex_1())
                    .when(count > 0, |row| {
                        row.child(working_copy_totals(
                            app.project.repository.additions,
                            app.project.repository.deletions,
                        ))
                    }),
            )
        })
        .when_some(syncing, |section, action| {
            section.child(
                div()
                    .text_size(theme().type_scale.caption)
                    .text_color(theme().colors.accent)
                    .child(match action {
                        RepositorySyncAction::PullOrFetch => "Syncing repository…",
                        RepositorySyncAction::Push => "Pushing repository…",
                    }),
            )
        })
        .into_any_element()
}

fn selection_actions(app: &FarcasterApp, entity: WeakEntity<FarcasterApp>) -> impl IntoElement {
    let clear = entity.clone();
    let commit = entity;
    let can_edit = app.project.repository.sync.action.is_none()
        && app.project.repository.edits.pending.is_none();
    let selection_button = |id, icon, label: &'static str| {
        Button::new(id)
            .icon(icon)
            .with_size(Size::Small)
            .disabled(!can_edit)
            .accessibility_label(label)
            .app_tooltip(label)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(theme().space.xs)
        .child(
            selection_button("clear-selected-files", AppIcon::X, "Clear file selection")
                .ghost()
                .on_press(can_edit, move |_, cx| {
                    let _ = clear.update(cx, |this, cx| {
                        this.clear_repository_selection(cx);
                    });
                }),
        )
        .child(
            selection_button(
                "commit-selected-files",
                AppIcon::Check,
                "Review and commit selected files",
            )
            .primary()
            .on_press(can_edit, move |window, cx| {
                let _ = commit.update(cx, |this, cx| {
                    this.review_repository_edit(RepositoryEdit::Commit, None, window, cx);
                });
            }),
        )
}

fn repository_actions(
    app: &FarcasterApp,
    snapshot: Option<&WorkingCopySnapshot>,
    entity: WeakEntity<FarcasterApp>,
    panel: WeakEntity<RunPanelView>,
    filtering: bool,
) -> impl IntoElement {
    let project = app.project.repository.project.clone();
    let enabled = app.project.repository.execution_allowed;
    let can_sync = app.project.repository.can_sync();
    let identity = snapshot.map(|snapshot| snapshot.identity.clone());
    let kind = snapshot.map(|snapshot| snapshot.location.kind);
    let preference = app.project.repository.preference;
    dropdown_button("repository-actions", "⋯", ButtonTone::Quiet, true)
        .dropdown_caret(false)
        .size(theme().controls.icon_button)
        .px(gpui::px(0.0))
        .accessibility_label("Repository actions")
        .app_tooltip("Repository actions")
        .dropdown_menu(move |mut menu, _, _| {
            for (label, open) in [
                ("Expand all folders", true),
                ("Collapse all folders", false),
            ] {
                let panel = panel.clone();
                let project = project.clone();
                menu = menu.item(PopupMenuItem::new(label).disabled(filtering).on_click(
                    move |_, _, cx| {
                        let _ = panel.update(cx, |view, cx| {
                            view.changes.set_all(&project, open);
                            cx.notify();
                        });
                    },
                ));
            }
            menu = menu.separator();
            for action in [
                RepositorySyncAction::PullOrFetch,
                RepositorySyncAction::Push,
            ] {
                let entity = entity.clone();
                let label = match (kind, action) {
                    (Some(RepositoryKind::Jujutsu), RepositorySyncAction::PullOrFetch) => {
                        "Fetch repository"
                    }
                    (_, RepositorySyncAction::PullOrFetch) => "Pull repository",
                    (_, RepositorySyncAction::Push) => "Push repository",
                };
                let available = can_sync
                    && identity
                        .as_ref()
                        .is_some_and(|identity| action.is_available_for(identity));
                menu = menu.item(PopupMenuItem::new(label).disabled(!available).on_click(
                    move |_, _, cx| {
                        let _ =
                            entity.update(cx, |this, cx| this.request_repository_sync(action, cx));
                    },
                ));
            }
            menu = menu.separator();
            let (git, jj) = RepositoryBackend::available_backends();
            let active = selected_backend(kind, preference, git, jj);
            for (label, preference, available, kind) in [
                ("Use Git", BackendPreference::Git, git, RepositoryKind::Git),
                (
                    "Use JJ",
                    BackendPreference::Jujutsu,
                    jj,
                    RepositoryKind::Jujutsu,
                ),
            ] {
                let entity = entity.clone();
                menu = menu.item(
                    PopupMenuItem::new(label)
                        .checked(active == Some(kind))
                        .disabled(!enabled || !available)
                        .on_click(move |_, window, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                this.set_repository_backend_preference(preference, window, cx)
                            });
                        }),
                );
            }
            menu
        })
}

pub(super) fn selected_backend(
    discovered: Option<RepositoryKind>,
    preference: BackendPreference,
    git_available: bool,
    jj_available: bool,
) -> Option<RepositoryKind> {
    discovered.or(match preference {
        BackendPreference::Git if git_available => Some(RepositoryKind::Git),
        BackendPreference::Jujutsu if jj_available => Some(RepositoryKind::Jujutsu),
        BackendPreference::Auto | BackendPreference::Git | BackendPreference::Jujutsu => None,
    })
}

fn working_copy_totals(additions: Option<u64>, deletions: Option<u64>) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(theme().space.xs)
        .child(
            div()
                .text_color(theme().colors.success)
                .child(additions.map_or_else(|| "+—".to_owned(), |count| format!("+{count}"))),
        )
        .child(
            div()
                .text_color(theme().colors.error)
                .child(deletions.map_or_else(|| "-—".to_owned(), |count| format!("-{count}"))),
        )
        .into_any_element()
}

fn repository_identity_label(snapshot: &WorkingCopySnapshot) -> String {
    match &snapshot.identity {
        SnapshotIdentity::Git(identity) => git_identity(identity),
        SnapshotIdentity::Jujutsu(identity) => identity.change_id.chars().take(8).collect(),
    }
}
