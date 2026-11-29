use super::*;

#[test]
fn parses_all_five_official_farcaster_themes() {
    let themes = built_in_themes();
    assert_eq!(themes.len(), 5);
    let names: Vec<&str> = themes.iter().map(|theme| theme.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "Farcaster",
            "Everforest Dark",
            "Everforest Light",
            "Rosé Pine",
            "Rosé Pine Dawn",
        ]
    );
    assert_eq!(themes[0].appearance, Appearance::Dark);
    assert_eq!(themes[2].appearance, Appearance::Light);
    assert_eq!(themes[4].appearance, Appearance::Light);
    assert_eq!(rgba_to_rgb24(themes[0].colors.canvas), 0x1b1f20);
    assert_eq!(rgba_to_rgb24(themes[0].colors.accent), 0xa3b86c);
    assert_eq!(rgba_to_rgb24(themes[0].colors.text), 0xd6caad);
}

#[test]
fn finds_theme_by_name_and_falls_back_to_default() {
    assert_eq!(find_theme("Rosé Pine Dawn").name, "Rosé Pine Dawn");
    assert_eq!(find_theme("everforest dark").name, "Everforest Dark");
    assert_eq!(find_theme("nonexistent").name, "Farcaster");
}
