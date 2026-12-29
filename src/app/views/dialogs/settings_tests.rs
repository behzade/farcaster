use super::*;
use crate::app::workspace::worker_tasks::WorkerProfileEdit;
use gpui::{Focusable as _, VisualTestContext, point, px, size};
use gpui_component::WindowExt as _;

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(bounds.center(), Default::default());
    draw(cx);
}

fn press_enter(cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    draw(cx);
}

#[gpui::test]
fn projects_panel_saves_the_chosen_projects_default_checkout(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::projects_panel_saves_the_chosen_projects_default_checkout"
        ),
        cx,
        |cx, app, _, active| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_projects(window, cx);
                    assert!(app.project.panel.selected.is_some());
                    app.close_sheet(window, cx);
                });
            });
            let root = tempfile::tempdir().unwrap();
            let root = root.path().canonicalize().unwrap();
            let other = root.join("project");
            let checkout = root.join("project-worktree");
            std::fs::create_dir(&other).unwrap();
            let git = |args: &[&str]| {
                assert!(
                    std::process::Command::new("git")
                        .arg("-C")
                        .arg(&other)
                        .args(args)
                        .status()
                        .unwrap()
                        .success()
                );
            };
            git(&["init", "-q"]);
            git(&[
                "-c",
                "user.email=test@example.org",
                "-c",
                "user.name=Test",
                "-c",
                "commit.gpgSign=false",
                "commit",
                "-qm",
                "base",
                "--allow-empty",
            ]);
            git(&["worktree", "add", "-qd", checkout.to_str().unwrap()]);
            for path in [&other, &checkout] {
                crate::app::project::trust::apply(path, crate::projects::TrustChoice::TrustProject)
                    .unwrap();
            }

            let draft = cx.update(|_, cx| app.read(cx).sessions.selected_draft.clone());
            cx.simulate_resize(size(px(960.0), px(820.0)));
            draw(cx);
            click(cx, "open-projects");
            cx.simulate_input("Manage projects");
            cx.run_until_parked();
            press_enter(cx);
            click(cx, "projects-add");
            assert!(cx.did_prompt_for_paths());
            cx.simulate_path_prompt_response(|_| Some(vec![other.clone()]));
            assert!(cx.debug_bounds("settings-tab-Projects").is_none());
            assert!(cx.debug_bounds("projects-panel").is_some());
            cx.run_until_parked();
            draw(cx);
            let checkout_button = |path: &std::path::Path| {
                let mut store = crate::app::project::locations::open_store().unwrap();
                let uid = store.project_location(path).unwrap().uid;
                Box::leak(
                    format!("project-panel-{:032x}", u128::from_be_bytes(uid)).into_boxed_str(),
                ) as &str
            };
            assert_eq!(
                cx.update(|_, cx| app.read(cx).project.catalog.rows.len()),
                2
            );
            let active_dropdown = checkout_button(active);
            let other_dropdown = checkout_button(&other);
            assert!(cx.debug_bounds(active_dropdown).is_some());
            assert!(cx.debug_bounds(other_dropdown).is_some());

            click(cx, "project-panel-search");
            cx.simulate_input("PrOjEcT");
            draw(cx);
            assert!(cx.debug_bounds(active_dropdown).is_none());
            assert!(cx.debug_bounds(other_dropdown).is_some());
            cx.update(|window, cx| {
                let search = app.read(cx).project.panel.search.clone();
                search.update(cx, |input, cx| {
                    input.set_value(other.display().to_string(), window, cx);
                });
            });
            draw(cx);
            assert!(cx.debug_bounds(active_dropdown).is_none());
            assert!(cx.debug_bounds(other_dropdown).is_some());

            click(cx, other_dropdown);
            click(cx, "project-other-checkout-actions");
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    // The checkout action must work while a catalog refresh is pending.
                    let paths = app.project_catalog_paths();
                    let waiting = cx.spawn_in(window, async |_, _| std::future::pending().await);
                    app.project.catalog.loading = Some((paths, waiting));
                });
            });
            cx.simulate_keystrokes("down down enter");
            cx.run_until_parked();
            draw(cx);
            cx.update(|window, cx| {
                let mut store = crate::app::project::locations::open_store().unwrap();
                assert_eq!(
                    store.project_location(&other).unwrap().default_path,
                    checkout
                );
                assert_eq!(
                    store.project_location(active).unwrap().default_path,
                    active.canonicalize().unwrap()
                );
                app.update(cx, |app, cx| {
                    assert_eq!(
                        app.project.path.canonicalize().unwrap(),
                        active.canonicalize().unwrap()
                    );
                    assert_eq!(app.sessions.selected_draft, draft);
                    assert_eq!(app.project.default_for(&other), checkout);
                    assert_eq!(app.project.label(&checkout), "project");
                    app.close_sheet(window, cx);
                    app.new_session(other.clone(), window, cx);
                });
            });
            cx.run_until_parked();
            cx.update(|_, cx| assert_eq!(app.read(cx).project.path, checkout));
        },
    );
}

