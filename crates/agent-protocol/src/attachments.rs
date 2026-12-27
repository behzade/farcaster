//! File descriptions shared by prompt composition, history, and agent adapters.
//! A link never grants permission to read its path when parsing a message.
use std::{fmt::Write as _, path::PathBuf};

pub const ATTACHED_FILES: &str = "\n\nAttached files:\n";
pub const PASTED_FILES: &str = "\n\nPasted text files:\n";
pub const PASTED_FILE_START: &str = "\n\n--- BEGIN PASTED FILE ";

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub struct FileAttachment {
    pub name: String,
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<FileMetadata>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Eq, PartialEq)]
pub struct FileMetadata {
    pub media_type: String,
    pub byte_len: usize,
}

#[derive(Default)]
pub struct PromptFiles {
    references: String,
    pastes: String,
    contents: String,
}

impl PromptFiles {
    pub fn push_reference(&mut self, name: &str, path: &str, media_type: &str, byte_len: usize) {
        push_link(&mut self.references, name, path, media_type, byte_len);
    }

    pub fn push_text(&mut self, name: &str, path: &str, text: &str) {
        push_link(&mut self.pastes, name, path, "text/plain", text.len());
        write!(
            self.contents,
            "{PASTED_FILE_START}{name} ---\n{text}\n--- END PASTED FILE {name} ---"
        )
        .expect("writing to a String cannot fail");
    }

    pub fn summary(&self, caption: &str) -> String {
        let mut message = caption.to_owned();
        for (header, links) in [
            (ATTACHED_FILES, &self.references),
            (PASTED_FILES, &self.pastes),
        ] {
            if !links.is_empty() {
                message.push_str(if message.is_empty() {
                    header.trim_start()
                } else {
                    header
                });
                message.push_str(links);
            }
        }
        message
    }

    pub fn message(&self, caption: &str) -> String {
        self.summary(caption) + &self.contents
    }
}

fn push_link(links: &mut String, name: &str, path: &str, media_type: &str, byte_len: usize) {
    if !links.is_empty() {
        links.push('\n');
    }
    write!(
        links,
        "- [{name}](<{path}>) ({media_type}, {byte_len} bytes)"
    )
    .expect("writing to a String cannot fail");
}

/// Keep malformed lists in the message instead of hiding part of the user's text.
pub fn split_list<'a>(message: &'a str, header: &str) -> Option<(&'a str, Vec<FileAttachment>)> {
    let (body, links) = message.rsplit_once(header).or_else(|| {
        message
            .strip_prefix(header.trim_start())
            .map(|links| ("", links))
    })?;
    let files = links
        .lines()
        .map(FileAttachment::parse)
        .collect::<Option<Vec<_>>>()?;
    (!files.is_empty()).then_some((body, files))
}

impl FileAttachment {
    fn parse(line: &str) -> Option<Self> {
        let (name, rest) = line.strip_prefix("- [")?.split_once("](<")?;
        let (path, suffix) = rest.rsplit_once(">)")?;
        let path = PathBuf::from(path);
        if name.is_empty() || !path.is_absolute() {
            return None;
        }
        let metadata = if suffix.is_empty() {
            None // Earlier prompts had only a Markdown link.
        } else {
            let (media_type, size) = suffix
                .strip_prefix(" (")?
                .strip_suffix(" bytes)")?
                .split_once(", ")?;
            if !media_type.contains('/')
                || !media_type
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"/.+-".contains(&c))
            {
                return None;
            }
            Some(FileMetadata {
                media_type: media_type.into(),
                byte_len: size.parse().ok()?,
            })
        };
        Some(Self {
            name: name.into(),
            path,
            metadata,
        })
    }

    /// Take only the submitted bytes, even if the body contains an end marker.
    pub fn split_inline_text<'a>(&self, rest: &'a str) -> Option<(&'a str, &'a str)> {
        let name = &self.name;
        let rest = rest.strip_prefix(&format!("{PASTED_FILE_START}{name} ---\n"))?;
        let end = format!("\n--- END PASTED FILE {name} ---");
        let Some(metadata) = &self.metadata else {
            return rest.split_once(&end);
        };
        if metadata.media_type != "text/plain" {
            return None;
        }
        let (text, rest) = rest.split_at_checked(metadata.byte_len)?;
        Some((text, rest.strip_prefix(&end)?))
    }
}
