use super::*;
use crate::app::{
    ui::theme::{
        Appearance, FontRole, LengthKey, MONO_FONT_FAMILY, SyntaxKey, ThemeDefinition, ThemeToken,
        length_label, token_label,
    },
    workspace::{
        font_settings::{FontOption, FontSettings},
        theme_settings::ThemeSettings,
    },
};
use gpui::SharedString;
use gpui_component::select::{Select, SelectItem};

impl SelectItem for FontOption {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &SharedString {
        &self.family
    }

    fn display_title(&self) -> Option<AnyElement> {
        Some(self.preview().into_any_element())
    }

    fn render(&self, _: &mut gpui::Window, _: &mut gpui::App) -> impl gpui::IntoElement {
        self.preview()
    }
}

impl FontOption {
    fn preview(&self) -> gpui::Div {
        div()
            .min_w_0()
            .truncate()
            .font_family(self.family.clone())
            .child(self.title())
    }
}

fn font_row(fonts: &FontSettings, role: FontRole) -> Option<AnyElement> {
    let state = fonts.picker(role)?;
    let (id, label, description) = match role {
        FontRole::Interface => (
            "settings-interface-font",
            "Interface font",
            "Chat and controls",
        ),
        FontRole::Monospace => (
            "settings-monospace-font",
            "Monospace font",
            "Code blocks, commands and paths",
        ),
    };
    let control = div().debug_selector(move || id.into()).child(
        Select::new(state)
            .id(id)
            .accessibility_label(label)
            .search_placeholder("Search fonts")
            .menu_max_h(theme().size(260.))
            .with_size(Size::Small)
            .disabled(fonts.loading.is_some())
            .w_full(),
    );
    let field = div()
        .min_w_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(theme().space.xs)
        .child(control);
    Some(
        setting_row(label, description)
            .child(field.when_some(fonts.missing(role), |field, name| {
                field.child(
                    div()
                        .text_size(theme().type_scale.caption)
                        .text_color(theme().colors.warning)
                        .child(format!(
                            "{name} is unavailable. Using {}.",
                            role.default_family()
                        )),
                )
            }))
            .into_any_element(),
    )
}