#[gpui::test]
fn settings_body_shrinks_and_scrolls_in_short_windows(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::settings_body_shrinks_and_scrolls_in_short_windows"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| app.update(cx, |app, cx| app.open_settings(window, cx)));
            cx.simulate_resize(size(px(960.0), px(820.0)));
            draw(cx);
            assert_eq!(
                cx.debug_bounds("settings-content").unwrap().size.height,
                theme().size(520.0)
            );

            let short_height = px(360.0);
            cx.simulate_resize(size(px(960.0), short_height));
            draw(cx);
            let surface = cx.debug_bounds("settings-surface").unwrap();
            let body = cx.debug_bounds("settings-content").unwrap();
            let close = cx.debug_bounds("close-settings").unwrap();
            assert!(surface.top() >= theme().space.md);
            assert!(surface.bottom() <= short_height - theme().space.md);
            assert!(close.bottom() <= body.top());
            assert!(body.bottom() <= surface.bottom());
            assert!(body.size.height > px(0.0) && body.size.height < theme().size(520.0));
            assert!(
                cx.debug_bounds("voice-shortcut")
                    .is_none_or(|shortcut| shortcut.bottom() > body.bottom())
            );

            cx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: body.center(),
                delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-100_000.0))),
                ..Default::default()
            });
            draw(cx);
            let shortcut = cx.debug_bounds("voice-shortcut").unwrap();
            assert!(body.contains(&shortcut.origin) && shortcut.bottom() <= body.bottom());
            assert_eq!(cx.debug_bounds("close-settings"), Some(close));
        },
    );
}

#[gpui::test]
fn settings_terminal_body_fills_the_available_height(cx: &mut gpui::TestAppContext) {
    struct TerminalSettings(gpui::Entity<FarcasterApp>);

    impl gpui::Render for TerminalSettings {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            // The test window has no native host for Ghostty. Use the same
            // flex layout as the login header and terminal frame.
            let terminal = div()
                .w_full()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(theme().space.md)
                .child(div().flex_none().h(theme().controls.icon_button))
                .child(
                    div()
                        .debug_selector(|| "terminal-layout-test-frame".into())
                        .flex_1()
                        .min_h_0(),
                );
            div().size_full().child(settings_dialog(
                self.0.read(cx),
                self.0.downgrade(),
                true,
                terminal.into_any_element(),
            ))
        }
    }

    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::settings_terminal_body_fills_the_available_height"
        ),
        cx,
        |cx, app, _, _| {
            use crate::app::ui::theme::{appearance, set_active};

            let mut active = theme();
            active.layout.dialog_max_height = px(440.0);
            set_active(active, appearance(), Vec::new());
            cx.update(|window, cx| {
                app.update(cx, |app, _| app.settings.tab = SettingsTab::Accounts);
                window.replace_root(cx, |_, _| TerminalSettings(app.clone()));
            });
            for height in [px(820.0), px(360.0)] {
                cx.simulate_resize(size(px(960.0), height));
                draw(cx);
                let surface = cx.debug_bounds("settings-surface").unwrap();
                let body = cx.debug_bounds("settings-content").unwrap();
                let terminal = cx.debug_bounds("terminal-layout-test-frame").unwrap();
                let inset = crate::app::ui::grid::form_inset();
                assert_eq!(
                    surface.size.height,
                    active
                        .layout
                        .dialog_max_height
                        .min(height - active.space.md * 2.0)
                );
                assert!(terminal.size.height > px(0.0));
                assert_eq!(
                    terminal.top(),
                    body.top() + inset + theme().controls.icon_button + theme().space.md
                );
                assert_eq!(terminal.bottom(), body.bottom() - inset);
            }
        },
    );
}

