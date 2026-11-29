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
