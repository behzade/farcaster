use farcaster_pairing::sessions::{CheckoutGitStatus, ProjectGitStatus, ProjectId};
use gpui::{
    AnyElement, ClipboardItem, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, WeakEntity, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{
    Disableable as _,
    button::{Button, ButtonVariants as _},
    menu::PopupMenuItem,
};

use crate::{
    app::{
        FarcasterApp, OVERLAY_KEY_CONTEXT,
        project::{CatalogProject, ProjectMachineCheckouts},
        ui::{
            assets::AppIcon,
            primitives::{
                AppIconSize, AppTooltip as _, ButtonTone, DropdownMenu as _, FeedbackTone,
                RaisedEdge, SearchField, SelectionStyle as _, app_icon, button, feedback,
                icon_button, icon_button_with_size, modal, raised_edge_shadow, surface_radius,
            },
            theme::theme,
        },
    },
    repository::GitSync,
};

pub(in crate::app::views) fn render(
    app: &FarcasterApp,
    entity: WeakEntity<FarcasterApp>,
    cx: &gpui::App,
) -> AnyElement {
    let close = entity.clone();
    modal(
        "projects",
        "Projects",
        &app.overlays.sheet_focus,
        OVERLAY_KEY_CONTEXT,
        move |window, cx| {
            let _ = close.update(cx, |app, cx| app.close_sheet(window, cx));
        },
        |surface| {
            surface
                .debug_selector(|| "projects-panel".into())
                .w(theme().size(800.0))
                .h(theme().size(540.0))
                .max_w_full()
                .max_h_full()
                .min_h_0()
                .flex()
                .overflow_hidden()
                .child(project_list(app, entity.clone(), cx))
                .child(details(app, entity))
        },
    )
    .into_any_element()
}

fn project_list(
    app: &FarcasterApp,
    entity: WeakEntity<FarcasterApp>,
    cx: &gpui::App,
) -> AnyElement {
    let panel = &app.project.panel;
    let catalog = &app.project.catalog;
    let query = panel.search.read(cx).value().trim().to_lowercase();
    let rows = catalog
        .rows
        .iter()
        .filter(|row| row.matches(&query))
        .collect::<Vec<_>>();
    let empty = rows.is_empty() && catalog.has_local_catalog();
    let add = entity.clone();
    let add_project = move |window: &mut gpui::Window, cx: &mut gpui::App| {
        let _ = add.update(cx, |app, cx| app.choose_project_folder(None, window, cx));
    };
    div()
        .id("project-list")
        .w(gpui::relative(0.28))
        .max_w(theme().size(250.0))
        .flex_none()
        .min_h_0()
        .flex()
        .flex_col()
        .px(theme().space.md)
        .py(theme().space.md)
        .gap(theme().space.sm)
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .h(theme().size(36.0))
                .pl(theme().space.sm)
                .text_size(theme().type_scale.reading)
                .font_weight(FontWeight::SEMIBOLD)
                .child("Projects")
                .child(
                    icon_button_with_size(
                        "projects-add",
                        AppIcon::Plus,
                        "Add project",
                        AppIconSize::Control,
                        ButtonTone::Quiet,
                        add_project.clone(),
                    )
                    .debug_selector(|| "projects-add".into()),
                ),
        )
        .child(
            div()
                .flex_none()
                .rounded(theme().radius)
                .overflow_hidden()
                .bg(theme().colors.canvas)
                .debug_selector(|| "project-panel-search".into())
                .child(
                    SearchField::new("project-search", &panel.search)
                        .accessible_label("Search projects"),
                ),
        )
        .child(
            div()
                .id("project-list-scroll")
                .overflow_y_scroll()
                .flex_1()
                .min_h_0()
                .children(rows.into_iter().map(|project| {
                    let uid = project.uid;
                    let select = entity.clone();
                    Button::new(project_element_id(uid))
                        .ghost()
                        .w_full()
                        .h(theme().size(36.0))
                        .px(theme().space.sm)
                        .accessibility_label(project.name.clone())
                        .selection_style(panel.selected == Some(uid))
                        .debug_selector(move || project_element_id(uid).to_string())
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(theme().space.sm)
                                .child(app_icon(AppIcon::Folder, AppIconSize::Inline))
                                .child(div().truncate().child(project.name.clone())),
                        )
                        .on_click(move |_, window, cx| {
                            let _ = select
                                .update(cx, |app, cx| app.select_project_in_panel(uid, window, cx));
                        })
                }))
                .when(empty && !query.is_empty(), |list| {
                    list.child(muted("No matching projects").p(theme().space.sm))
                })
                .when(empty && query.is_empty(), |list| {
                    list.child(button(
                        "projects-empty-add",
                        "Add project",
                        ButtonTone::Neutral,
                        true,
                        add_project,
                    ))
                }),
        )
        .when_some(catalog.error.clone(), |list, error| {
            list.child(feedback("projects-error", error, FeedbackTone::Error))
        })
        .into_any_element()
}