#[gpui::test]
fn font_picker_updates_chat_and_preserves_a_missing_monospace_preference(
    cx: &mut gpui::TestAppContext,
) {
    use crate::app::{
        ui::theme::{MONO_FONT_FAMILY, ui_font},
        workspace::font_settings::FontSettings,
    };

    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::font_picker_updates_chat_and_preserves_a_missing_monospace_preference"
        ),
        cx,
        |cx, app, _, _| {
            let missing = "Farcaster Uninstalled Mono";
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.settings.fonts = FontSettings::new(
                        Ok(crate::storage::FontFamilies {
                            interface: None,
                            monospace: Some(missing.into()),
                        }),
                        cx,
                    );
                    app.open_settings(window, cx);
                });
            });
            draw(cx);
            click(cx, "settings-tab-Appearance");
            cx.run_until_parked();
            draw(cx);
            click(cx, "settings-interface-font");
            cx.simulate_input("System UI");
            cx.run_until_parked();
            press_enter(cx);
            let load = || {
                crate::app::persistence::open()
                    .unwrap()
                    .load_font_families()
                    .unwrap()
            };
            let saved = load();
            assert_eq!(saved.interface.as_deref(), Some(".SystemUIFont"));
            assert_eq!(saved.monospace.as_deref(), Some(missing));
            assert_eq!(ui_font().family, ".SystemUIFont");
            assert_eq!(MONO_FONT_FAMILY.family(), "Lilex");
            cx.update(|_, cx| {
                let tokens = &gpui_base::Theme::global(cx).tokens.typography;
                assert_eq!(tokens.sans, ui_font().family);
                assert_eq!(tokens.mono, MONO_FONT_FAMILY.family());
                assert_eq!(
                    app.read(cx).settings.fonts.missing(MONO_FONT_FAMILY),
                    Some(missing)
                );
            });
            click(cx, "settings-monospace-font");
            cx.simulate_input("Lilex");
            cx.run_until_parked();
            press_enter(cx);
            assert_eq!(load().monospace, None);
        },
    );
}

#[gpui::test]
fn theme_appearance_metadata_fits_minimum_width_cards(cx: &mut gpui::TestAppContext) {
    use crate::app::ui::theme::LengthKey;

    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::theme_appearance_metadata_fits_minimum_width_cards"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = SettingsTab::Appearance;
                    let mut custom = app.settings.themes.library.find("Farcaster").unwrap();
                    custom.name = "A custom theme with a long display name".into();
                    custom.set_length(LengthKey::from_name("radius").unwrap(), px(11.0));
                    app.settings.themes.library.upsert(custom).unwrap();
                })
            });
            cx.simulate_resize(size(px(560.0), px(820.0)));
            draw(cx);
            for (card, metadata, appearance) in [
                (
                    "theme-select-0",
                    "theme-metadata-0",
                    "theme-appearance-0-Dark",
                ),
                (
                    "theme-select-4",
                    "theme-metadata-4",
                    "theme-appearance-4-Light",
                ),
                (
                    "theme-select-5",
                    "theme-metadata-5",
                    "theme-appearance-5-Dark",
                ),
            ] {
                let card = cx.debug_bounds(card).unwrap();
                let metadata = cx.debug_bounds(metadata).unwrap();
                let appearance = cx.debug_bounds(appearance).expect(appearance);
                assert_eq!(card.size.width, theme().size(240.0));
                assert!(card.contains(&metadata.origin) && metadata.right() < card.right());
                assert_eq!(metadata.size.height, appearance.size.height);
                assert!(appearance.right() < metadata.right());
            }

            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    for (name, radius) in [
                        ("Farcaster", px(0.0)),
                        ("A custom theme with a long display name", px(11.0)),
                    ] {
                        app.select_theme(name, window, cx);
                        let control = settings_control(
                            "radius-test",
                            "Radius test",
                            &app.settings.theme_editor_focus,
                        )
                        .style()
                        .corner_radii
                        .clone();
                        assert_eq!(control, div().rounded(radius).style().corner_radii);
                    }
                })
            });
        },
    );
}

