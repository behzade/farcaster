use std::ops::Range;

use gpui::{FontStyle, HighlightStyle, Rgba};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SyntaxPalette {
    pub(crate) keyword: Rgba,
    pub(crate) string: Rgba,
    pub(crate) comment: Rgba,
    pub(crate) number: Rgba,
    pub(crate) type_name: Rgba,
    pub(crate) function: Rgba,
    pub(crate) constant: Rgba,
    pub(crate) operator: Rgba,
    pub(crate) punctuation: Rgba,
    pub(crate) property: Rgba,
    pub(crate) preproc: Rgba,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Language {
    Rust,
    Shell,
    Json,
    Diff,
    Generic,
}

impl Language {
    fn from_tag(tag: Option<&str>) -> Self {
        match tag.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("rs" | "rust") => Self::Rust,
            Some("sh" | "bash" | "zsh" | "shell") => Self::Shell,
            Some("json" | "jsonc") => Self::Json,
            Some("diff" | "patch") => Self::Diff,
            _ => Self::Generic,
        }
    }
}

pub(crate) fn highlight_code(
    code: &str,
    lang: Option<&str>,
    syntax: SyntaxPalette,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let language = Language::from_tag(lang);
    if language == Language::Diff {
        return highlight_diff(code, syntax);
    }

    let bytes = code.as_bytes();
    let mut spans = Vec::new();
    let mut index = 0;

    while index < bytes.len() {
        let byte = bytes[index];

        // Line comments: // or # (for shell / generic)
        if byte == b'/' && bytes.get(index + 1) == Some(&b'/') {
            let start = index;
            index += 2;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            push_style(&mut spans, start..index, syntax.comment, true);
            continue;
        }
        if byte == b'#'
            && (language == Language::Shell
                || (language == Language::Generic
                    && (index == 0 || bytes[index - 1] == b'\n' || bytes[index - 1] == b' ')))
        {
            let start = index;
            while index < bytes.len() && bytes[index] != b'\n' {
                index += 1;
            }
            push_style(&mut spans, start..index, syntax.comment, true);
            continue;
        }

        // Rust attributes: #[...]
        if language == Language::Rust && byte == b'#' && bytes.get(index + 1) == Some(&b'[') {
            let start = index;
            index += 2;
            while index < bytes.len() && bytes[index] != b']' && bytes[index] != b'\n' {
                index += 1;
            }
            if index < bytes.len() && bytes[index] == b']' {
                index += 1;
            }
            push_style(&mut spans, start..index, syntax.preproc, false);
            continue;
        }

        // Block comments: /* ... */
        if byte == b'/' && bytes.get(index + 1) == Some(&b'*') {
            let start = index;
            index += 2;
            while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/') {
                index += 1;
            }
            index = (index + 2).min(bytes.len());
            push_style(&mut spans, start..index, syntax.comment, true);
            continue;
        }

        // Quoted strings
        if byte == b'"' || (byte == b'\'' && language != Language::Rust) {
            let quote = byte;
            let start = index;
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' && index + 1 < bytes.len() {
                    index += 2;
                    continue;
                }
                if bytes[index] == quote {
                    index += 1;
                    break;
                }
                if bytes[index] == b'\n' {
                    break;
                }
                index += 1;
            }
            let is_json_key = language == Language::Json
                && bytes[index..]
                    .iter()
                    .copied()
                    .find(|b| !b.is_ascii_whitespace())
                    == Some(b':');
            let color = if is_json_key {
                syntax.property
            } else {
                syntax.string
            };
            push_style(&mut spans, start..index, color, false);
            continue;
        }

        // Numbers
        if byte.is_ascii_digit() && (index == 0 || !is_ident_continue(bytes[index - 1])) {
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric()
                    || bytes[index] == b'_'
                    || bytes[index] == b'.')
            {
                index += 1;
            }
            push_style(&mut spans, start..index, syntax.number, false);
            continue;
        }

        // Identifiers, keywords, types, functions
        if is_ident_start(byte) {
            let start = index;
            index += 1;
            while index < bytes.len() && is_ident_continue(bytes[index]) {
                index += 1;
            }
            let word = &code[start..index];
            let next_non_space = bytes[index..]
                .iter()
                .copied()
                .find(|b| !b.is_ascii_whitespace());

            if is_keyword(language, word) {
                push_style(&mut spans, start..index, syntax.keyword, false);
            } else if matches!(
                word,
                "true" | "false" | "null" | "None" | "Some" | "Ok" | "Err"
            ) {
                push_style(&mut spans, start..index, syntax.constant, false);
            } else if language == Language::Rust && bytes.get(index) == Some(&b'!') {
                push_style(&mut spans, start..index + 1, syntax.preproc, false);
                index += 1;
            } else if word.chars().next().is_some_and(char::is_uppercase)
                && word.chars().any(char::is_lowercase)
            {
                push_style(&mut spans, start..index, syntax.type_name, false);
            } else if next_non_space == Some(b'(') {
                push_style(&mut spans, start..index, syntax.function, false);
            }
            continue;
        }

        // Shell flags like --manifest-path
        if language == Language::Shell
            && byte == b'-'
            && index > 0
            && bytes[index - 1].is_ascii_whitespace()
            && bytes
                .get(index + 1)
                .is_some_and(|b| *b == b'-' || b.is_ascii_alphabetic())
        {
            let start = index;
            while index < bytes.len() && !bytes[index].is_ascii_whitespace() {
                index += 1;
            }
            push_style(&mut spans, start..index, syntax.property, false);
            continue;
        }

        // Punctuation & operators
        if matches!(
            byte,
            b'(' | b')' | b'{' | b'}' | b'[' | b']' | b',' | b';' | b':'
        ) {
            push_style(&mut spans, index..index + 1, syntax.punctuation, false);
            index += 1;
            continue;
        }
        if matches!(
            byte,
            b'=' | b'+' | b'-' | b'*' | b'/' | b'&' | b'|' | b'!' | b'<' | b'>' | b'.' | b'?'
        ) {
            push_style(&mut spans, index..index + 1, syntax.operator, false);
            index += 1;
            continue;
        }

        index += code[index..].chars().next().map_or(1, char::len_utf8);
    }

    spans
}

