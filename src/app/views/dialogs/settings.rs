use crate::app::ui::primitives::AppTooltip as _;
use crate::app::ui::primitives::SelectionStyle as _;
use gpui_component::Selectable as _;
mod appearance;
mod harness_profiles;
pub(in crate::app::views) mod harness_sign_in;
mod mobile_pairing;
mod worker_tasks;
use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};
use gpui_component::{
    Disableable as _, Sizable as _, Size,
    button::{Button, ButtonVariants as _},
};

use super::super::FarcasterApp;
use crate::{
    app::OVERLAY_KEY_CONTEXT,
    app::ui::assets::AppIcon,
    app::ui::primitives::{
        AppIconSize, ButtonPressExt as _, ButtonTone, Dropdown, DropdownItem, FeedbackTone, Input,
        app_icon, button, feedback, modal, on_press_control,
    },
    app::ui::theme::theme,
    app::workspace::{
        SettingsTab,
        editor::{editor_available, effective_editor_choice},
    },
    storage::EditorChoice,
};

pub(in crate::app::views) fn render(
    app: &FarcasterApp,
    entity: WeakEntity<FarcasterApp>,
    cx: &gpui::App,
) -> AnyElement {
    let tab = app.settings.tab;
    let terminal_sign_in = tab == SettingsTab::Accounts && app.settings.sign_in.terminal.is_some();
    let content = match tab {
        SettingsTab::General => general(app, entity.clone(), cx),
        SettingsTab::Workers => worker_tasks::render(app, entity.clone(), cx),
        SettingsTab::Appearance => appearance::render(app, entity.clone(), cx),
        SettingsTab::Connections => connections(app, entity.clone()),
        SettingsTab::Accounts => super::super::accounts::settings(app, entity.clone()),
    };
    settings_dialog(app, entity, terminal_sign_in, content)
}

fn settings_dialog(
    app: &FarcasterApp,
    entity: WeakEntity<FarcasterApp>,
    terminal_sign_in: bool,
    content: AnyElement,
) -> AnyElement {
    let dismiss = entity.clone();
    let tab = app.settings.tab;
    let scrolls_internally = terminal_sign_in;
    modal(
        "settings",
        "Settings",
        &app.overlays.sheet_focus,
        OVERLAY_KEY_CONTEXT,
        move |window, cx| {
            let _ = dismiss.update(cx, |this, cx| this.close_sheet(window, cx));
        },
        |surface| {
            let close = entity.clone();
            surface
                .debug_selector(|| "settings-surface".into())
                .w(theme().size(860.0))
                .max_w_full()
                .min_h_0()
                .flex_shrink_1()
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_wrap()
                        .gap(theme().space.sm)
                        .px(crate::app::ui::grid::form_inset())
                        .py(theme().space.md)
                        .child(
                            div()
                                .text_size(theme().type_scale.display)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("Settings"),
                        )
                        .child(
                            div()
                                .id("settings-tabs")
                                .role(gpui::Role::TabList)
                                .aria_label("Settings pages")
                                .flex()
                                .gap(theme().space.xs)
                                .children(SettingsTab::ALL.into_iter().map(|page| {
                                    let select = entity.clone();
                                    let selected = page == tab;
                                    on_press_control(
                                        settings_control(
                                            format!("settings-tab-{}", page.label()),
                                            page.label(),
                                            &app.settings.tab_focus[page as usize],
                                        )
                                        .role(gpui::Role::Tab)
                                        .debug_selector(move || {
                                            format!("settings-tab-{}", page.label())
                                        })
                                        .w_auto()
                                        .px(theme().space.sm)
                                        .aria_selected(selected)
                                        .text_color(theme().colors.muted)
                                        .selection_style(selected)
                                        .child(page.label()),
                                        move |window, cx| {
                                            let _ = select.update(cx, |this, cx| {
                                                this.workspace.voice.capturing_shortcut = false;
                                                if page != SettingsTab::Accounts {
                                                    this.close_sign_in_terminal(None, cx);
                                                } else {
                                                    this.send(
                                                        crate::runtime::RuntimeCommand::RefreshStaleAccounts,
                                                        cx,
                                                    );
                                                }
                                                this.settings.tab = page;
                                                if page == SettingsTab::Appearance {
                                                    this.prepare_font_settings(window, cx);
                                                }
                                                this.settings.tab_focus[page as usize]
                                                    .focus(window, cx);
                                                cx.notify();
                                            });
                                        },
                                    )
                                })),
                        )
                        .child(
                            settings_action(
                                "close-settings",
                                "Close settings",
                                AppIcon::X,
                                true,
                                move |window, cx| {
                                    let _ =
                                        close.update(cx, |this, cx| this.close_sheet(window, cx));
                                },
                            )
                            .debug_selector(|| "close-settings".into()),
                        ),
                )
                .child(
                    div()
                        .id(format!(
                            "settings-scroll-{}-{}-{}",
                            tab.label(),
                            app.settings.themes.editing,
                            terminal_sign_in
                        ))
                        .role(gpui::Role::Group)
                        .aria_label(format!("{} settings", tab.label()))
                        .debug_selector(|| "settings-content".into())
                        .min_h_0()
                        .h(theme().size(520.0))
                        .flex_shrink_1()
                        .when(scrolls_internally, |body| {
                            body.flex().flex_col().overflow_hidden()
                        })
                        .when(!scrolls_internally, |body| body.overflow_y_scroll())
                        .p(crate::app::ui::grid::form_inset())
                        .child(content),
                )
        },
    )
    // Let the surface shrink along the backdrop's height before laying out the body.
    .flex_col()
    .into_any_element()
}