#[gpui::test]
fn voice_setting_requires_hex_and_remembers_the_toggle(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::voice_setting_requires_hex_and_remembers_the_toggle"
        ),
        cx,
        |cx, app, _, _| {
            // The empty composer keeps a working mic even before Hex is available.
            draw(cx);
            click(cx, "composer-mic");
            cx.run_until_parked();
            draw(cx);
            let content = cx.debug_bounds("settings-content").unwrap();
            cx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: content.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-100_000.0))),
                ..Default::default()
            });
            draw(cx);
            assert!(cx.debug_bounds("settings-voice").is_some());
            click(cx, "voice-toggle");
            cx.update(|_, cx| {
                assert!(!app.read(cx).workspace.voice.available);
                assert!(!app.read(cx).voice_enabled());
                assert!(
                    app.read(cx).settings.voice_enabled,
                    "disabled button must not change preference"
                );
                app.update(cx, |app, cx| {
                    app.workspace.voice.available = true;
                    cx.notify();
                });
            });
            draw(cx);
            cx.update(|_, cx| {
                assert!(
                    app.read(cx).voice_enabled(),
                    "default on once Hex is available"
                )
            });
            click(cx, "voice-toggle");
            cx.update(|_, cx| assert!(!app.read(cx).settings.voice_enabled));
            assert!(
                !crate::app::persistence::open()
                    .unwrap()
                    .load_voice_enabled()
                    .unwrap()
            );
            click(cx, "voice-toggle");
            cx.update(|_, cx| assert!(app.read(cx).voice_enabled()));
            assert!(
                crate::app::persistence::open()
                    .unwrap()
                    .load_voice_enabled()
                    .unwrap()
            );
        },
    );
}

#[gpui::test]
fn tabs_keep_worker_drafts_and_move_focus_to_visible_controls(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::tabs_keep_worker_drafts_and_move_focus_to_visible_controls"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| app.update(cx, |app, cx| app.open_settings(window, cx)));
            draw(cx);
            let content = cx.debug_bounds("settings-content").unwrap();
            assert!(cx.debug_bounds("settings-font-size").is_none());
            assert!(cx.debug_bounds("settings-workers").is_none());
            assert!(cx.debug_bounds("close-settings").unwrap().bottom() <= content.top());

            click(cx, "settings-tab-General");
            cx.update(|window, cx| {
                assert!(
                    app.read(cx).settings.tab_focus[0].is_focused(window),
                    "General focused after click"
                )
            });
            cx.simulate_keystrokes("tab");
            draw(cx);
            cx.update(|window, cx| {
                assert!(
                    app.read(cx).settings.tab_focus[SettingsTab::Workers as usize]
                        .is_focused(window)
                );
            });
            press_enter(cx);
            assert!(cx.debug_bounds("settings-workers").is_some());
            assert!(cx.debug_bounds("settings-general").is_none());
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.edit_worker_profile(None, window, cx);
                    let Some(WorkerProfileEdit::Name { input, .. }) =
                        &app.workspace.worker_profile_editor.edit
                    else {
                        panic!("profile draft");
                    };
                    input.update(cx, |input, cx| input.set_value("unfinished", window, cx));
                    app.workspace.worker_profile_editor.error =
                        Some("Finish the profile description".into());
                })
            });
            draw(cx);
            click(cx, "settings-tab-Connections");
            cx.update(|window, cx| {
                assert!(
                    app.read(cx).settings.tab_focus[SettingsTab::Connections as usize]
                        .is_focused(window)
                );
            });
            assert!(cx.debug_bounds("harness-profile-form").is_none());
            click(cx, "toggle-harness-profile-form");
            assert!(cx.debug_bounds("harness-profile-form").is_some());
            cx.update(|window, cx| {
                let input = app.read(cx).settings.harness_profile_name.clone();
                input.update(cx, |input, cx| {
                    input.set_value("unfinished harness", window, cx);
                    input.focus(window, cx);
                });
            });
            click(cx, "toggle-harness-profile-form");
            assert!(cx.debug_bounds("harness-profile-form").is_none());
            cx.update(|window, cx| {
                assert!(app.read(cx).settings.harness_form_focus.is_focused(window));
            });
            press_enter(cx);
            assert!(cx.debug_bounds("harness-profile-form").is_some());
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx)
                        .settings
                        .harness_profile_name
                        .read(cx)
                        .value()
                        .as_str(),
                    "unfinished harness"
                );
            });
            click(cx, "settings-tab-Workers");
            cx.update(|_, cx| {
                let editor = &app.read(cx).workspace.worker_profile_editor;
                let Some(WorkerProfileEdit::Name { input, .. }) = &editor.edit else {
                    panic!("draft retained")
                };
                assert_eq!(input.read(cx).value().as_str(), "unfinished");
                assert_eq!(
                    editor.error.as_deref(),
                    Some("Finish the profile description")
                );
            });
            cx.simulate_keystrokes("escape");
            draw(cx);
            cx.update(|_, cx| assert!(!app.read(cx).overlays.view.settings));
        },
    );
}

