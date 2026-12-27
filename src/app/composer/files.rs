use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

use gpui::{Image, ImageFormat};

use crate::{
    agents::contract::attachments::PromptFiles,
    app::{attachment::IMAGE_PREVIEW_BYTES, paths},
    protocol::PromptImage,
    storage::{ComposerAttachment, attachments},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Preview {
    Loading,
    Image(Arc<Image>),
    Text {
        lines: usize,
    },
    Binary,
    Missing {
        error: String,
        original: Box<ComposerAttachment>,
    },
}

/// Files from one paste, drop or picker selection share an ID. A later paste
/// gets a new ID even when it points to the same snapshot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ComposerFile {
    pub(super) selection_id: uuid::Uuid,
    pub path: PathBuf,
    pub preview: Preview,
    pub byte_len: usize,
    pub inline: bool,
}

pub(in crate::app) fn directory() -> Result<PathBuf, String> {
    Ok(paths::data_dir()?.join("attachments"))
}

fn file_len(path: &Path) -> Result<u64, String> {
    let root = directory()?;
    if path.starts_with(&root) {
        return attachments::snapshot_len(&root, path).ok_or_else(|| {
            format!(
                "{} is missing or changed. Reattach the file.",
                path.display()
            )
        });
    }
    // Older drafts keep text files in the original pastes directory.
    let metadata = path
        .symlink_metadata()
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{} is not a regular file", path.display()));
    }
    Ok(metadata.len())
}

impl Preview {
    fn from_bytes(bytes: Vec<u8>) -> Self {
        if let Some(format) = image::guess_format(&bytes)
            .ok()
            .and_then(|format| ImageFormat::from_mime_type(format.to_mime_type()))
        {
            Self::Image(Arc::new(Image::from_bytes(format, bytes)))
        } else if !bytes.contains(&0)
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            Self::Text {
                lines: text.lines().count().max(1),
            }
        } else {
            Self::Binary
        }
    }
}

impl ComposerFile {
    pub(super) fn new(path: PathBuf, byte_len: usize, preview: Preview) -> Self {
        Self {
            selection_id: uuid::Uuid::new_v4(),
            path,
            byte_len,
            preview,
            inline: false,
        }
    }

    pub(in crate::app) fn import(path: &Path) -> Result<Self, String> {
        if !path.is_file() {
            return Err(format!("{} is not a regular file", path.display()));
        }
        let source = File::open(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let name = path
            .file_name()
            .ok_or("File has no name")?
            .to_string_lossy();
        Self::store(&name, source)
    }

    pub(in crate::app) fn store(name: &str, data: impl Read) -> Result<Self, String> {
        let path = attachments::store(&directory()?, name, data)
            .map_err(|error| format!("Cannot attach {name}: {error}"))?;
        Self::from_path(path)
    }

    pub(in crate::app) fn from_path(path: PathBuf) -> Result<Self, String> {
        let len = file_len(&path)?;
        let preview = if len > IMAGE_PREVIEW_BYTES {
            Preview::Binary
        } else {
            Preview::from_bytes(
                fs::read(&path).map_err(|error| format!("{}: {error}", path.display()))?,
            )
        };
        Ok(Self::new(path, len as usize, preview))
    }

    pub(super) fn from_image(image: Image) -> Result<Self, String> {
        let image = crate::app::ui::images::normalized(Arc::new(image));
        let extension = image
            .format()
            .mime_type()
            .trim_start_matches("image/")
            .trim_end_matches("+xml");
        let path = attachments::store(&directory()?, &format!("image.{extension}"), image.bytes())
            .map_err(|error| format!("Cannot attach image: {error}"))?;
        Ok(Self::new(path, image.bytes().len(), Preview::Image(image)))
    }

    fn from_prompt(prompt: &PromptImage) -> Result<Self, String> {
        let format = ImageFormat::from_mime_type(&prompt.mime_type)
            .ok_or_else(|| format!("Unsupported image type: {}", prompt.mime_type))?;
        Self::from_image(Image::from_bytes(format, prompt.bytes()?))
    }

    pub(super) fn restore(saved: &ComposerAttachment) -> Self {
        let (loaded, path, inline) = match saved {
            ComposerAttachment::Image(image) => {
                (Self::from_prompt(image), image.path.as_ref(), false)
            }
            ComposerAttachment::File { path, inline } => {
                (Self::from_path(path.clone()), Some(path), *inline)
            }
        };
        let mut file = loaded.unwrap_or_else(|error| {
            Self::new(
                path.cloned().unwrap_or_else(|| "Image".into()),
                0,
                Preview::Missing {
                    error,
                    original: Box::new(saved.clone()),
                },
            )
        });
        file.inline = inline;
        file
    }

    pub(super) fn saved(&self) -> Option<ComposerAttachment> {
        match &self.preview {
            Preview::Loading => None,
            Preview::Missing { original, .. } => Some(original.as_ref().clone()),
            _ => Some(ComposerAttachment::File {
                path: self.path.clone(),
                inline: self.inline,
            }),
        }
    }

    pub(in crate::app) fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    pub(in crate::app) fn can_inline(&self) -> bool {
        matches!(self.preview, Preview::Image(_) | Preview::Text { .. })
    }

    pub(in crate::app) fn image(&self) -> Option<&Arc<Image>> {
        match &self.preview {
            Preview::Image(image) => Some(image),
            _ => None,
        }
    }

    fn prompt_path(&self, name: &str) -> Result<&str, String> {
        let path = self
            .path
            .to_str()
            .ok_or("Cannot represent the attachment path as text")?;
        if !self.path.is_absolute()
            || path.contains(['\n', '\r', '<', '>'])
            || name.contains(['[', ']'])
        {
            return Err(format!(
                "Cannot include the path for {name}. Reattach the file."
            ));
        }
        if file_len(&self.path)? != self.byte_len as u64 {
            return Err(format!("{name} is missing or changed. Reattach the file."));
        }
        Ok(path)
    }
}

pub(in crate::app) struct PromptAttachments {
    pub message: String,
    pub images: Vec<PromptImage>,
    pub display: Option<String>,
}

/// The runtime and every backend receive only the links unless a user chose
/// inline delivery. Keep inline text in the existing form understood by ACP.
pub(in crate::app) fn prepare(
    text: &str,
    display: Option<&str>,
    files: &[ComposerFile],
) -> Result<PromptAttachments, String> {
    let mut images = Vec::new();
    let mut links = PromptFiles::default();
    for file in files {
        let media_type = match &file.preview {
            Preview::Loading => return Err("Wait for the attachments to finish copying.".into()),
            Preview::Missing { error, .. } => return Err(error.clone()),
            Preview::Image(image) => image.format().mime_type(),
            Preview::Text { .. } => "text/plain",
            Preview::Binary => "application/octet-stream",
        };
        let name = file.name();
        let path = file.prompt_path(&name)?;
        match (&file.preview, file.inline) {
            (_, false) => links.push_reference(&name, path, media_type, file.byte_len),
            (Preview::Image(_), true) => {
                images.push(PromptImage::from_file(file.path.clone(), media_type.into()))
            }
            (Preview::Text { .. }, true) => {
                let body = fs::read_to_string(&file.path)
                    .map_err(|error| format!("Cannot read {name}: {error}"))?;
                links.push_text(&name, path, &body);
            }
            _ => return Err(format!("{name} cannot be sent inline.")),
        }
    }
    Ok(PromptAttachments {
        message: links.message(text),
        images,
        display: display.map(|caption| links.summary(caption)),
    })
}
