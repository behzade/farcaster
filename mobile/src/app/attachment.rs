use std::sync::Arc;

use farcaster_pairing::sessions::{FileUpload, ImageAttachment};
use gpui::{Context, Image, ImageFormat};
use serde::{Deserialize, Serialize};

use super::SessionScreen;

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub(super) enum Upload {
    Image(ImageAttachment),
    File(FileUpload),
}

pub(crate) struct DraftAttachment {
    pub(super) upload: Upload,
    pub(crate) preview: Option<Arc<Image>>,
}

impl DraftAttachment {
    pub(crate) fn file_name(&self) -> Option<&str> {
        match &self.upload {
            Upload::Image(_) => None,
            Upload::File(file) => Some(file.name()),
        }
    }

    pub(super) fn load(upload: Upload) -> Option<Self> {
        let preview = match &upload {
            Upload::Image(image) => Some(Arc::new(Image::from_bytes(
                ImageFormat::Jpeg,
                image.bytes()?,
            ))),
            Upload::File(_) => None,
        };
        Some(Self { upload, preview })
    }
}

impl SessionScreen {
    pub(crate) fn choose_attachment(&mut self, session: i64, cx: &mut Context<Self>) {
        #[cfg(target_os = "android")]
        {
            if self.attachment_task.is_some()
                || self.remote.selected.as_ref().map(|selected| selected.id) != Some(session)
            {
                return;
            }
            self.attachment_task = Some(cx.spawn(async move |weak, cx| {
                let result = crate::platform::android::choose_attachment().await;
                let _ = weak.update(cx, |screen, cx| {
                    screen.attachment_task = None;
                    screen.receive_attachment(session, result, cx);
                });
            }));
        }
        #[cfg(not(target_os = "android"))]
        let _ = (session, cx);
    }

    #[cfg(target_os = "android")]
    pub(crate) fn receive_attachment(
        &mut self,
        session: i64,
        result: crate::platform::android::AttachmentResult,
        cx: &mut Context<Self>,
    ) {
        if self.remote.selected.as_ref().map(|selected| selected.id) != Some(session) {
            return;
        }
        match result {
            Ok(Some((name, bytes))) => {
                let upload = if let Some(name) = name {
                    FileUpload::new(&name, &bytes).map(Upload::File)
                } else {
                    ImageAttachment::jpeg(&bytes).map(Upload::Image)
                };
                if let Some(attachment) = upload.and_then(DraftAttachment::load) {
                    self.draft_attachment = Some(attachment);
                    self.remote.submission_error = None;
                    self.save_draft_attachment();
                } else {
                    self.remote.submission_error =
                        Some((session, "Could not read this attachment.".into()));
                }
            }
            Ok(None) => return,
            Err(error) => self.remote.submission_error = Some((session, error)),
        }
        cx.notify();
    }

    pub(crate) fn remove_attachment(&mut self, session: i64, cx: &mut Context<Self>) {
        if self.remote.selected.as_ref().map(|selected| selected.id) == Some(session) {
            self.draft_attachment = None;
            self.save_draft_attachment();
            cx.notify();
        }
    }
}
