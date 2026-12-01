use super::*;

#[test]
fn detects_persian_and_latin_paragraphs() {
    assert!(is_rtl_paragraph("خلاصه را به فارسی بنویس."));
    assert!(is_rtl_paragraph(
        "با رسیدن پیام‌های جدید، جای شما در متن حفظ می‌شود."
    ));
    assert!(!is_rtl_paragraph("Walk me through how the replay works."));
    assert!(!is_rtl_paragraph("farcaster سلام"));
    assert!(contains_rtl("farcaster سلام"));
}

#[test]
fn ignores_neutral_prefixes_when_detecting_direction() {
    assert!(is_rtl_paragraph("123. **שלום**"));
    assert!(!is_rtl_paragraph("123. **Hello** שלום"));
    assert!(!is_rtl_paragraph("123. **"));
    assert!(!contains_rtl("123. **Hello**"));
}

#[test]
fn wraps_long_persian_lines_and_anchors_trailing_punctuation() {
    let text = "با رسیدن پیام‌های جدید، جای شما در متن حفظ می‌شود. برای دنبال کردن پاسخ، به انتهای گفتگو بروید.";
    let lines = wrap_rtl_lines(text, 40);
    assert!(lines.len() >= 2);
    for line in &lines {
        assert!(line.starts_with('\u{200F}'));
        assert!(line.ends_with('\u{200F}'));
        let bare = line.trim_matches('\u{200F}');
        assert!(bare.chars().count() <= 40);
    }
    let rejoined = lines
        .iter()
        .map(|line| line.trim_matches('\u{200F}'))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(rejoined, text);
}

#[test]
fn preserves_blank_lines_and_long_words_when_wrapping() {
    let word = "ششششششششششششش";
    let text = format!("{word} سلام\n\nخداحافظ!");
    assert_eq!(
        wrap_rtl_lines(&text, 8),
        [
            anchor_rtl_line(word),
            anchor_rtl_line("سلام"),
            String::new(),
            anchor_rtl_line("خداحافظ!"),
        ]
    );
    assert_eq!(anchor_rtl_line(""), "");
}

#[test]
fn estimates_and_clamps_the_character_budget() {
    assert_eq!(rtl_char_budget(312.0, 20.0), 30);
    assert_eq!(rtl_char_budget(80.0, 20.0), 20);
    assert_eq!(rtl_char_budget(1200.0, 20.0), 80);
}