fn settings_control(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    focus: &gpui::FocusHandle,
) -> gpui::Stateful<gpui::Div> {
    crate::app::ui::primitives::icon_control(id, label)
        .track_focus(focus)
        .rounded(theme().radius)
        .hover(|control| control.bg(theme().colors.highlight))
}

fn settings_action(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    icon: AppIcon,
    enabled: bool,
    on_press: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> Button {
    let label = label.into();
    Button::new(id)
        .accessibility_label(label.clone())
        .app_tooltip(label)
        .ghost()
        .with_size(Size::Small)
        .size(theme().controls.icon_button)
        .disabled(!enabled)
        .child(app_icon(icon, AppIconSize::Control))
        .on_press(enabled, on_press)
}

fn general(app: &FarcasterApp, entity: WeakEntity<FarcasterApp>, cx: &gpui::App) -> AnyElement {
    div()
        .debug_selector(|| "settings-general".into())
        .flex()
        .flex_col()
        .gap(theme().size(24.0))
        .child(editor_setting(app, entity.clone()))
        .when_some(app.settings.editor_error.clone(), |content, error| {
            content.child(feedback(
                "settings-editor-error",
                error,
                FeedbackTone::Error,
            ))
        })
        .child(toggle_setting(
            "session-project-groups-toggle",
            "Group sessions by project",
            "",
            app.settings.group_sessions_by_project,
            entity.clone(),
            FarcasterApp::toggle_settings_project_groups,
        ))
        .when_some(
            app.settings.session_grouping_error.clone(),
            |content, error| {
                content.child(feedback(
                    "settings-session-grouping-error",
                    error,
                    FeedbackTone::Error,
                ))
            },
        )
        .child(toggle_setting(
            "transcript-folders-toggle",
            "Expand changed folders in transcript",
            "",
            app.settings.expand_transcript_folders,
            entity.clone(),
            FarcasterApp::toggle_settings_transcript_folders,
        ))
        .when_some(app.settings.transcript_error.clone(), |content, error| {
            content.child(feedback(
                "settings-transcript-error",
                error,
                FeedbackTone::Error,
            ))
        })
        .child(voice_setting(app, entity, cx))
        .when_some(
            app.workspace.voice.settings_error.clone(),
            |content, error| {
                content.child(feedback("settings-voice-error", error, FeedbackTone::Error))
            },
        )
        .into_any_element()
}

fn voice_setting(
    app: &FarcasterApp,
    entity: WeakEntity<FarcasterApp>,
    cx: &gpui::App,
) -> AnyElement {
    let available = app.workspace.voice.available;
    let enabled = app.voice_enabled();
    let description = if !available {
        "Install and open Hex to enable voice (3.3 or later on Linux)."
    } else {
        "Hold to speak; release to send. Double-tap to lock; press again to send. Spoken replies outside chat."
    };
    let capture = entity.clone();
    let reset = entity.clone();
    let recording = app.workspace.voice.capturing_shortcut;
    div()
        .flex()
        .flex_col()
        .gap(theme().space.sm)
        .child(
            setting_row("Voice", description)
                .debug_selector(|| "settings-voice".into())
                .child(
                    Button::new("voice-toggle")
                        .w(theme().size(56.0))
                        .flex_none()
                        .debug_selector(|| "voice-toggle".into())
                        .accessibility_label("Voice")
                        .label(if enabled { "On" } else { "Off" })
                        .with_size(Size::Small)
                        .toggled(enabled)
                        .disabled(!available)
                        .secondary()
                        .selected(enabled)
                        .selection_style(enabled)
                        .on_press(available, move |_, cx| {
                            let _ = entity.update(cx, FarcasterApp::toggle_settings_voice);
                        }),
                ),
        )
        .child(
            setting_row(
                "Voice shortcut",
                if recording {
                    "Press a shortcut. Click again to cancel."
                } else {
                    ""
                },
            )
            .child(
                div()
                    .flex()
                    .gap(theme().space.sm)
                    .child(
                        Button::new("voice-shortcut")
                            .debug_selector(|| "voice-shortcut".into())
                            .accessibility_label(if recording {
                                "Voice shortcut: press a shortcut".to_owned()
                            } else {
                                format!("Voice shortcut: {}", app.voice_shortcut_label(cx))
                            })
                            .label(if recording {
                                "Press shortcut…".to_owned()
                            } else {
                                app.voice_shortcut_label(cx)
                            })
                            .with_size(Size::Small)
                            .secondary()
                            .on_press(true, move |_, cx| {
                                let _ =
                                    capture.update(cx, FarcasterApp::begin_voice_shortcut_capture);
                            }),
                    )
                    .when(app.settings.voice_shortcut.is_some(), |row| {
                        row.child(
                            Button::new("voice-shortcut-reset")
                                .debug_selector(|| "voice-shortcut-reset".into())
                                .accessibility_label("Reset voice shortcut")
                                .label("Reset")
                                .with_size(Size::Small)
                                .secondary()
                                .on_press(true, move |_, cx| {
                                    let _ = reset.update(cx, FarcasterApp::reset_voice_shortcut);
                                }),
                        )
                    }),
            ),
        )
        .into_any_element()
}

fn connections(app: &FarcasterApp, entity: WeakEntity<FarcasterApp>) -> AnyElement {
    let clear = entity.clone();
    let migrations = app.sessions.available_store_migrations.clone();
    div()
        .flex()
        .flex_col()
        .gap(theme().size(24.0))
        .when(!migrations.is_empty(), |section| {
            section.children(migrations.into_iter().map(|preview| {
                let open = entity.clone();
                let backend_name = crate::agents::backend_display_name(preview.backend);
                let title = format!("Migrate {backend_name} sessions");
                let summary = format!(
                    "{} to copy · {} currently in shared CLI store",
                    super::session_store_migration::session_count(preview.copyable_sessions),
                    preview.target_sessions_before,
                );
                let id = format!("settings-migrate-store-{}", preview.migration_id);
                div()
                    .flex()
                    .items_center()
                    .gap(theme().space.md)
                    .child(
                        div()
                            .w(gpui::relative(0.4))
                            .max_w(theme().size(320.0))
                            .flex_none()
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(theme().space.xs)
                                    .child(
                                        div()
                                            .text_size(theme().type_scale.body)
                                            .font_weight(gpui::FontWeight::MEDIUM)
                                            .text_color(theme().colors.text)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(theme().type_scale.body_small)
                                            .text_color(theme().colors.muted)
                                            .child(summary),
                                    ),
                            ),
                    )
                    .child(button(
                        id,
                        "Review & copy…",
                        ButtonTone::Neutral,
                        true,
                        move |window, cx| {
                            let preview = preview.clone();
                            let _ = open.update(cx, |this, cx| {
                                this.open_session_store_migration_from_settings(
                                    preview, window, cx,
                                )
                            });
                        },
                    ))
            }))
        })
        .child(harness_profiles::render(app, entity.clone()))
        .child(mobile_pairing::render(entity.clone()))
        .child(toggle_setting(
            "builtin-mcp-toggle",
            "Built-in MCP",
            "Disabling disconnects existing MCP clients.",
            crate::builtin_mcp::enabled(),
            entity.clone(),
            FarcasterApp::toggle_settings_builtin_mcp,
        ))
        .when_some(app.settings.mcp_error.clone(), |content, error| {
            content.child(feedback("settings-mcp-error", error, FeedbackTone::Error))
        })
        .child(
            div()
                .flex()
                .flex_col()
                .gap(theme().space.sm)
                .child(
                    setting_row("Network proxy", "Fallback when the project has no proxy.").child(
                        div()
                            .debug_selector(|| "network-proxy-control".into())
                            .w(theme().size(300.0))
                            .max_w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(theme().space.sm)
                            .child(
                                div()
                                    .debug_selector(|| "network-proxy-input".into())
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&app.settings.network_proxy_input).w_full()),
                            )
                            .child(settings_action(
                                "clear-network-proxy",
                                "Clear network proxy",
                                AppIcon::Eraser,
                                true,
                                move |window, cx| {
                                    let _ = clear.update(cx, |this, cx| {
                                        this.clear_network_proxy(window, cx)
                                    });
                                },
                            )),
                    ),
                )
                .when_some(
                    app.settings.network_proxy_error.clone(),
                    |content, error| {
                        content.child(feedback("settings-proxy-error", error, FeedbackTone::Error))
                    },
                ),
        )
        .into_any_element()
}