fn project_element_id(uid: ProjectId) -> gpui::SharedString {
    format!("project-panel-{:032x}", u128::from_be_bytes(uid.0)).into()
}

fn details(app: &FarcasterApp, entity: WeakEntity<FarcasterApp>) -> AnyElement {
    let panel = &app.project.panel;
    let selected = panel.selected.and_then(|selected| {
        app.project
            .catalog
            .rows
            .iter()
            .find(|row| row.uid == selected)
    });
    let unavailable = app.project.catalog.unavailable_machines();
    let close = entity.clone();
    let gutter = theme().space.md + theme().space.sm;
    div()
        .debug_selector(|| "project-panel-detail".into())
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex()
        .flex_col()
        .bg(theme().colors.canvas)
        .rounded_tr(surface_radius())
        .rounded_br(surface_radius())
        .overflow_hidden()
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .gap(theme().space.md)
                .pt(theme().space.md)
                .pb(theme().space.sm)
                .pl(gutter)
                .pr(theme().space.md)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(theme().type_scale.display)
                        .font_weight(FontWeight::SEMIBOLD)
                        .when_some(selected, |title, project| title.child(project.name.clone())),
                )
                .child(icon_button(
                    "close-projects",
                    AppIcon::X,
                    "Close projects",
                    ButtonTone::Quiet,
                    move |window, cx| {
                        let _ = close.update(cx, |app, cx| app.close_sheet(window, cx));
                    },
                )),
        )
        .child(
            div()
                .id(selected.map_or_else(
                    || "project-detail-scroll".into(),
                    |project| format!("project-detail-{}", project_element_id(project.uid)),
                ))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .pl(gutter)
                .pr(theme().space.md)
                .pt(theme().space.sm)
                .pb(gutter)
                .gap(gutter)
                .when_some(selected, |detail, project| {
                    detail
                        .children(
                            project.machines.iter().map(|machine| {
                                machine_section(app, project, machine, entity.clone())
                            }),
                        )
                        .when_some(
                            panel
                                .errors
                                .get(&project.uid)
                                .or_else(|| panel.git.action_errors.get(&project.uid))
                                .cloned(),
                            |detail, error| {
                                detail.child(feedback(
                                    "project-checkout-error",
                                    error,
                                    FeedbackTone::Error,
                                ))
                            },
                        )
                })
                .when(!unavailable.is_empty(), |detail| {
                    detail.child(muted(format!("Unavailable: {}", unavailable.join(", "))))
                }),
        )
        .child(raised_edge_shadow(RaisedEdge::Left, false))
        .into_any_element()
}