#[gpui::test]
fn appearance_groups_transcript_size_with_the_font_pickers(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::appearance_groups_transcript_size_with_the_font_pickers"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| app.update(cx, |app, cx| app.open_settings(window, cx)));
            draw(cx);
            click(cx, "settings-tab-Appearance");
            let size = cx.debug_bounds("settings-font-size").unwrap();
            assert!(cx.debug_bounds("settings-monospace-font").unwrap().bottom() <= size.top());
            assert!(size.bottom() <= cx.debug_bounds("settings-content").unwrap().bottom());

            let font_size = |cx: &mut VisualTestContext| {
                cx.update(|_, cx| app.read(cx).views.transcript.read(cx).font_size)
            };
            let original = font_size(cx);
            click(cx, "transcript-font-larger");
            assert_eq!(font_size(cx), original + px(1.));
            click(cx, "transcript-font-reset");
            assert_eq!(font_size(cx), original);
        },
    );
}

#[gpui::test]
fn theme_editor_replaces_browsing_and_returns_focus_without_losing_invalid_input(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::theme_editor_replaces_browsing_and_returns_focus_without_losing_invalid_input"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = SettingsTab::Appearance;
                    app.create_theme_from("Farcaster", window, cx);
                })
            });
            draw(cx);
            assert!(cx.debug_bounds("settings-theme-editor").is_some());
            assert!(cx.debug_bounds("settings-theme-list").is_none());
            let input = cx.update(|_, cx| app.read(cx).settings.themes.tokens[0].1.clone());
            cx.update(|window, cx| {
                input.update(cx, |input, cx| {
                    input.set_value("invalid hex", window, cx);
                    cx.emit(gpui_component::input::InputEvent::Change);
                })
            });
            draw(cx);
            click(cx, "settings-tab-General");
            click(cx, "settings-tab-Appearance");
            cx.update(|_, cx| {
                assert_eq!(input.read(cx).value().as_str(), "invalid hex");
            });
            assert!(cx.debug_bounds("settings-theme-list").is_none());
            click(cx, "theme-editor-toggle");
            assert!(cx.debug_bounds("settings-theme-list").is_some());
            assert!(cx.debug_bounds("settings-theme-editor").is_none());
            cx.update(|window, cx| {
                assert!(app.read(cx).settings.theme_editor_focus.is_focused(window))
            });
            press_enter(cx);
            assert!(cx.debug_bounds("settings-theme-editor").is_some());
            cx.update(|_, cx| assert_eq!(input.read(cx).value().as_str(), "invalid hex"));
        },
    );
}

#[gpui::test]
fn theme_rows_activate_from_empty_space_and_keyboard(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::theme_rows_activate_from_empty_space_and_keyboard"
        ),
        cx,
        |cx, app, _, _| {
            let expected = cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = SettingsTab::Appearance;
                    let themes = app.settings.themes.library.display_order();
                    [themes[1].name.clone(), themes[2].name.clone()]
                })
            });
            draw(cx);
            let row = cx.debug_bounds("theme-select-1").unwrap();
            cx.simulate_click(
                gpui::point(row.right() - gpui::px(10.0), row.center().y),
                Default::default(),
            );
            draw(cx);
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx).settings.themes.library.selected_name(),
                    expected[0]
                )
            });
            cx.simulate_keystrokes("tab");
            press_enter(cx);
            cx.update(|_, cx| {
                assert_eq!(
                    app.read(cx).settings.themes.library.selected_name(),
                    expected[1]
                )
            });
        },
    );
}

