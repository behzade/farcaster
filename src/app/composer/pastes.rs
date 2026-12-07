use std::{
    fs::OpenOptions,
    io::Write as _,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use gpui::{Context, Window};

use super::FarcasterApp;
use crate::app::infrastructure::persistence::state_path;

const MAX_INLINE_PASTE_CHARACTERS: usize = 1000;
static PASTE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ComposerPaste {
    pub(crate) path: PathBuf,
    pub(crate) content: String,
    pub(crate) line_count: usize,
}

impl ComposerPaste {
    pub(in crate::app) fn from_path(path: PathBuf) -> Result<Self, String> {
        let content = std::fs::read_to_string(&path)
            .map_err(|error| format!("read pasted text {}: {error}", path.display()))?;
        let line_count = content.lines().count().max(1);
        Ok(Self {
            path,
            content,
            line_count,
        })
    }

    pub(crate) fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }
}

impl FarcasterApp {
    pub(crate) fn has_composer_attachments(&self) -> bool {
        self.has_composer_images() || !self.current_composer_pastes().is_empty()
    }

    pub(crate) fn current_composer_pastes(&self) -> &[ComposerPaste] {
        self.composer
            .pastes
            .get(self.composer.sessions.current_buffer())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(crate) fn paste_composer_text(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|clipboard| clipboard.text())
        else {
            return false;
        };
        let Some(paste) = store_long_paste(&text).ok().flatten() else {
            return false;
        };
        let target = self.composer.sessions.current_buffer().to_owned();
        self.composer
            .pastes
            .entry(target.clone())
            .or_default()
            .push(paste);
        self.save_composer_attachments(&target);
        self.notify_composer(cx);
        true
    }

    pub(crate) fn remove_composer_paste(&mut self, index: usize, cx: &mut Context<Self>) {
        let target = self.composer.sessions.current_buffer().to_owned();
        if let Some(pastes) = self.composer.pastes.get_mut(&target)
            && index < pastes.len()
        {
            let paste = pastes.remove(index);
            let _ = std::fs::remove_file(paste.path);
            if pastes.is_empty() {
                self.composer.pastes.remove(&target);
            }
            self.save_composer_attachments(&target);
            self.notify_composer(cx);
        }
    }

    pub(crate) fn open_composer_paste(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self
            .current_composer_pastes()
            .get(index)
            .map(|paste| paste.path.clone())
        else {
            return;
        };
        self.open_file_editor(path, window, cx);
    }

    pub(in crate::app) fn promote_composer_pastes(&mut self, from: &str, to: &str) {
        if let Some(pastes) = self.composer.pastes.remove(from) {
            self.composer
                .pastes
                .entry(to.to_owned())
                .or_default()
                .extend(pastes);
        }
    }
}

pub(in crate::app) fn append_pasted_files(message: &str, pastes: &[ComposerPaste]) -> String {
    use std::fmt::Write as _;

    if pastes.is_empty() {
        return message.to_owned();
    }
    let files = pastes
        .iter()
        .map(|paste| (paste, paste.file_name(), paste.path.to_string_lossy()))
        .collect::<Vec<_>>();
    let capacity = message.len()
        + if message.is_empty() { 0 } else { 2 }
        + "Pasted text files:\n".len()
        + files.len().saturating_sub(1)
        + files
            .iter()
            .map(|(paste, name, path)| {
                "- [](<>)".len()
                    + "\n\n--- BEGIN PASTED FILE  ---\n\n--- END PASTED FILE  ---".len()
                    + 3 * name.len()
                    + path.len()
                    + paste.content.len()
            })
            .sum::<usize>();
    let mut output = String::with_capacity(capacity);
    if !message.is_empty() {
        output.push_str(message);
        output.push_str("\n\n");
    }
    output.push_str("Pasted text files:\n");
    for (index, (_, name, path)) in files.iter().enumerate() {
        if index > 0 {
            output.push('\n');
        }
        write!(output, "- [{name}](<{path}>)").expect("writing to a String cannot fail");
    }
    for (paste, name, _) in files {
        write!(output, "\n\n--- BEGIN PASTED FILE {name} ---\n")
            .expect("writing to a String cannot fail");
        output.push_str(&paste.content);
        write!(output, "\n--- END PASTED FILE {name} ---")
            .expect("writing to a String cannot fail");
    }
    output
}

