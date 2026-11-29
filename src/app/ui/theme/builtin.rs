use std::sync::LazyLock;

use super::ThemeDefinition;

pub(crate) use farcaster_chat_ui::theme_css::THEME_FILES;

pub(crate) static BUILT_IN_THEMES: LazyLock<[ThemeDefinition; THEME_FILES.len()]> =
    LazyLock::new(|| {
        THEME_FILES.map(|file| ThemeDefinition::from_css(file).expect("bundled theme file"))
    });

pub(crate) fn default_definition() -> &'static ThemeDefinition {
    &BUILT_IN_THEMES[0]
}

pub(crate) fn is_built_in(name: &str) -> bool {
    BUILT_IN_THEMES.iter().any(|theme| theme.name == name)
}
