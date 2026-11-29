use std::sync::LazyLock;

use farcaster_chat_ui::activity::ActivityStyle;
use gpui::component::{Theme as ComponentTheme, ThemeColor, ThemeMode, ThemeTokens};
use gpui::{
    App, BoxShadow, HighlightStyle, Overflow, Rgba, StyleRefinement, hsla, point, px, rems, rgb,
};

use super::assets::{MONO_FONT_FAMILY, UI_FONT_FAMILY};
use super::highlight::{SyntaxPalette, highlight_code};

const THEME_FILES: [&str; 5] = [
    include_str!("../../../assets/themes/farcaster.css"),
    include_str!("../../../assets/themes/everforest-dark.css"),
    include_str!("../../../assets/themes/everforest-light.css"),
    include_str!("../../../assets/themes/rose-pine.css"),
    include_str!("../../../assets/themes/rose-pine-dawn.css"),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Appearance {
    Dark,
    Light,
}

impl Appearance {
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    pub(crate) const fn mode(self) -> ThemeMode {
        match self {
            Self::Dark => ThemeMode::Dark,
            Self::Light => ThemeMode::Light,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Colors {
    pub(crate) canvas: Rgba,
    pub(crate) panel: Rgba,
    pub(crate) composer: Rgba,
    pub(crate) surface: Rgba,
    pub(crate) highlight: Rgba,
    pub(crate) border: Rgba,
    pub(crate) focus_border: Rgba,
    pub(crate) text: Rgba,
    pub(crate) muted: Rgba,
    pub(crate) subtle: Rgba,
    pub(crate) accent: Rgba,
    pub(crate) accent_hover: Rgba,
    pub(crate) accent_active: Rgba,
    pub(crate) link: Rgba,
    pub(crate) code: Rgba,
    pub(crate) skill: Rgba,
    pub(crate) file: Rgba,
    pub(crate) warning: Rgba,
    pub(crate) error: Rgba,
    pub(crate) danger: Rgba,
    pub(crate) success: Rgba,
    pub(crate) backdrop: Rgba,
    pub(crate) indicator: Rgba,
}

impl Colors {
    pub(crate) fn selection_background(self) -> Rgba {
        let text = relative_luminance(self.text);
        for step in (0..=45).rev() {
            let fill = self.canvas.blend(self.link.alpha(step as f32 / 100.0));
            let background = relative_luminance(fill);
            if (text.max(background) + 0.05) / (text.min(background) + 0.05) >= 4.5 {
                return fill;
            }
        }
        self.canvas
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MobileTheme {
    pub(crate) name: String,
    pub(crate) appearance: Appearance,
    pub(crate) colors: Colors,
    pub(crate) syntax: SyntaxPalette,
    pub(crate) activity: ActivityStyle,
}

impl MobileTheme {
    pub(crate) fn is_dark(&self) -> bool {
        self.appearance == Appearance::Dark
    }

    pub(crate) fn surface_shadow(&self) -> Vec<BoxShadow> {
        let dark = self.is_dark();
        vec![
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, if dark { 0.34 } else { 0.12 }),
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(16.0),
                spread_radius: px(-2.0),
                inset: false,
            },
            BoxShadow {
                color: hsla(0.0, 0.0, 0.0, if dark { 0.20 } else { 0.06 }),
                offset: point(px(0.0), px(2.0)),
                blur_radius: px(4.0),
                spread_radius: px(0.0),
                inset: false,
            },
        ]
    }

    pub(crate) fn subtle_shadow(&self) -> Vec<BoxShadow> {
        let dark = self.is_dark();
        vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, if dark { 0.28 } else { 0.10 }),
            offset: point(px(0.0), px(4.0)),
            blur_radius: px(12.0),
            spread_radius: px(0.0),
            inset: false,
        }]
    }

    pub(crate) fn text_view_style(&self) -> gpui::component::text::TextViewStyle {
        let colors = self.colors;
        let mut code_block = StyleRefinement::default();
        code_block.background = Some(colors.panel.into());
        code_block.border_color = Some(colors.border.alpha(0.55).into());
        code_block.border_widths.top = Some(px(1.0).into());
        code_block.border_widths.right = Some(px(1.0).into());
        code_block.border_widths.bottom = Some(px(1.0).into());
        code_block.border_widths.left = Some(px(1.0).into());
        code_block.corner_radii.top_left = Some(px(10.0).into());
        code_block.corner_radii.top_right = Some(px(10.0).into());
        code_block.corner_radii.bottom_left = Some(px(10.0).into());
        code_block.corner_radii.bottom_right = Some(px(10.0).into());
        code_block.padding.top = Some(px(12.0).into());
        code_block.padding.bottom = Some(px(12.0).into());
        code_block.padding.left = Some(px(12.0).into());
        code_block.padding.right = Some(px(46.0).into());
        code_block.overflow.x = Some(Overflow::Scroll);
        code_block.restrict_scroll_to_axis = Some(true);
        code_block.text.font_family = Some(MONO_FONT_FAMILY.into());
        code_block.text.font_size = Some(px(13.0).into());
        code_block.text.line_height = Some(px(20.0).into());

        let mut table = StyleRefinement::default();
        table.overflow.x = Some(Overflow::Scroll);

        gpui::component::text::TextViewStyle {
            paragraph_gap: rems(0.75),
            heading_base_font_size: px(15.0),
            code_block,
            table,
            inline_code: HighlightStyle {
                color: Some(colors.code.into()),
                background_color: Some(colors.panel.into()),
                ..HighlightStyle::default()
            },
            is_dark: self.is_dark(),
            ..gpui::component::text::TextViewStyle::default()
        }
    }

    pub(crate) fn install(&self, cx: &mut App) {
        let colors = self.colors;
        ComponentTheme::change(self.appearance.mode(), None, cx);
        let component = ComponentTheme::global_mut(cx);
        component.font_family = UI_FONT_FAMILY.into();
        component.font_size = px(15.0);
        component.mono_font_family = MONO_FONT_FAMILY.into();
        component.mono_font_size = px(13.0);
        component.radius = px(8.0);
        component.radius_lg = px(14.0);
        component.shadow = true;
        component.colors = ThemeColor {
            accent: colors.highlight.into(),
            accent_foreground: colors.text.into(),
            accordion: colors.panel.into(),
            background: colors.canvas.into(),
            border: colors.border.into(),
            button: colors.surface.into(),
            button_active: colors.highlight.into(),
            button_foreground: colors.text.into(),
            button_hover: colors.highlight.into(),
            button_danger: colors.danger.into(),
            button_danger_active: colors.danger.into(),
            button_danger_foreground: colors.canvas.into(),
            button_danger_hover: colors.danger.into(),
            button_info: colors.link.into(),
            button_info_active: colors.link.into(),
            button_info_foreground: colors.canvas.into(),
            button_info_hover: colors.link.into(),
            button_primary: colors.accent.into(),
            button_primary_active: colors.accent_active.into(),
            button_primary_foreground: colors.canvas.into(),
            button_primary_hover: colors.accent_hover.into(),
            button_secondary: colors.surface.into(),
            button_secondary_active: colors.highlight.into(),
            button_secondary_foreground: colors.text.into(),
            button_secondary_hover: colors.highlight.into(),
            button_success: colors.success.into(),
            button_success_active: colors.success.into(),
            button_success_foreground: colors.canvas.into(),
            button_success_hover: colors.success.into(),
            button_warning: colors.warning.into(),
            button_warning_active: colors.warning.into(),
            button_warning_foreground: colors.canvas.into(),
            button_warning_hover: colors.warning.into(),
            group_box: colors.panel.into(),
            group_box_foreground: colors.text.into(),
            caret: colors.accent.into(),
            chart_1: colors.link.into(),
            chart_2: colors.error.into(),
            chart_3: colors.skill.into(),
            chart_4: colors.file.into(),
            chart_5: colors.code.into(),
            chart_bullish: colors.success.into(),
            chart_bearish: colors.error.into(),
            chart_grid: colors.border.into(),
            danger: colors.danger.into(),
            danger_active: colors.danger.into(),
            danger_foreground: colors.canvas.into(),
            danger_hover: colors.danger.into(),
            description_list_label: colors.panel.into(),
            description_list_label_foreground: colors.text.into(),
            drag_border: colors.indicator.into(),
            drop_target: colors.highlight.into(),
            foreground: colors.text.into(),
            info: colors.link.into(),
            info_active: colors.link.into(),
            info_foreground: colors.canvas.into(),
            info_hover: colors.link.into(),
            input: colors.focus_border.into(),
            link: colors.link.into(),
            link_active: colors.link.into(),
            link_hover: colors.link.into(),
            list: colors.panel.into(),
            list_active: colors.highlight.into(),
            list_active_border: colors.focus_border.into(),
            list_even: colors.surface.into(),
            list_head: colors.panel.into(),
            list_hover: colors.highlight.into(),
            muted: colors.panel.into(),
            muted_foreground: colors.muted.into(),
            popover: colors.panel.into(),
            popover_foreground: colors.text.into(),
            primary: colors.highlight.into(),
            primary_active: colors.highlight.into(),
            primary_foreground: colors.text.into(),
            primary_hover: colors.highlight.into(),
            progress_bar: colors.indicator.into(),
            ring: colors.indicator.into(),
            scrollbar: component.transparent,
            scrollbar_thumb: colors.focus_border.into(),
            scrollbar_thumb_hover: colors.muted.into(),
            secondary: colors.surface.into(),
            secondary_active: colors.highlight.into(),
            secondary_foreground: colors.text.into(),
            secondary_hover: colors.highlight.into(),
            selection: colors.selection_background().into(),
            sidebar: colors.panel.into(),
            sidebar_accent: colors.highlight.into(),
            sidebar_accent_foreground: colors.text.into(),
            sidebar_border: colors.border.into(),
            sidebar_foreground: colors.text.into(),
            sidebar_primary: colors.highlight.into(),
            sidebar_primary_foreground: colors.text.into(),
            skeleton: colors.surface.into(),
            slider_bar: colors.indicator.into(),
            slider_thumb: colors.canvas.into(),
            success: colors.success.into(),
            success_foreground: colors.canvas.into(),
            success_hover: colors.success.into(),
            success_active: colors.success.into(),
            switch: colors.surface.into(),
            switch_thumb: colors.text.into(),
            tab: colors.surface.into(),
            tab_active: colors.highlight.into(),
            tab_active_foreground: colors.text.into(),
            tab_bar: colors.panel.into(),
            tab_bar_segmented: colors.panel.into(),
            tab_foreground: colors.text.into(),
            table: colors.panel.into(),
            table_active: colors.highlight.into(),
            table_active_border: colors.focus_border.into(),
            table_even: colors.surface.into(),
            table_head: colors.panel.into(),
            table_head_foreground: colors.text.into(),
            table_foot: colors.panel.into(),
            table_foot_foreground: colors.text.into(),
            table_hover: colors.highlight.into(),
            table_row_border: colors.border.into(),
            title_bar: colors.panel.into(),
            title_bar_border: colors.border.into(),
            status_bar: colors.panel.into(),
            status_bar_border: colors.border.into(),
            warning: colors.warning.into(),
            warning_active: colors.warning.into(),
            warning_hover: colors.warning.into(),
            warning_foreground: colors.canvas.into(),
            overlay: colors.backdrop.into(),
            window_border: colors.border.into(),
            red: colors.error.into(),
            red_light: colors.error.into(),
            green: colors.success.into(),
            green_light: colors.success.into(),
            blue: colors.link.into(),
            blue_light: colors.link.into(),
            yellow: colors.warning.into(),
            yellow_light: colors.warning.into(),
            magenta: colors.skill.into(),
            magenta_light: colors.skill.into(),
            cyan: colors.file.into(),
            cyan_light: colors.file.into(),
        };
        component.tokens = ThemeTokens::from(component.colors);
        ComponentTheme::sync_base(cx);

        // Install our Farcaster syntax highlighter into gpui-base's TextView defaults.
        let syntax = self.syntax;
        let base_style = gpui::base::TextViewStyle::default()
            .with_foreground(colors.text.into())
            .with_muted_foreground(colors.muted.into())
            .with_link(colors.link.into())
            .with_selection(colors.selection_background().into())
            .with_code_background(colors.panel.into())
            .with_border(colors.border.alpha(0.55).into())
            .with_inline_code(HighlightStyle {
                color: Some(colors.code.into()),
                background_color: Some(colors.panel.into()),
                ..HighlightStyle::default()
            })
            .with_dark(self.is_dark());
        gpui::base::TextViewDefaults::new()
            .with_style(base_style)
            .with_inherit_text_color(true)
            .with_code_block_highlighter(move |block| {
                highlight_code(block.code().as_ref(), block.lang().as_deref(), syntax)
            })
            .install(cx);

        #[cfg(target_os = "android")]
        crate::platform::android::apply_system_chrome(self);
    }
}

pub(crate) static BUILT_IN_THEMES: LazyLock<Vec<MobileTheme>> = LazyLock::new(|| {
    THEME_FILES
        .iter()
        .map(|css| parse_theme(css).expect("bundled Farcaster CSS theme is valid"))
        .collect()
});

pub(crate) fn built_in_themes() -> &'static [MobileTheme] {
    &BUILT_IN_THEMES
}