fn editor_setting(app: &FarcasterApp, entity: WeakEntity<FarcasterApp>) -> AnyElement {
    let choice = app.settings.editor_choice;
    let project = app.workspace_project();
    let selected = effective_editor_choice(choice, &project);
    let available: Vec<_> = EditorChoice::ALL
        .into_iter()
        .filter(|choice| *choice == EditorChoice::Custom || editor_available(*choice, &project))
        .collect();
    div()
        .flex()
        .flex_col()
        .gap(theme().space.md)
        .child(
            setting_row("Editor", "Chat code capture uses embedded Neovim.").child(
                Dropdown::new(
                    "editor-choice",
                    selected.label(),
                    available
                        .into_iter()
                        .map(|option| {
                            let entity = entity.clone();
                            DropdownItem::new(option.label(), move |_, cx| {
                                let _ =
                                    entity.update(cx, |this, cx| this.select_editor(option, cx));
                            })
                            .icon(AppIcon::for_editor(option))
                            .selected(option == selected)
                        })
                        .collect(),
                )
                .w(theme().size(180.0))
                .accessibility_label(format!("Editor: {}", selected.label()))
                .debug_selector(|| "editor-choice".into()),
            ),
        )
        .when(choice == EditorChoice::Custom, |section| {
            section.child(
                setting_row(
                    "Terminal command",
                    "Quote paths with spaces. Applies to new editor sessions.",
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(&app.settings.editor_command_input)),
                ),
            )
        })
        .into_any_element()
}

