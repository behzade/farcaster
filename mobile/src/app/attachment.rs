use std::sync::Arc;

pub(super) use farcaster_mobile_core::Upload;
#[cfg(target_os = "android")]
use farcaster_pairing::sessions::{FileUpload, ImageAttachment};
use gpui::{Context, Image, ImageFormat};

use super::SessionScreen;
use farcaster_pairing::sessions::MachineSessionId;

pub(crate) struct DraftAttachment {
    pub(super) upload: Upload,
    pub(crate) preview: Option<Arc<Image>>,
    can_inline: bool,
}

impl DraftAttachment {
    pub(crate) fn file_name(&self) -> Option<&str> {
        match &self.upload {
            Upload::Image(_) => None,
            Upload::File(file) => Some(file.name()),
        }
    }

    pub(crate) fn inline(&self) -> Option<bool> {
        self.can_inline.then(|| self.upload.inline())
    }

    pub(super) fn load(upload: Upload) -> Option<Self> {
        let preview = match &upload {
            Upload::Image(image) => Some(Arc::new(Image::from_bytes(
                ImageFormat::Jpeg,
                image.bytes().to_vec(),
            ))),
            Upload::File(_) => None,
        };
        Some(Self {
            can_inline: upload.can_inline(),
            upload,
            preview,
        })
    }
}

// Android's IME API retains a long for each input connection. Hand it an
// opaque token for a specific composer so delayed callbacks keep their owner.
#[cfg(any(target_os = "android", test))]
#[derive(Default)]
pub(super) struct KeyboardTarget {
    current: Option<(i64, MachineSessionId)>,
}

#[cfg(any(target_os = "android", test))]
impl KeyboardTarget {
    pub(super) fn set(&mut self, key: Option<MachineSessionId>) -> i64 {
        use std::sync::atomic::{AtomicI64, Ordering};
        static NEXT: AtomicI64 = AtomicI64::new(1);
        if self.current.map(|(_, k)| k) != key {
            self.current = key.map(|k| (NEXT.fetch_add(1, Ordering::Relaxed), k));
        }
        self.current.map_or(0, |(t, _)| t)
    }

    pub(super) fn resolve(&self, token: i64) -> Option<MachineSessionId> {
        self.current.filter(|(t, _)| *t == token).map(|(_, k)| k)
    }
}

impl SessionScreen {
    pub(super) fn refresh_keyboard_target(&mut self) {
        #[cfg(target_os = "android")]
        {
            let key = self.remote_selected_key().filter(|_| self.composer_focused);
            if self.composer_focused
                && self
                    .keyboard_target
                    .current
                    .is_some_and(|(_, old)| Some(old) != key)
            {
                // Retire ordinary text edits queued by the previous input connection too.
                crate::platform::android::reset_composer_ime();
            }
            crate::platform::android::set_composer_image_target(self.keyboard_target.set(key));
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) fn receive_keyboard_image(
        &mut self,
        token: i64,
        result: crate::platform::android::AttachmentResult,
        cx: &mut Context<Self>,
    ) {
        if let Some(key) = self.keyboard_target.resolve(token) {
            self.receive_attachment(key, result, cx);
        }
    }

    pub(crate) fn choose_attachment(&mut self, session: MachineSessionId, cx: &mut Context<Self>) {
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
        session: MachineSessionId,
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

    pub(crate) fn toggle_attachment_inline(
        &mut self,
        session: MachineSessionId,
        cx: &mut Context<Self>,
    ) {
        if self.remote.selected.as_ref().map(|selected| selected.id) == Some(session)
            && let Some(file) = &mut self.draft_attachment
            && file.upload.toggle_inline()
        {
            self.save_draft_attachment();
            cx.notify();
        }
    }

    pub(crate) fn remove_attachment(&mut self, session: MachineSessionId, cx: &mut Context<Self>) {
        if self.remote.selected.as_ref().map(|selected| selected.id) == Some(session) {
            self.draft_attachment = None;
            self.save_draft_attachment();
            cx.notify();
        }
    }
}