pub(super) fn render(
    app: &FarcasterApp,
    entity: WeakEntity<FarcasterApp>,
    cx: &gpui::App,
) -> AnyElement {
    let themes = &app.settings.themes;
    let selected = themes.library.selected_name();
    let editable = themes.editable();
    let editing = themes.editing && themes.draft.is_some();
    let toggle = entity.clone();
    div()
        .flex()
        .flex_col()
        .gap(theme().space.md)
        .when(!editing, |section| {
            let fonts = &app.settings.fonts;
            section
                .children(
                    FontRole::ALL
                        .into_iter()
                        .filter_map(|role| font_row(fonts, role)),
                )
                .child(transcript_font_size(
                    app.views.transcript.read(cx).font_size,
                    entity.clone(),
                ))
                .when_some(fonts.error.clone(), |section, error| {
                    section.child(feedback("settings-font-error", error, FeedbackTone::Error))
                })
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(theme().space.sm)
                .child(
                    div()
                        .text_size(theme().type_scale.reading)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(if editing {
                            format!("Editing {selected}")
                        } else {
                            "Themes".into()
                        }),
                )
                .when(themes.draft.is_some() && editable, |header| {
                    header.child(
                        settings_control(
                            "theme-editor-toggle",
                            if editing {
                                "Back to themes"
                            } else {
                                "Edit theme"
                            },
                            &app.settings.theme_editor_focus,
                        )
                        .debug_selector(|| "theme-editor-toggle".into())
                        .child(app_icon(
                            if editing {
                                AppIcon::ArrowLeft
                            } else {
                                AppIcon::PencilSimple
                            },
                            AppIconSize::Control,
                        ))
                        .on_click(move |_, window, cx| {
                            let _ = toggle.update(cx, |this, cx| {
                                this.settings.themes.editing = !editing;
                                this.settings.theme_editor_focus.focus(window, cx);
                                cx.notify();
                            });
                        }),
                    )
                }),
        )
        .when_some(themes.error.clone(), |section, error| {
            section.child(feedback("settings-theme-error", error, FeedbackTone::Error))
        })
        .when_some(themes.status.clone(), |section, status| {
            section.child(feedback(
                "settings-theme-status",
                status,
                FeedbackTone::Info,
            ))
        })
        .map(|section| {
            if editing {
                section.children(theme_editor(themes, editable, entity))
            } else {
                section
                    .child(theme_actions(themes, editable, entity.clone()))
                    .child(theme_list(themes, entity))
            }
        })
        .into_any_element()
}

fn theme_list(themes: &ThemeSettings, entity: WeakEntity<FarcasterApp>) -> AnyElement {
    let selected = themes.library.selected_name();
    let editable = themes.editable();
    let mut list = div()
        .debug_selector(|| "settings-theme-list".into())
        .flex()
        .flex_wrap()
        .gap(theme().space.sm);
    for (index, definition) in themes.library.display_order().into_iter().enumerate() {
        let active = definition.name == selected;
        let custom = themes.library.is_user_theme(&definition.name);
        let appearance = appearance_label(definition.appearance);
        let select = entity.clone();
        let select_name = definition.name.clone();
        list = list.child(
            div()
                .id(("theme-select", index))
                .debug_selector(move || format!("theme-select-{index}"))
                .w(gpui::relative(0.48))
                .min_w(theme().size(240.0))
                .flex_none()
                .px(theme().space.sm)
                .py(theme().space.sm)
                .rounded(theme().radius)
                .bg(theme().colors.surface)
                .selection_style(active)
                .when(editable, |row| {
                    row.role(gpui::Role::Button)
                        .aria_label(definition.name.clone())
                        .aria_description(appearance)
                        .aria_toggled(if active {
                            gpui::Toggled::True
                        } else {
                            gpui::Toggled::False
                        })
                        .tab_index(0)
                        .cursor_pointer()
                        .when(!active, |row| {
                            row.hover(|row| row.bg(theme().colors.highlight))
                        })
                        .focus_visible(|row| {
                            row.shadow(crate::app::ui::primitives::focus_outline(
                                theme().colors.focus_border,
                            ))
                        })
                        .on_click(move |_, window, cx| {
                            if !active {
                                let _ = select.update(cx, |this, cx| {
                                    this.select_theme(&select_name, window, cx)
                                });
                            }
                        })
                })
                .flex()
                .flex_col()
                .items_start()
                .gap(theme().space.sm)
                .child(
                    div()
                        .min_w_0()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(theme().space.sm)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .text_size(theme().type_scale.body)
                                .text_color(theme().colors.text)
                                .child(definition.name.clone()),
                        )
                        .child(
                            div()
                                .debug_selector(move || format!("theme-metadata-{index}"))
                                .flex_none()
                                .flex()
                                .items_center()
                                .gap(theme().space.xs)
                                .text_size(theme().type_scale.caption)
                                .whitespace_nowrap()
                                .text_color(theme().colors.muted)
                                .child(
                                    div()
                                        .debug_selector(move || {
                                            format!("theme-appearance-{index}-{appearance}")
                                        })
                                        .child(format!("{appearance} ·")),
                                )
                                .child(
                                    div()
                                        .when(active, |badge| {
                                            badge
                                                .font_weight(gpui::FontWeight::MEDIUM)
                                                .text_color(theme().colors.accent)
                                        })
                                        .child(if active {
                                            "Active"
                                        } else if custom {
                                            "Your theme"
                                        } else {
                                            "Built in"
                                        }),
                                ),
                        ),
                )
                .child(theme_preview(index, definition)),
        );
    }
    list.into_any_element()
}