fn toggle_setting(
    id: &'static str,
    title: &'static str,
    description: &'static str,
    enabled: bool,
    entity: WeakEntity<FarcasterApp>,
    toggle: fn(&mut FarcasterApp, &mut gpui::Context<FarcasterApp>),
) -> AnyElement {
    setting_row(title, description)
        .child(
            Button::new(id)
                .accessibility_label(title)
                .w(theme().size(56.0))
                .flex_none()
                .label(if enabled { "On" } else { "Off" })
                .with_size(Size::Small)
                .toggled(enabled)
                .secondary()
                .selected(enabled)
                .selection_style(enabled)
                .on_press(true, move |_, cx| {
                    let _ = entity.update(cx, toggle);
                }),
        )
        .into_any_element()
}

fn setting_label(title: impl Into<gpui::SharedString>, description: &'static str) -> AnyElement {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(theme().space.xs)
        .child(
            div()
                .text_size(theme().type_scale.body)
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(theme().colors.text)
                .child(title.into()),
        )
        .when(!description.is_empty(), |label| {
            label.child(
                div()
                    .text_size(theme().type_scale.body_small)
                    .text_color(theme().colors.muted)
                    .child(description),
            )
        })
        .into_any_element()
}

fn setting_row(title: impl Into<gpui::SharedString>, description: &'static str) -> gpui::Div {
    div().flex().items_center().gap(theme().space.md).child(
        div()
            .w(gpui::relative(0.4))
            .max_w(theme().size(320.0))
            .flex_none()
            .child(setting_label(title, description)),
    )
}

fn transcript_font_size(size: gpui::Pixels, entity: WeakEntity<FarcasterApp>) -> AnyElement {
    use crate::app::ui::theme::TRANSCRIPT_FONT_SIZE_RANGE;

    let size = f32::from(size);
    setting_row("Transcript font size", "")
        .debug_selector(|| "settings-font-size".into())
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme().space.sm)
                .child(format!("{size} px"))
                .children(
                    [
                        (
                            "transcript-font-smaller",
                            "Decrease transcript font size",
                            AppIcon::Minus,
                            size - 1.0,
                            size > *TRANSCRIPT_FONT_SIZE_RANGE.start(),
                        ),
                        (
                            "transcript-font-larger",
                            "Increase transcript font size",
                            AppIcon::Plus,
                            size + 1.0,
                            size < *TRANSCRIPT_FONT_SIZE_RANGE.end(),
                        ),
                        (
                            "transcript-font-reset",
                            "Reset transcript font size",
                            AppIcon::ArrowCounterClockwise,
                            f32::from(theme().type_scale.reading),
                            size != f32::from(theme().type_scale.reading),
                        ),
                    ]
                    .into_iter()
                    .map(|(id, label, icon, next, enabled)| {
                        let entity = entity.clone();
                        settings_action(id, label, icon, enabled, move |_, cx| {
                            let _ = entity
                                .update(cx, |this, cx| this.set_transcript_font_size(next, cx));
                        })
                        .debug_selector(move || id.into())
                    }),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;
