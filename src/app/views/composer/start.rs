use crate::agents::{Backend, HarnessProfile};
use gpui::{InteractiveElement as _, IntoElement, Styled as _, WeakEntity};

use crate::app::{
    FarcasterApp,
    ui::{
        assets::AppIcon,
        primitives::{ButtonTone, Dropdown, DropdownItem},
        theme::theme,
    },
};

pub(super) fn harness_selector(
    harness: Option<Backend>,
    selected_profile_id: Option<String>,
    profiles: Vec<HarnessProfile>,
    entity: WeakEntity<FarcasterApp>,
) -> impl IntoElement {
    let backends = crate::agents::backend_statuses();
    let label = profiles
        .iter()
        .find(|profile| Some(profile.id.as_str()) == selected_profile_id.as_deref())
        .map(|profile| profile.name.clone())
        .or_else(|| {
            backends
                .iter()
                .find(|backend| Some(backend.id) == harness)
                .map(|backend| {
                    if backend.sign_in_required {
                        format!("{} (sign in required)", backend.name)
                    } else if backend.available {
                        backend.name.clone()
                    } else {
                        format!("{} (not installed)", backend.name)
                    }
                })
        })
        .unwrap_or_else(|| {
            if harness.is_none() {
                "Choose a backend".to_owned()
            } else {
                "Unavailable backend".to_owned()
            }
        });
    let mut items = Vec::new();
    for backend in &backends {
        let target = backend.id;
        let entity = entity.clone();
        let label = if backend.sign_in_required {
            format!("{} — Sign in in Settings → Connections", backend.name)
        } else if backend.available {
            backend.name.clone()
        } else {
            format!(
                "{} — not installed (expected: {})",
                backend.name,
                backend.program.display()
            )
        };
        items.push(
            DropdownItem::new(label, move |window, cx| {
                let _ = entity.update(cx, |this, cx| this.change_draft_harness(target, window, cx));
            })
            .icon(AppIcon::for_harness(target))
            .selected(Some(target) == harness && selected_profile_id.is_none())
            .disabled(!backend.available),
        );
    }
    for profile in &profiles {
        let target = profile.backend;
        let profile_id = profile.id.clone();
        let entity = entity.clone();
        let sign_in_required = FarcasterApp::harness_sign_in_required(target, Some(&profile.id));
        let available = profile.is_selectable() && !sign_in_required;
        let label = if sign_in_required {
            format!("{} — Sign in in Settings → Connections", profile.name)
        } else if available {
            profile.name.clone()
        } else {
            format!(
                "{} — not installed: {}",
                profile.name,
                profile.executable.display()
            )
        };
        items.push(
            DropdownItem::new(label, move |window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.change_draft_harness_profile(target, profile_id.clone(), window, cx)
                });
            })
            .icon(AppIcon::for_harness(target))
            .selected(Some(profile.id.as_str()) == selected_profile_id.as_deref())
            .disabled(!available),
        );
    }
    Dropdown::new("draft-harness", label, items)
        .tone(ButtonTone::Quiet)
        .px(theme().space.xs)
        .anchor(gpui::Anchor::BottomLeft)
        .auto_menu_width()
        .text_color(theme().colors.text)
}

pub(super) fn directory_selector(
    project: &std::path::Path,
    location: &crate::storage::ProjectLocation,
    directories: &[std::path::PathBuf],
    entity: WeakEntity<FarcasterApp>,
) -> impl IntoElement {
    let manual = !location.is_default;
    let mut items = Vec::new();
    for (enabled, label) in [(false, "Open in default"), (true, "Open in new directory")]
        .into_iter()
        .filter(|(enabled, _)| !enabled || location.supports_worktrees)
    {
        let entity = entity.clone();
        let default_path = location.default_path.clone();
        let uid = location.uid;
        items.push(
            DropdownItem::new(label, move |window, cx| {
                let _ = entity.update(cx, |app, cx| {
                    app.save_project_directory_mode(uid, default_path.clone(), enabled, window, cx);
                });
            })
            .selected(!manual && enabled == location.new_directory),
        );
    }
    for path in directories.iter().filter(|p| **p != location.default_path) {
        let path = path.clone();
        let entity = entity.clone();
        let selected = path == project;
        items.push(
            DropdownItem::new(path.display().to_string(), move |window, cx| {
                let _ = entity.update(cx, |app, cx| {
                    app.change_draft_project(path.clone(), window, cx)
                });
            })
            .selected(selected),
        );
    }
    let label = if manual {
        project
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    } else if location.new_directory {
        "New directory".into()
    } else {
        "Default directory".into()
    };
    Dropdown::new("draft-directory", label, items)
        .debug_selector(|| "draft-directory".into())
        .tone(ButtonTone::Quiet)
        .anchor(gpui::Anchor::BottomLeft)
        .auto_menu_width()
}
