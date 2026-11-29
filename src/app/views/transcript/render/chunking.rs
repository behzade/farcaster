use farcaster_conversation::{markdown_chunks as shared, markdown_structure::MarkdownStructure};

pub(in crate::app::views::transcript) use shared::{
    FenceContinuation, MarkdownChunk, chunk_text_with_structure,
};
#[cfg(test)]
pub(in crate::app::views::transcript) use shared::{
    MARKDOWN_CHUNK_HARD_BYTES, markdown_fence, markdown_fence_closes,
};

pub(super) fn projected_markdown_chunks(
    text: &str,
    streaming: bool,
    structure: Option<&MarkdownStructure>,
) -> Option<Vec<MarkdownChunk>> {
    shared::projected_markdown_chunks(text, streaming, structure, is_attachment_fence)
}

fn is_attachment_fence(language: &str) -> bool {
    crate::app::attachment::resolve(crate::app::attachment::AttachmentSource::Code(language))
        .source
        .is_some()
}

#[cfg(test)]
pub(in crate::app::views::transcript) fn markdown_chunks(text: &str) -> Vec<MarkdownChunk> {
    shared::markdown_chunks(text, None, is_attachment_fence)
}

#[cfg(test)]
pub(in crate::app::views::transcript) fn markdown_chunk_text(
    text: &str,
    chunk: MarkdownChunk,
) -> std::borrow::Cow<'_, str> {
    chunk_text_with_structure(text, chunk, None)
}