fn theme_preview(index: usize, definition: &ThemeDefinition) -> gpui::Div {
    let colors = definition.colors;
    div()
        .debug_selector(move || format!("theme-preview-{index}"))
        .font_weight(gpui::FontWeight::NORMAL)
        .w_full()
        .max_w_full()
        .flex()
        .flex_col()
        .flex_none()
        .gap(theme().space.xs)
        .p(theme().space.sm)
        .rounded(theme().radius)
        .border_1()
        .border_color(colors.border)
        .bg(colors.canvas)
        .text_size(theme().type_scale.caption)
        .text_color(colors.text)
        .child(
            div()
                .flex()
                .items_center()
                .gap(theme().space.sm)
                .px(theme().space.sm)
                .py(theme().space.xs)
                .rounded(theme().radius)
                .bg(colors.panel)
                .child(
                    div().flex().font_family(MONO_FONT_FAMILY).children(
                        [
                            ("let ", SyntaxKey::keyword),
                            ("ready", SyntaxKey::primary),
                            (" = ", SyntaxKey::operator),
                            ("true", SyntaxKey::boolean),
                            (";", SyntaxKey::punctuation),
                        ]
                        .into_iter()
                        .map(|(text, token)| {
                            div()
                                .text_color(definition.color(ThemeToken::Syntax(token)))
                                .child(text)
                        }),
                    ),
                )
                .child(div().ml_auto().text_color(colors.link).child("Changes")),
        )
        .child(
            div()
                .flex()
                .gap(theme().space.sm)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .px(theme().space.sm)
                        .py(theme().space.xs)
                        .rounded(theme().radius)
                        .border_1()
                        .border_color(colors.focus_border)
                        .bg(colors.canvas)
                        .text_color(colors.muted)
                        .child("Search…"),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .px(theme().space.sm)
                        .py(theme().space.xs)
                        .rounded(theme().radius)
                        .border_1()
                        .border_color(colors.indicator)
                        .shadow(crate::app::ui::primitives::focus_outline(colors.indicator))
                        .bg(colors.canvas)
                        .child(div().bg(colors.selection_background()).child("Selected"))
                        .child(
                            div()
                                .w(gpui::px(1.0))
                                .h(theme().type_scale.caption)
                                .bg(colors.text),
                        ),
                ),
        )
}

fn theme_actions(
    themes: &ThemeSettings,
    editable: bool,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    let export = entity.clone();
    let import = entity.clone();
    let duplicate = entity.clone();
    let duplicate_name = themes.library.selected_name().to_owned();
    let delete = entity;
    div()
        .flex()
        .items_center()
        .gap(theme().space.sm)
        .flex_wrap()
        .child(button(
            "theme-export",
            "Export",
            ButtonTone::Neutral,
            editable,
            move |window, cx| {
                let _ = export.update(cx, |this, cx| this.export_theme(window, cx));
            },
        ))
        .child(button(
            "theme-import",
            "Import",
            ButtonTone::Neutral,
            editable,
            move |window, cx| {
                let _ = import.update(cx, |this, cx| this.import_theme(window, cx));
            },
        ))
        .child(button(
            "theme-duplicate",
            "Duplicate to edit",
            ButtonTone::Neutral,
            editable,
            move |window, cx| {
                let _ = duplicate.update(cx, |this, cx| {
                    this.create_theme_from(&duplicate_name, window, cx)
                });
            },
        ))
        .when(themes.draft.is_some(), |actions| {
            actions.child(
                button(
                    "theme-delete",
                    "Delete theme",
                    ButtonTone::Neutral,
                    editable,
                    move |window, cx| {
                        let _ = delete.update(cx, |this, cx| this.delete_theme(window, cx));
                    },
                )
                .text_color(theme().colors.danger),
            )
        })
        .into_any_element()
}

