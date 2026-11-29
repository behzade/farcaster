use gpui::rgb;

use super::*;

fn sample_palette() -> SyntaxPalette {
    SyntaxPalette {
        keyword: rgb(0xa3b86c),
        string: rgb(0xa7bc6f),
        comment: rgb(0xaba294),
        number: rgb(0xdca21e),
        type_name: rgb(0xe1a2b7),
        function: rgb(0x8fb7ad),
        constant: rgb(0xdca21e),
        operator: rgb(0xbaaf9d),
        punctuation: rgb(0xbaaf9d),
        property: rgb(0x7bbbbe),
        preproc: rgb(0xe1a2b7),
    }
}

#[test]
fn highlights_rust_keywords_types_calls_and_strings() {
    let code = "let mut state = ConversationState::default();\nstate.reduce(\"ok\"); // done";
    let palette = sample_palette();
    let spans = highlight_code(code, Some("rust"), palette);

    assert!(spans.iter().any(|(range, style)| {
        &code[range.clone()] == "let" && style.color == Some(palette.keyword.into())
    }));
    assert!(spans.iter().any(|(range, style)| {
        &code[range.clone()] == "ConversationState" && style.color == Some(palette.type_name.into())
    }));
    assert!(spans.iter().any(|(range, style)| {
        &code[range.clone()] == "reduce" && style.color == Some(palette.function.into())
    }));
    assert!(spans.iter().any(|(range, style)| {
        &code[range.clone()] == "\"ok\"" && style.color == Some(palette.string.into())
    }));
    assert!(spans.iter().any(|(range, style)| {
        &code[range.clone()] == "// done"
            && style.color == Some(palette.comment.into())
            && style.font_style == Some(FontStyle::Italic)
    }));
}

#[test]
fn highlights_json_keys_distinctly_from_string_values() {
    let code = "{\"type\": \"agent_start\", \"count\": 3}";
    let palette = sample_palette();
    let spans = highlight_code(code, Some("json"), palette);

    assert!(spans.iter().any(|(range, style)| {
        &code[range.clone()] == "\"type\"" && style.color == Some(palette.property.into())
    }));
    assert!(spans.iter().any(|(range, style)| {
        &code[range.clone()] == "\"agent_start\"" && style.color == Some(palette.string.into())
    }));
    assert!(spans.iter().any(|(range, style)| {
        &code[range.clone()] == "3" && style.color == Some(palette.number.into())
    }));
}