fn machine_section(
    app: &FarcasterApp,
    project: &CatalogProject,
    machine: &ProjectMachineCheckouts,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    let uid = project.uid;
    let key = (uid, machine.machine);
    let git = &app.project.panel.git;
    let report = git.reports.get(&key);
    let rows = machine_rows(
        &machine.checkouts.default_path,
        &machine.checkouts.paths,
        report,
    );
    let local = machine.machine.is_none();
    let machine_id = machine
        .machine
        .map_or_else(|| "local".to_owned(), |id| id.to_string());
    let unavailable = git.unavailable.get(&key);
    div()
        .id(format!(
            "project-machine-{machine_id}-{}",
            machine.checkouts.default_path
        ))
        .flex_none()
        .flex()
        .flex_col()
        .gap(theme().space.xs)
        .child(
            muted(machine.label())
                .font_weight(FontWeight::SEMIBOLD)
                .truncate(),
        )
        .when_some(unavailable, |body, error| {
            body.child(muted(if let Some(report) = report {
                format!("Last seen {} · {error}", relative_time(report.observed_at))
            } else {
                error.clone()
            }))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme().space.xs)
                .children(rows.into_iter().map(|(path, status, worktree)| {
                    let is_default = path == machine.checkouts.default_path;
                    let action = (local && is_default)
                        .then(|| git.action(uid, path))
                        .flatten();
                    let busy = local && is_default && git.actions.contains_key(&uid);
                    let saving = app.project.catalog.saving_defaults.contains_key(&uid);
                    checkout_row(
                        uid,
                        &machine_id,
                        path,
                        status,
                        RowOptions {
                            is_default,
                            worktree,
                            can_set_default: local
                                && machine
                                    .checkouts
                                    .paths
                                    .iter()
                                    .any(|candidate| candidate == path),
                            action,
                            busy,
                            disabled: git.actions.contains_key(&uid) || saving,
                        },
                        entity.clone(),
                    )
                })),
        )
        .into_any_element()
}

fn machine_rows<'a>(
    default: &str,
    paths: &'a [String],
    report: Option<&'a ProjectGitStatus>,
) -> Vec<(&'a str, Option<&'a CheckoutGitStatus>, bool)> {
    let status =
        |path: &str| report.and_then(|report| report.checkouts.iter().find(|row| row.path == path));
    let mut ordered = paths.iter().map(String::as_str).collect::<Vec<_>>();
    if let Some(report) = report {
        ordered.extend(
            report
                .checkouts
                .iter()
                .filter(|row| row.managed_worktree)
                .map(|row| row.path.as_str()),
        );
        ordered.sort_unstable();
        ordered.dedup();
    }
    ordered.sort_by_key(|path| *path != default);
    let mut rows = Vec::new();
    for &path in &ordered {
        let git = status(path);
        if git
            .and_then(|git| git.worktree_of.as_ref())
            .is_some_and(|parent| ordered.contains(&parent.as_str()))
        {
            continue;
        }
        rows.push((
            path,
            git,
            git.is_some_and(|git| git.linked_worktree || git.managed_worktree),
        ));
        rows.extend(ordered.iter().filter_map(|&candidate| {
            let git = status(candidate)?;
            (git.worktree_of.as_deref() == Some(path)).then_some((candidate, Some(git), true))
        }));
    }
    rows
}

struct RowOptions {
    is_default: bool,
    worktree: bool,
    can_set_default: bool,
    action: Option<GitSync>,
    busy: bool,
    disabled: bool,
}

