use crate::contract::attachments::{PASTED_FILE_START, PASTED_FILES, split_list};
use serde_json::{Value, json};

pub(super) fn pasted_resources(message: &str) -> Option<Vec<Value>> {
    let (summary, _) = message.split_once(PASTED_FILE_START)?;
    let (body, files) = split_list(summary, PASTED_FILES)?;
    let mut blocks = Vec::new();
    if !body.is_empty() {
        blocks.push(json!({"type":"text","text":body}));
    }
    let mut rest = &message[summary.len()..];
    for file in files {
        let uri = url::Url::from_file_path(&file.path).ok()?;
        let (text, tail) = file.split_inline_text(rest)?;
        blocks.push(json!({"type":"resource","resource":{"uri":uri.as_str(),"mimeType":"text/plain","text":text}}));
        rest = tail;
    }
    rest.is_empty().then_some(blocks)
}