#[gpui::test]
fn worker_model_fields_use_rows_and_fit_the_settings_viewport(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::worker_model_fields_use_rows_and_fit_the_settings_viewport"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = SettingsTab::Workers;
                    app.workspace.worker_profile_editor.profiles[0].models.push(
                        crate::agents::WorkerExecution {
                            harness: crate::agents::Backend::Pi,
                            provider: "provider-with-a-long-name".into(),
                            model: "Long model name with context length and version information"
                                .into(),
                            effort: Some("medium".into()),
                            service_tier: Some("standard".into()),
                        },
                    );
                })
            });
            for (width, height) in [(1240.0, 820.0), (960.0, 700.0)] {
                cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(height)));
                draw(cx);
                let [harness, provider, model, effort, tier] = [
                    "worker-harness",
                    "worker-provider",
                    "worker-model",
                    "worker-effort",
                    "worker-service-tier",
                ]
                .map(|selector| cx.debug_bounds(selector).expect(selector));
                assert_eq!(harness.top(), provider.top());
                assert!(harness.right() <= provider.left());
                assert!(harness.bottom() <= model.top());
                assert!(model.bottom() <= effort.top());
                assert_eq!(effort.top(), tier.top());
                assert!(effort.right() <= tier.left());
                assert_eq!(model.left(), harness.left());
                assert_eq!(model.right(), provider.right());
                let card = cx.debug_bounds("worker-model-card").unwrap();
                let content = cx.debug_bounds("settings-content").unwrap();
                assert!(card.right() <= content.right());
                assert!(card.bottom() <= content.bottom());
            }
        },
    );
}

#[gpui::test]
fn voice_shortcut_records_cancels_rejects_conflicts_and_resets(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::voice_shortcut_records_cancels_rejects_conflicts_and_resets"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| app.update(cx, |app, cx| app.open_settings(window, cx)));
            cx.run_until_parked();
            draw(cx);
            let content = cx.debug_bounds("settings-content").unwrap();
            cx.simulate_event(gpui::ScrollEvent {
                source: gpui::ScrollSource::Pointer,
                position: content.center(),
                delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.0), gpui::px(-100_000.0))),
                ..Default::default()
            });
            draw(cx);
            let press = |cx: &mut VisualTestContext, key: &str| {
                let keystroke = cx.update(|_, cx| {
                    gpui::Keystroke::parse_with_os(key, cx.platform_info().os).unwrap()
                });
                cx.simulate_keystrokes(key);
                cx.simulate_event(gpui::KeyUpEvent { keystroke });
                draw(cx);
            };
            click(cx, "voice-shortcut");
            press(cx, "ctrl-g");
            cx.update(|_, cx| {
                assert!(app.read(cx).workspace.voice.capturing_shortcut);
                assert!(app.read(cx).workspace.voice.settings_error.is_some());
                assert!(app.read(cx).settings.voice_shortcut.is_none());
                assert!(app.read(cx).navigation.chat.activation.hint().is_none());
            });
            press(cx, &crate::app::ui::keybindings::application_key("n"));
            cx.update(|_, cx| {
                assert!(app.read(cx).workspace.voice.capturing_shortcut);
                assert!(
                    app.read(cx)
                        .workspace
                        .voice
                        .settings_error
                        .as_ref()
                        .unwrap()
                        .contains("Already used")
                );
            });
            press(cx, "escape");
            cx.update(|_, cx| {
                assert!(!app.read(cx).workspace.voice.capturing_shortcut);
                assert!(app.read(cx).overlays.view.settings);
            });
            click(cx, "voice-shortcut");
            press(cx, "ctrl-alt-v");
            cx.update(|_, cx| {
                assert!(!app.read(cx).workspace.voice.capturing_shortcut);
                assert_eq!(
                    app.read(cx).settings.voice_shortcut.as_deref(),
                    Some("ctrl-alt-v")
                );
            });
            assert_eq!(
                crate::app::persistence::open()
                    .unwrap()
                    .load_voice_shortcut()
                    .unwrap()
                    .as_deref(),
                Some("ctrl-alt-v")
            );
            click(cx, "voice-shortcut-reset");
            cx.update(|_, cx| assert!(app.read(cx).settings.voice_shortcut.is_none()));
            assert!(
                crate::app::persistence::open()
                    .unwrap()
                    .load_voice_shortcut()
                    .unwrap()
                    .is_none()
            );
        },
    );
}