fn checkout_row(
    project: ProjectId,
    machine_id: &str,
    path: &str,
    status: Option<&CheckoutGitStatus>,
    options: RowOptions,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    let name = match status {
        Some(status) if status.unavailable.is_none() => {
            status.branch.as_deref().unwrap_or("Detached HEAD")
        }
        _ => std::path::Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or(path),
    };
    let role = if options.is_default {
        "Default checkout"
    } else if options.worktree {
        "Worktree"
    } else {
        "Checkout"
    };
    let mut status_hint = format!("{role} · {name}\n{path}");
    let mut accessible_label = format!("{role}, {name}");
    if let Some(status) = status {
        let description = status_description(status, options.action);
        status_hint.push('\n');
        status_hint.push_str(&description);
        accessible_label.push_str(". ");
        accessible_label.push_str(&description);
    }
    let rebase = (options.action == Some(GitSync::Rebase))
        .then(|| status.and_then(|status| status.comparison.as_ref()))
        .flatten()
        .map(|comparison| {
            format!(
                "Rebases {} {}",
                comparison.ahead,
                if comparison.ahead == 1 {
                    "commit"
                } else {
                    "commits"
                }
            )
        });
    let sync_label = if options.action == Some(GitSync::Push) {
        "Push"
    } else {
        "Update"
    };
    let switch = entity.clone();
    let location = path.to_owned();
    let can_set_default = options.can_set_default && !options.is_default;
    let checkout_icon = if options.worktree {
        AppIcon::GitBranch
    } else {
        AppIcon::Folder
    };
    div()
        .id(format!("checkout-{machine_id}-{path}"))
        .role(gpui::Role::Group)
        .aria_label(accessible_label)
        .flex()
        .items_center()
        .min_h(theme().size(44.0))
        .gap(theme().space.md)
        .py(theme().space.xs)
        .when(options.worktree && !options.is_default, |row| {
            row.pl(theme().space.md + theme().space.sm)
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(theme().space.sm)
                .app_tooltip(status_hint.clone())
                .child(
                    div()
                        .flex_none()
                        .text_color(if options.is_default {
                            theme().colors.accent
                        } else {
                            theme().colors.muted
                        })
                        .child(app_icon(checkout_icon, AppIconSize::Inline)),
                )
                .child(
                    div()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .truncate()
                                .font_weight(if options.is_default {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .child(name.to_owned()),
                        )
                        .when_some(rebase, |name, hint| name.child(muted(hint))),
                ),
        )
        .when_some(
            status
                .filter(|status| options.is_default && status.tracks_upstream)
                .and_then(|status| status.comparison.as_ref()),
            |row, comparison| {
                row.child(
                    muted(comparison.reference.clone())
                        .truncate()
                        .max_w(gpui::relative(0.24)),
                )
            },
        )
        .child(sync_indicator(status, status_hint))
        .child(div().w(theme().size(68.0)).flex_none().when(
            options.busy || options.action.is_some(),
            |slot| {
                slot.child(
                    Button::new(format!("sync-default-checkout-{machine_id}-{path}"))
                        .secondary()
                        .w_full()
                        .accessibility_label(format!("{sync_label} {name}"))
                        .child(if options.busy {
                            app_icon(AppIcon::SpinnerGap, AppIconSize::Inline).into_any_element()
                        } else {
                            div().child(sync_label).into_any_element()
                        })
                        .disabled(options.disabled || options.busy)
                        .on_click(move |_, window, cx| {
                            if let Some(action) = options.action {
                                let _ = entity.update(cx, |app, cx| {
                                    app.sync_project_checkout(project, action, window, cx)
                                });
                            }
                        }),
                )
            },
        ))
        .child(
            Button::new(format!("checkout-options-{machine_id}-{path}"))
                .ghost()
                .w(theme().controls.icon_button)
                .h(theme().controls.icon_button)
                .p_0()
                .accessibility_label(format!("Checkout actions for {name}"))
                .app_tooltip("Checkout actions")
                .debug_selector(|| "project-checkout-actions".into())
                .when(can_set_default, |button| {
                    button.debug_selector(|| "project-other-checkout-actions".into())
                })
                .child(app_icon(AppIcon::DotsThree, AppIconSize::Control))
                .dropdown_menu(move |mut menu, _, _| {
                    let copy = location.clone();
                    menu = menu.item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                    }));
                    if can_set_default {
                        let entity = switch.clone();
                        let path = location.clone();
                        menu = menu.item(
                            PopupMenuItem::new("Make default")
                                .disabled(options.disabled)
                                .on_click(move |_, window, cx| {
                                    let _ = entity.update(cx, |app, cx| {
                                        app.set_project_panel_default(
                                            project,
                                            path.clone(),
                                            window,
                                            cx,
                                        )
                                    });
                                }),
                        );
                    }
                    menu
                }),
        )
        .into_any_element()
}

