const RLM: char = '\u{200F}';

/// Detects whether a paragraph's first strong directional character is RTL
/// (Persian, Arabic, Hebrew, Syriac, Thaana, etc.).
pub(crate) fn is_rtl_paragraph(text: &str) -> bool {
    for ch in text.chars() {
        if is_rtl_char(ch) {
            return true;
        }
        if ch.is_alphabetic() {
            return false;
        }
    }
    false
}

pub(crate) fn contains_rtl(text: &str) -> bool {
    text.chars().any(is_rtl_char)
}

/// Anchors an RTL line with Unicode Right-to-Left Marks (`U+200F`) so trailing
/// neutral punctuation (like `.`, `؟`, `!`) stays at the visual left end even
/// when the shaper defaults to an LTR base paragraph level.
pub(crate) fn anchor_rtl_line(line: &str) -> String {
    if line.is_empty() {
        return String::new();
    }
    let mut anchored = String::with_capacity(line.len() + 6);
    anchored.push(RLM);
    anchored.push_str(line);
    anchored.push(RLM);
    anchored
}

fn is_rtl_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0590..=0x05FF // Hebrew
            | 0x0600..=0x06FF // Arabic / Persian
            | 0x0750..=0x077F // Arabic Supplement
            | 0x08A0..=0x08FF // Arabic Extended-A
            | 0xFB50..=0xFDFF // Arabic Presentation Forms-A
            | 0xFE70..=0xFEFF // Arabic Presentation Forms-B
    )
}

/// Breaks an RTL text block into lines that fit comfortably within
/// `max_chars_per_line` without triggering GPUI's wrapped-RTL negative-x glyph
/// offset bug on `cosmic_text`, and anchors each line with RLM marks so
/// sentence punctuation stays on the left.
pub(crate) fn wrap_rtl_lines(text: &str, max_chars_per_line: usize) -> Vec<String> {
    let limit = max_chars_per_line.max(12);
    let mut lines = Vec::new();
    for raw_line in text.split('\n') {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_chars = 0usize;
        for word in trimmed.split_whitespace() {
            let word_chars = word.chars().count();
            if current.is_empty() {
                current.push_str(word);
                current_chars = word_chars;
            } else if current_chars + 1 + word_chars <= limit {
                current.push(' ');
                current.push_str(word);
                current_chars += 1 + word_chars;
            } else {
                lines.push(anchor_rtl_line(&current));
                current = word.to_owned();
                current_chars = word_chars;
            }
        }
        if !current.is_empty() {
            lines.push(anchor_rtl_line(&current));
        }
    }
    lines
}

/// Estimates a character budget per line for Persian/Arabic text at `font_size`
/// inside `available_width` logical pixels so lines fill ~85% of the reading
/// column without wrapping inside `gpui-pre`'s `paint_line`.
pub(crate) fn rtl_char_budget(available_width: f32, font_size: f32) -> usize {
    let usable = (available_width - 12.0).max(160.0);
    let avg_char_px = (font_size * 0.50).max(7.0);
    ((usable / avg_char_px).floor() as usize).clamp(20, 80)
}

#[cfg(test)]
#[path = "rtl_tests.rs"]
mod tests;