#[gpui::test]
fn pairing_fields_fit_with_their_actions_in_connection_settings(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::pairing_fields_fit_with_their_actions_in_connection_settings"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = SettingsTab::Connections;
                })
            });
            for width in [960.0, 560.0] {
                cx.simulate_resize(size(px(width), px(820.0)));
                draw(cx);
                let panel = cx.debug_bounds("settings-mobile-pairing").unwrap();
                for (field, actions) in [
                    ("machine-name-field", &["save-machine-name"][..]),
                    ("relay-url-field", &["save-relay-url", "setup-relay"][..]),
                ] {
                    let input = cx.debug_bounds(field).expect(field);
                    assert!(
                        input.size.width >= theme().size(200.0),
                        "{field}: {input:?}"
                    );
                    assert!(input.right() <= panel.right());
                    for action in actions {
                        let button = cx.debug_bounds(action).expect(action);
                        assert!(button.right() <= panel.right());
                        assert!(input.right() <= button.left() || input.bottom() <= button.top());
                        if width == 960.0 {
                            assert!(button.top() < input.bottom());
                        }
                    }
                }
            }
        },
    );
}

#[gpui::test]
fn proxy_can_be_cleared_and_typed_repeatedly(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::proxy_can_be_cleared_and_typed_repeatedly"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = SettingsTab::Connections;
                })
            });
            draw(cx);
            for _ in 0..4 {
                let input = cx.update(|_, cx| app.read(cx).settings.network_proxy_input.clone());
                cx.update(|window, cx| {
                    app.update(cx, |app, cx| app.clear_network_proxy(window, cx))
                });
                draw(cx);
                cx.update(|window, cx| {
                    assert!(input.read(cx).focus_handle(cx).is_focused(window));
                    assert!(input.read(cx).value().is_empty());
                });
                let control = cx.debug_bounds("network-proxy-control").unwrap();
                assert!(control.size.width >= gpui::px(200.0));
                cx.simulate_input("http://127.0.0.1:7890");
                cx.update(|_, cx| {
                    assert_eq!(input.read(cx).value().to_string(), "http://127.0.0.1:7890")
                });
            }
        },
    );
}

#[gpui::test]
fn proxy_field_click_focuses_text_without_clear(cx: &mut gpui::TestAppContext) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::proxy_field_click_focuses_text_without_clear"
        ),
        cx,
        |cx, app, _, _| {
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = SettingsTab::Connections;
                })
            });
            draw(cx);
            cx.update(|window, cx| {
                window.replace_root(cx, |window, cx| {
                    gpui_component::Root::new(app.clone(), window, cx)
                });
                window.activate_window();
            });
            cx.run_until_parked();
            draw(cx);
            cx.update(|window, _| assert!(window.is_window_active()));
            let input = cx.update(|_, cx| app.read(cx).settings.network_proxy_input.clone());
            for initial in ["", "http://127.0.0.1:7890"] {
                click(cx, "settings-tab-General");
                click(cx, "settings-tab-Connections");
                let viewport = cx.debug_bounds("settings-content").unwrap();
                cx.simulate_event(gpui::ScrollEvent {
                    source: gpui::ScrollSource::Pointer,
                    position: viewport.center(),
                    delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-100_000.))),
                    ..Default::default()
                });
                draw(cx);
                for edge in [0, 1, 2] {
                    cx.update(|window, cx| {
                        input.update(cx, |input, cx| input.set_value(initial, window, cx));
                        let focus = app.read(cx).settings.tab_focus
                            [SettingsTab::Connections as usize]
                            .clone();
                        focus.focus(window, cx);
                    });
                    draw(cx);
                    let bounds = cx.debug_bounds("network-proxy-input").unwrap();
                    assert!(
                        viewport.contains(&bounds.origin) && bounds.bottom() <= viewport.bottom(),
                        "proxy field must be visible after scrolling: {bounds:?} in {viewport:?}"
                    );
                    let click = match edge {
                        0 => bounds.center(),
                        1 => gpui::point(bounds.left() + gpui::px(2.), bounds.center().y),
                        _ => gpui::point(bounds.right() - gpui::px(2.), bounds.center().y),
                    };
                    cx.simulate_event(gpui::MouseDownEvent {
                        position: click,
                        button: gpui::MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    });
                    draw(cx);
                    cx.simulate_event(gpui::MouseUpEvent {
                        position: click,
                        button: gpui::MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    });
                    draw(cx);
                    cx.update(|window, cx| {
                        assert!(
                            input.read(cx).focus_handle(cx).is_focused(window),
                            "value={initial:?}, edge={edge}"
                        );
                        assert_eq!(
                            window.focused_input(cx),
                            Some(gpui_component::input::AnyInputState::Input(input.clone())),
                            "the clicked field must own native text input"
                        );
                    });
                    cx.simulate_input("x");
                    cx.update(|_, cx| assert!(input.read(cx).value().contains('x')));
                }
            }
        },
    );
}