fn theme_editor(
    themes: &ThemeSettings,
    editable: bool,
    entity: WeakEntity<FarcasterApp>,
) -> Option<AnyElement> {
    let draft = themes.draft.as_ref()?;
    let mut editor = div()
        .debug_selector(|| "settings-theme-editor".into())
        .flex()
        .flex_col()
        .gap(theme().space.sm);
    if let Some(input) = themes.name.clone() {
        editor = editor.child(editor_row(
            "Name",
            None,
            false,
            div().flex_1().child(Input::new(&input)),
        ));
    }
    editor = editor.child(editor_row(
        "Appearance",
        None,
        false,
        div().flex().items_center().gap(theme().space.xs).children(
            [Appearance::Dark, Appearance::Light]
                .into_iter()
                .enumerate()
                .map(|(index, appearance)| {
                    let select = entity.clone();
                    let label = appearance_label(appearance);
                    let selected = draft.appearance == appearance;
                    button(
                        ("theme-appearance", index),
                        label,
                        ButtonTone::Quiet,
                        editable,
                        move |_, cx| {
                            let _ = select
                                .update(cx, |this, cx| this.set_theme_appearance(appearance, cx));
                        },
                    )
                    .selected(selected)
                    .selection_style(selected)
                    .toggled(selected)
                }),
        ),
    ));
    let mut group = None;
    for (token, input) in &themes.tokens {
        let next = token_group(*token);
        if group != Some(next) {
            editor = editor.child(group_header(next));
            group = Some(next);
        }
        editor = editor.child(editor_row(
            token_label(*token),
            Some(draft.color(*token)),
            draft.is_custom(*token),
            div()
                .w(theme().size(132.0))
                .flex_none()
                .child(Input::new(input)),
        ));
    }
    let mut group = None;
    for (key, input) in &themes.lengths {
        let next = length_group(*key);
        if group != Some(next) {
            editor = editor.child(group_header(next));
            group = Some(next);
        }
        editor = editor.child(editor_row(
            length_label(*key),
            None,
            draft.is_custom_length(*key),
            div()
                .w(theme().size(132.0))
                .flex_none()
                .child(Input::new(input)),
        ));
    }
    Some(editor.into_any_element())
}

fn length_group(key: LengthKey) -> &'static str {
    match key {
        LengthKey::Metric(_) => "Metrics",
        LengthKey::Size(_) => "Sizes",
    }
}

fn token_group(token: ThemeToken) -> &'static str {
    match token {
        ThemeToken::Palette(_) => "Palette",
        ThemeToken::Icon(_) => "File icons",
        ThemeToken::Syntax(_) => "Code highlighting",
    }
}

fn group_header(label: &'static str) -> AnyElement {
    div()
        .pt(theme().space.sm)
        .text_size(theme().type_scale.body_small)
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme().colors.muted)
        .child(label)
        .into_any_element()
}

fn editor_row(
    label: impl Into<SharedString>,
    swatch: Option<gpui::Rgba>,
    custom: bool,
    control: gpui::Div,
) -> AnyElement {
    let mut row = div().flex().items_center().gap(theme().space.sm).child(
        div()
            .w(theme().size(116.0))
            .flex_none()
            .text_size(theme().type_scale.body_small)
            .text_color(theme().colors.muted)
            .child(label.into()),
    );
    if let Some(color) = swatch {
        row = row.child(
            div()
                .w(theme().size(18.0))
                .h(theme().size(18.0))
                .flex_none()
                .rounded(theme().radius)
                .border(theme().border)
                .border_color(theme().colors.border)
                .bg(color),
        );
    }
    row.child(control)
        .when(custom, |row| {
            row.child(
                div()
                    .flex_none()
                    .text_size(theme().type_scale.caption)
                    .text_color(theme().colors.muted)
                    .child("custom"),
            )
        })
        .into_any_element()
}

fn appearance_label(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Dark => "Dark",
        Appearance::Light => "Light",
    }
}