fn highlight_diff(code: &str, syntax: SyntaxPalette) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut spans = Vec::new();
    let mut offset = 0;
    for line in code.split_inclusive('\n') {
        let len = line.len();
        let range = offset..offset + len;
        if line.starts_with('+') && !line.starts_with("+++") {
            push_style(&mut spans, range, syntax.string, false);
        } else if line.starts_with('-') && !line.starts_with("---") {
            push_style(&mut spans, range, syntax.preproc, false);
        } else if line.starts_with("@@") {
            push_style(&mut spans, range, syntax.function, false);
        } else if line.starts_with("diff ") || line.starts_with("+++") || line.starts_with("---") {
            push_style(&mut spans, range, syntax.comment, false);
        }
        offset += len;
    }
    spans
}

fn push_style(
    spans: &mut Vec<(Range<usize>, HighlightStyle)>,
    range: Range<usize>,
    color: Rgba,
    italic: bool,
) {
    if range.is_empty() {
        return;
    }
    spans.push((
        range,
        HighlightStyle {
            color: Some(color.into()),
            font_style: italic.then_some(FontStyle::Italic),
            ..HighlightStyle::default()
        },
    ));
}

fn is_ident_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_ident_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_keyword(language: Language, word: &str) -> bool {
    match language {
        Language::Rust => matches!(
            word,
            "as" | "async"
                | "await"
                | "break"
                | "const"
                | "continue"
                | "crate"
                | "else"
                | "enum"
                | "extern"
                | "fn"
                | "for"
                | "if"
                | "impl"
                | "in"
                | "let"
                | "loop"
                | "match"
                | "mod"
                | "move"
                | "mut"
                | "pub"
                | "ref"
                | "return"
                | "self"
                | "Self"
                | "static"
                | "struct"
                | "super"
                | "trait"
                | "type"
                | "unsafe"
                | "use"
                | "where"
                | "while"
        ),
        Language::Shell => matches!(
            word,
            "if" | "then"
                | "else"
                | "fi"
                | "for"
                | "in"
                | "do"
                | "done"
                | "case"
                | "esac"
                | "export"
                | "local"
                | "set"
                | "cargo"
                | "git"
                | "adb"
        ),
        Language::Json => false,
        Language::Diff => false,
        Language::Generic => matches!(
            word,
            "fn" | "let"
                | "mut"
                | "for"
                | "in"
                | "if"
                | "else"
                | "return"
                | "const"
                | "function"
                | "async"
                | "await"
                | "struct"
                | "enum"
                | "impl"
                | "pub"
                | "use"
                | "import"
                | "from"
                | "export"
                | "class"
                | "def"
        ),
    }
}

#[cfg(test)]
#[path = "highlight_tests.rs"]
mod tests;
