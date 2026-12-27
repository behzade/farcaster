use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use gpui::{AppContext as _, ClipboardEntry, Context, Window};

use super::{
    ComposerFile, ComposerState, FarcasterApp, files::Preview, sessions::ComposerSessions,
};

const MAX_INLINE_PASTE_CHARACTERS: usize = 1000;

enum Import {
    Paths(Vec<PathBuf>),
    Images(Vec<gpui::Image>),
    Paste(String),
}

impl Import {
    fn from_clipboard(item: gpui::ClipboardItem) -> Option<Self> {
        let mut paths = Vec::new();
        let mut images = Vec::new();
        let mut text = String::new();
        for entry in item.into_entries() {
            match entry {
                ClipboardEntry::ExternalPaths(files) => paths.extend(files.0),
                ClipboardEntry::Image(image) if !image.bytes().is_empty() => images.push(image),
                ClipboardEntry::String(part) => text.push_str(part.text()),
                _ => {}
            }
        }
        // A single clipboard item can offer both the original file and a preview.
        if !paths.is_empty() {
            Some(Self::Paths(paths))
        } else if !images.is_empty() {
            Some(Self::Images(images))
        } else {
            long_paste(&text).map(Self::Paste)
        }
    }

    fn label(&self) -> PathBuf {
        match self {
            Self::Paths(paths) if paths.len() == 1 => paths[0].clone(),
            Self::Paths(paths) => format!("{} files", paths.len()).into(),
            Self::Images(images) if images.len() == 1 => "Image".into(),
            Self::Images(images) => format!("{} images", images.len()).into(),
            Self::Paste(_) => "Pasted text".into(),
        }
    }

    fn load(self) -> Vec<Result<ComposerFile, String>> {
        match self {
            Self::Paths(paths) => paths
                .iter()
                .map(|path| ComposerFile::import(path))
                .collect(),
            Self::Images(images) => images.into_iter().map(ComposerFile::from_image).collect(),
            Self::Paste(text) => vec![ComposerFile::store("pasted-text.txt", text.as_bytes())],
        }
    }
}

#[derive(Default)]
pub(in crate::app) struct AttachmentSelection(HashSet<uuid::Uuid>);

impl AttachmentSelection {
    pub(in crate::app) fn current(app: &FarcasterApp) -> Self {
        Self(
            app.current_composer_files()
                .iter()
                .map(|file| file.selection_id)
                .collect(),
        )
    }

    pub(in crate::app) fn take(
        self,
        composer: &mut ComposerState,
        buffer: &str,
    ) -> Vec<ComposerFile> {
        let Some(items) = composer.files.get_mut(buffer) else {
            return Vec::new();
        };
        let selected = items
            .extract_if(.., |file| self.0.contains(&file.selection_id))
            .collect();
        if items.is_empty() {
            composer.files.remove(buffer);
        }
        selected
    }
}

impl FarcasterApp {
    pub(in crate::app) fn current_composer_files(&self) -> &[ComposerFile] {
        self.composer
            .files
            .get(self.composer.sessions.current_buffer())
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(crate) fn has_composer_attachments(&self) -> bool {
        !self.current_composer_files().is_empty()
    }

    pub(in crate::app) fn save_composer_attachments(&mut self, target: &str) {
        if self.composer.sessions.current_buffer() == target && self.has_composer_attachments() {
            self.engage_current_draft();
        }
        let mut pending = self
            .composer
            .pending_submissions
            .values()
            .filter(|pending| pending.submitted_target == target)
            .collect::<Vec<_>>();
        pending.sort_by_key(|pending| pending.submitted_at);
        let files = pending
            .into_iter()
            .flat_map(|pending| &pending.files)
            .chain(self.composer.files.get(target).into_iter().flatten())
            .filter_map(ComposerFile::saved)
            .collect();
        self.composer.sessions.set_attachments(target, files);
    }

    fn attachments_changed(&mut self, target: &str, cx: &mut Context<Self>) {
        if self.composer.files.get(target).is_some_and(Vec::is_empty) {
            self.composer.files.remove(target);
        }
        self.save_composer_attachments(target);
        self.notify_composer(cx);
    }

    pub(in crate::app) fn remove_composer_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let target = self.composer.sessions.current_buffer().to_owned();
        if let Some(files) = self.composer.files.get_mut(&target)
            && index < files.len()
        {
            files.remove(index);
            self.attachments_changed(&target, cx);
        }
    }