pub(crate) fn default_theme() -> &'static MobileTheme {
    &BUILT_IN_THEMES[0]
}

pub(crate) fn find_theme(name: &str) -> &'static MobileTheme {
    BUILT_IN_THEMES
        .iter()
        .find(|theme| theme.name.eq_ignore_ascii_case(name))
        .unwrap_or_else(|| default_theme())
}

pub(crate) fn rgba_to_rgb24(color: Rgba) -> u32 {
    let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(color.r) << 16) | (channel(color.g) << 8) | channel(color.b)
}

fn parse_theme(css: &str) -> Result<MobileTheme, String> {
    let stripped = strip_comments(css);
    let open = stripped
        .find('{')
        .ok_or_else(|| "theme CSS missing opening brace".to_owned())?;
    let close = stripped[open..]
        .find('}')
        .ok_or_else(|| "theme CSS missing closing brace".to_owned())?;
    let selector = stripped[..open].trim();
    let body = &stripped[open + 1..open + close];

    let name = extract_attr(selector, "data-theme")
        .ok_or_else(|| "theme CSS missing data-theme".to_owned())?;
    let appearance = match extract_attr(selector, "data-appearance").as_deref() {
        Some("light") => Appearance::Light,
        _ => Appearance::Dark,
    };

    let mut vars = std::collections::HashMap::new();
    let mut lengths = std::collections::HashMap::new();
    for declaration in body.split(';') {
        let Some((key, value)) = declaration.split_once(':') else {
            continue;
        };
        let Some(key) = key.trim().strip_prefix("--") else {
            continue;
        };
        let value = value.trim();
        if let Ok(color) = Rgba::try_from(value) {
            vars.insert(key.to_owned(), color);
        } else if let Some(length) = value
            .strip_suffix("px")
            .and_then(|value| value.parse().ok())
        {
            lengths.insert(key, px(length));
        }
    }

    let get = |key: &str| -> Result<Rgba, String> {
        vars.get(key)
            .copied()
            .ok_or_else(|| format!("theme {name} missing --{key}"))
    };
    let get_or = |key: &str, fallback: Rgba| -> Rgba { vars.get(key).copied().unwrap_or(fallback) };

    let canvas = get("canvas")?;
    let panel = get("panel")?;
    let composer = get("composer")?;
    let surface = get("surface")?;
    let highlight = get("highlight")?;
    let border = get("border")?;
    let focus_border = get("focus_border")?;
    let text = get("text")?;
    let muted = get("muted")?;
    let subtle = get("subtle")?;
    let accent = get("accent")?;
    let accent_hover = get("accent_hover")?;
    let accent_active = get("accent_active")?;
    let link = get("link")?;
    let code = get("code")?;
    let skill = get("skill")?;
    let file = get("file")?;
    let warning = get("warning")?;
    let error = get("error")?;
    let danger = get("danger")?;
    let success = get("success")?;
    let backdrop = get_or("backdrop", rgb(0x000000).alpha(0.7));
    let indicator = get_or("indicator", accent);

    let colors = Colors {
        canvas,
        panel,
        composer,
        surface,
        highlight,
        border,
        focus_border,
        text,
        muted,
        subtle,
        accent,
        accent_hover,
        accent_active,
        link,
        code,
        skill,
        file,
        warning,
        error,
        danger,
        success,
        backdrop,
        indicator,
    };

    let syntax = SyntaxPalette {
        keyword: get_or("keyword", accent),
        string: get_or("string", success),
        comment: get_or("comment", subtle),
        number: get_or("number", code),
        type_name: get_or("type", skill),
        function: get_or("function", link),
        constant: get_or("constant", code),
        operator: get_or("operator", muted),
        punctuation: get_or("punctuation", muted),
        property: get_or("property", file),
        preproc: get_or("preproc", skill),
    };

    let length = |key, default| lengths.get(key).copied().unwrap_or_else(|| px(default));
    let activity = ActivityStyle {
        inset: px(18.),
        group_padding: px(2.),
        gap: length("space-xs", 4.),
        icon_width: length("icon-control", 18.),
        body_small: length("font-body-small", 13.),
        line_body: length("line-body", 19.),
        radius: length("radius", 0.),
        border: length("border-width", 1.),
        text,
        highlight,
        indicator,
    };
    Ok(MobileTheme {
        name,
        appearance,
        colors,
        syntax,
        activity,
    })
}

fn strip_comments(css: &str) -> String {
    let mut output = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        output.push_str(&rest[..start]);
        rest = &rest[start + 2..];
        if let Some(end) = rest.find("*/") {
            rest = &rest[end + 2..];
        } else {
            return output;
        }
    }
    output.push_str(rest);
    output
}

fn extract_attr(selector: &str, name: &str) -> Option<String> {
    let needle = format!("[{name}=\"");
    let start = selector.find(&needle)? + needle.len();
    let end = selector[start..].find('"')?;
    Some(selector[start..start + end].to_owned())
}

fn relative_luminance(color: Rgba) -> f64 {
    [color.r, color.g, color.b]
        .into_iter()
        .zip([0.2126, 0.7152, 0.0722])
        .map(|(channel, weight)| {
            let channel = f64::from(channel);
            weight
                * if channel <= 0.04045 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
        })
        .sum()
}

#[cfg(test)]
#[path = "theme_tests.rs"]
mod tests;