fn sync_indicator(status: Option<&CheckoutGitStatus>, detail: String) -> gpui::Div {
    let theme = theme();
    let mut group = div()
        .flex()
        .flex_none()
        .w(theme.size(68.0))
        .justify_end()
        .items_center()
        .gap(theme.space.sm)
        .app_tooltip(detail);
    let Some(status) = status else {
        return group;
    };
    if let Some(comparison) = &status.comparison {
        if comparison.ahead > 0 {
            group = group.child(sync_count(
                AppIcon::ArrowUp,
                comparison.ahead,
                theme.colors.muted,
            ));
        }
        if comparison.behind > 0 {
            group = group.child(sync_count(
                AppIcon::ArrowDown,
                comparison.behind,
                theme.colors.accent,
            ));
        }
        if comparison.ahead == 0 && comparison.behind == 0 {
            group = group.child(
                div()
                    .text_color(theme.colors.success)
                    .child(app_icon(AppIcon::Check, AppIconSize::Inline)),
            );
        }
    } else if status.unavailable.is_none() && !status.tracks_upstream {
        group = group.child(
            div()
                .text_color(theme.colors.subtle)
                .child(app_icon(AppIcon::Minus, AppIconSize::Inline)),
        );
    }
    if status.operation_in_progress
        || status.fetch_failed
        || status.unavailable.is_some()
        || (status.tracks_upstream && status.comparison.is_none())
        || (status.dirty
            && status
                .comparison
                .as_ref()
                .is_some_and(|comparison| comparison.behind > 0))
    {
        group = group.child(
            div()
                .text_color(theme.colors.warning)
                .child(app_icon(AppIcon::WarningCircle, AppIconSize::Inline)),
        );
    }
    group
}

fn sync_count(icon: AppIcon, count: u64, color: gpui::Rgba) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(theme().space.xs)
        .text_size(theme().type_scale.caption)
        .text_color(color)
        .child(app_icon(icon, AppIconSize::Inline))
        .child(count.to_string())
}

fn status_description(status: &CheckoutGitStatus, action: Option<GitSync>) -> String {
    if let Some(error) = &status.unavailable {
        return error.clone();
    }
    let mut parts = Vec::new();
    if let Some(comparison) = &status.comparison {
        let target = if status.tracks_upstream {
            format!("{} · {}", comparison.reference, comparison.commit)
        } else {
            "Session start".into()
        };
        let counts = if comparison.ahead == 0 && comparison.behind == 0 {
            "Up to date".into()
        } else {
            format!("{} ahead · {} behind", comparison.ahead, comparison.behind)
        };
        parts.push(format!("{target}\n{counts}"));
    } else {
        parts.push(
            if status.tracks_upstream {
                "Upstream ref unavailable"
            } else {
                "No upstream"
            }
            .into(),
        );
    }
    if status.tracks_upstream {
        parts.push(status.checked_at.map_or_else(
            || "Cached refs".into(),
            |at| format!("Checked {}", relative_time(at)),
        ));
    }
    if status.fetch_failed {
        parts.push("Could not refresh the remote".into());
    }
    if status.operation_in_progress {
        parts.push("Git operation in progress".into());
    } else if status.dirty
        && status
            .comparison
            .as_ref()
            .is_some_and(|comparison| comparison.behind > 0)
    {
        parts.push("Commit or stash local changes to update".into());
    } else if action == Some(GitSync::Rebase) {
        parts.push("Update rebases local commits onto the upstream".into());
    }
    parts.join("\n")
}

fn relative_time(timestamp: u64) -> String {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
        .saturating_sub(timestamp);
    match elapsed {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", elapsed / 60),
        3600..=86399 => format!("{}h ago", elapsed / 3600),
        _ => format!("{}d ago", elapsed / 86400),
    }
}

fn muted(text: impl Into<gpui::SharedString>) -> gpui::Div {
    div()
        .text_size(theme().type_scale.caption)
        .text_color(theme().colors.muted)
        .child(text.into())
}
