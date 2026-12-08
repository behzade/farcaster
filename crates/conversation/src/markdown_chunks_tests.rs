use super::{chunk_text_with_structure, markdown_chunks};
use crate::markdown_structure::MarkdownStructure;

#[test]
fn a_table_larger_than_the_hard_limit_stays_in_one_chunk() {
    let table = format!(
        "| Label | Value |\n| --- | --- |\n{}",
        "| entry | value |\n".repeat(600)
    );
    let text = format!(
        "{}\n\n{table}\n\n{}",
        "before ".repeat(1400),
        "after ".repeat(1400)
    );
    let start = text.find(&table).expect("table in fixture text");
    let end = start + table.trim_end().len();
    // Persisted indexes from versions before tables were indexed had no table field.
    let legacy = MarkdownStructure {
        tables: None,
        ..MarkdownStructure::parse(&text).expect("parse fixture markdown")
    };
    for structure in [None, Some(&legacy)] {
        let chunks = markdown_chunks(&text, structure, |_| false);
        assert!(chunks.len() > 1);
        assert!(
            chunks
                .iter()
                .any(|chunk| chunk.start <= start && chunk.end >= end)
        );
    }
}

#[test]
fn a_projected_reference_can_use_a_definition_from_a_later_chunk() {
    let text = format!(
        "[read more][source]\n\n{}\n\n[source]: https://example.com\n",
        "filler ".repeat(2400)
    );
    let structure = MarkdownStructure::parse(&text).expect("parse fixture markdown");
    let chunks = markdown_chunks(&text, Some(&structure), |_| false);
    assert!(chunks.len() > 1);
    assert!(
        chunk_text_with_structure(&text, chunks[0], Some(&structure))
            .contains("[source]: https://example.com")
    );
    assert!(matches!(
        chunk_text_with_structure(&text, chunks[1], Some(&structure)),
        std::borrow::Cow::Borrowed(_)
    ));
}