pub(in crate::app) fn append_pasted_file_links(message: &str, pastes: &[ComposerPaste]) -> String {
    if pastes.is_empty() {
        return message.to_owned();
    }
    let links = pastes
        .iter()
        .map(|paste| format!("- [{}](<{}>)", paste.file_name(), paste.path.display()))
        .collect::<Vec<_>>()
        .join("\n");
    let attachments = format!("Pasted text files:\n{links}");
    if message.is_empty() {
        attachments
    } else {
        format!("{message}\n\n{attachments}")
    }
}

fn store_long_paste(text: &str) -> Result<Option<ComposerPaste>, String> {
    let Some((normalized, line_count)) = long_paste(text) else {
        return Ok(None);
    };
    store_long_paste_in(&normalized, line_count, &paste_directory()?).map(Some)
}

fn long_paste(text: &str) -> Option<(String, usize)> {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let line_count = normalized.lines().count().max(1);
    (normalized.chars().count() > MAX_INLINE_PASTE_CHARACTERS).then_some((normalized, line_count))
}

fn store_long_paste_in(
    normalized: &str,
    line_count: usize,
    directory: &Path,
) -> Result<ComposerPaste, String> {
    std::fs::create_dir_all(directory)
        .map_err(|error| format!("create paste directory {}: {error}", directory.display()))?;

    for _ in 0..100 {
        let path = directory.join(unique_paste_name());
        match open_private_file(&path) {
            Ok(mut file) => {
                file.write_all(normalized.as_bytes())
                    .map_err(|error| format!("write pasted text {}: {error}", path.display()))?;
                return Ok(ComposerPaste {
                    path,
                    content: normalized.to_owned(),
                    line_count,
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "create pasted text file {}: {error}",
                    path.display()
                ));
            }
        }
    }
    Err("could not allocate a unique pasted text file".to_owned())
}

fn open_private_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options.open(path)
}

fn paste_directory() -> Result<PathBuf, String> {
    state_path()?
        .parent()
        .map(|parent| parent.join("pastes"))
        .ok_or_else(|| "GUI state database has no parent directory".to_owned())
}

fn unique_paste_name() -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = PASTE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("pasted-text-{timestamp}-{sequence}.txt")
}

pub(super) fn store_attachment(source: &Path, content: String) -> Result<ComposerPaste, String> {
    let path = store_attachment_bytes(
        source.file_name().ok_or("File has no name")?,
        content.as_bytes(),
    )?;
    Ok(ComposerPaste {
        path,
        line_count: content.lines().count().max(1),
        content,
    })
}

pub(in crate::app) fn append_uploaded_files(
    mut message: String,
    files: Vec<(String, Vec<u8>)>,
) -> Result<String, String> {
    if files.is_empty() {
        return Ok(message);
    }
    if !message.is_empty() {
        message.push_str("\n\n");
    }
    message.push_str("Attached files:");
    let mut paths: Vec<PathBuf> = Vec::new();
    for (name, bytes) in files {
        let name = uploaded_file_name(&name);
        match store_attachment_bytes(name.as_ref(), &bytes) {
            Ok(path) => {
                message.push_str(&format!("\n- [{name}](<{}>)", path.display()));
                paths.push(path);
            }
            Err(error) => {
                for path in paths {
                    if let Some(directory) = path.parent() {
                        let _ = std::fs::remove_dir_all(directory);
                    }
                }
                return Err(error);
            }
        }
    }
    Ok(message)
}

fn uploaded_file_name(name: &str) -> String {
    let name = name
        .chars()
        .take(128)
        .map(|character| {
            if character.is_alphanumeric() || matches!(character, '.' | '-' | '_' | ' ') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    // The remote name is a display label. The local leaf is generated here.
    format!("upload-{}", name.trim_matches(['.', ' ']))
}

fn store_attachment_bytes(name: &std::ffi::OsStr, bytes: &[u8]) -> Result<PathBuf, String> {
    let directory = paste_directory()?.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&directory)
        .map_err(|error| format!("create attachment directory: {error}"))?;
    let path = directory.join(name);
    let mut file =
        open_private_file(&path).map_err(|error| format!("create attachment: {error}"))?;
    file.write_all(bytes)
        .map_err(|error| format!("write attachment: {error}"))?;
    Ok(path)
}

#[cfg(test)]
#[path = "pastes_tests.rs"]
mod tests;