    pub(in crate::app) fn toggle_composer_inline(&mut self, index: usize, cx: &mut Context<Self>) {
        let target = self.composer.sessions.current_buffer().to_owned();
        if let Some(file) = self
            .composer
            .files
            .get_mut(&target)
            .and_then(|files| files.get_mut(index))
            && file.can_inline()
        {
            file.inline = !file.inline;
            self.attachments_changed(&target, cx);
        }
    }

    pub(in crate::app) fn open_composer_file(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = self.current_composer_files();
        let Some(file) = files.get(index) else { return };
        match &file.preview {
            Preview::Loading => {}
            Preview::Image(_) => {
                let position = files[..index]
                    .iter()
                    .filter_map(ComposerFile::image)
                    .count();
                let gallery = files
                    .iter()
                    .filter_map(ComposerFile::image)
                    .cloned()
                    .collect();
                self.open_image_gallery(gallery, position, window, cx);
            }
            Preview::Text { .. } => self.open_file_editor(file.path.clone(), window, cx),
            Preview::Binary => self.open_transcript_file(file.path.clone(), None, window, cx),
            Preview::Missing { error, .. } => {
                self.notify_workspace_error("Attachment", error.clone(), cx)
            }
        }
    }

    pub(in crate::app) fn paste_composer_attachment(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(source) = cx.read_from_clipboard().and_then(Import::from_clipboard) else {
            return false;
        };
        self.import_files(source, window, cx);
        true
    }

    pub(in crate::app) fn choose_composer_attachments(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = self.composer.sessions.current_buffer().to_owned();
        let selected = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = selected.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.composer.sessions.current_buffer() == target {
                    this.attach_composer_paths(paths, window, cx);
                }
            });
        })
        .detach();
    }

    pub(in crate::app) fn attach_composer_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !paths.is_empty() {
            self.import_files(Import::Paths(paths), window, cx);
            self.composer.focus.focus(window, cx);
        }
    }

    fn import_files(&mut self, source: Import, window: &mut Window, cx: &mut Context<Self>) {
        // The placeholder preserves order, follows a promoted draft, and
        // lets removal or session deletion cancel a pending import.
        let placeholder = ComposerFile::new(source.label(), 0, Preview::Loading);
        let id = placeholder.selection_id;
        self.composer
            .files
            .entry(self.composer.sessions.current_buffer().to_owned())
            .or_default()
            .push(placeholder);
        self.engage_current_draft();
        self.notify_composer(cx);
        cx.spawn_in(window, async move |this, cx| {
            let files = cx.background_spawn(async move { source.load() }).await;
            let _ = this.update_in(cx, |this, _, cx| {
                this.finish_import(id, files, cx);
            });
        })
        .detach();
    }

    fn finish_import(
        &mut self,
        selection_id: uuid::Uuid,
        files: Vec<Result<ComposerFile, String>>,
        cx: &mut Context<Self>,
    ) {
        let Some((target, items, index)) =
            self.composer.files.iter_mut().find_map(|(target, items)| {
                let index = items
                    .iter()
                    .position(|file| file.selection_id == selection_id)?;
                Some((target.clone(), items, index))
            })
        else {
            return;
        };
        let mut errors = Vec::new();
        // Voice recording may have captured the selection while it was loading.
        let loaded = files.into_iter().filter_map(|result| match result {
            Ok(file) => Some(ComposerFile {
                selection_id,
                ..file
            }),
            Err(error) => {
                errors.push(error);
                None
            }
        });
        items.splice(index..=index, loaded);
        self.attachments_changed(&target, cx);
        if !errors.is_empty() {
            self.notify_workspace_error("Attachments", errors.join("\n"), cx);
        }
    }
}

fn long_paste(text: &str) -> Option<String> {
    if text.len() <= MAX_INLINE_PASTE_CHARACTERS {
        return None;
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    normalized
        .chars()
        .nth(MAX_INLINE_PASTE_CHARACTERS)
        .map(|_| normalized)
}

pub(in crate::app) fn restore(sessions: &ComposerSessions) -> HashMap<String, Vec<ComposerFile>> {
    sessions
        .saved_attachments()
        .map(|(target, attachments)| {
            (
                target.clone(),
                attachments.iter().map(ComposerFile::restore).collect(),
            )
        })
        .collect()
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
