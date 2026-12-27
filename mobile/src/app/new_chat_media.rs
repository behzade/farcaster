use super::*;
use crate::app::attachment::{DraftAttachment, Upload};
use crate::platform::android::{self, DictationCapture};
use farcaster_pairing::sessions::{self, FileUpload, ImageAttachment};
use std::path::PathBuf;

impl SessionScreen {
    fn composing_project(&self) -> Option<String> {
        let p = self.new_chat.as_ref()?;
        Some(NewChatProject::Registered(p.options.as_ref()?.project.clone()).key(p.machine))
    }

    pub(super) fn media_path(&self, id: [u8; 16]) -> Option<PathBuf> {
        Some(
            self.checkpoint_path
                .as_ref()?
                .with_file_name("project-drafts")
                .join(sessions::submission_key(id)),
        )
    }

    fn project_attachment_path(&self, key: &str) -> Option<PathBuf> {
        self.media_path(self.project_preferences.get(key)?.upload?)
    }

    pub(super) fn load_project_attachment(&mut self, key: &str) {
        let file = self.project_attachment_path(key);
        if let Some(p) = &mut self.new_chat {
            p.has_recording = self
                .project_preferences
                .get(key)
                .is_some_and(|p| p.recording.is_some());
            p.attachment = None;
            if let Some(file) = file {
                p.attachment = std::fs::read(file)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
                    .and_then(DraftAttachment::load);
                if p.attachment.is_none() {
                    p.error = Some("The saved attachment could not be opened.".into());
                }
            }
        }
    }

    pub(super) fn remove_project_attachment(&mut self, key: &str) {
        if let Some(id) = self
            .project_preferences
            .get_mut(key)
            .and_then(|p| p.upload.take())
            && let Some(file) = self.media_path(id)
        {
            let _ = std::fs::remove_file(file);
        }
        if let Some(p) = &mut self.new_chat {
            p.attachment = None;
        }
        self.save();
    }

    pub(crate) fn toggle_project_attachment_inline(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self
            .composing_project()
            .and_then(|key| self.project_attachment_path(&key))
        else {
            return;
        };
        let Some(picker) = self.new_chat.as_mut() else {
            return;
        };
        if picker.media_busy() || picker.creating {
            return;
        }
        let Some(file) = picker.attachment.as_mut() else {
            return;
        };
        let mut upload = file.upload.clone();
        if upload.toggle_inline() {
            match farcaster_mobile_core::drafts::write(&path, &upload) {
                Ok(()) => file.upload = upload,
                Err(error) => picker.error = Some(error.to_string()),
            }
            cx.notify();
        }
    }

    pub(crate) fn project_attachment(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.composing_project() else {
            return;
        };
        if self
            .project_preferences
            .get(&key)
            .is_some_and(|p| p.upload.is_some())
        {
            self.remove_project_attachment(&key);
            cx.notify();
            return;
        }
        let Ok(id) = sessions::submission_id() else {
            return;
        };
        let Some(file) = self.media_path(id) else {
            return;
        };
        let Some(p) = self
            .new_chat
            .as_mut()
            .filter(|p| !p.media_busy() && !p.creating)
        else {
            return;
        };
        p.media_task = Some(cx.spawn(async move |weak, cx| {
            let picked = android::choose_attachment().await;
            let result = cx
                .background_executor()
                .spawn(async move {
                    let Some((name, bytes)) = picked? else {
                        return Ok(None);
                    };
                    let upload = match name {
                        Some(name) => FileUpload::new(&name, &bytes).map(Upload::File),
                        None => ImageAttachment::jpeg(&bytes).map(Upload::Image),
                    }
                    .ok_or("Could not read the selected attachment.")?;
                    std::fs::create_dir_all(file.parent().ok_or("Missing app storage.")?)
                        .map_err(|e| e.to_string())?;
                    std::fs::write(
                        &file,
                        serde_json::to_vec(&upload).map_err(|e| e.to_string())?,
                    )
                    .map_err(|e| e.to_string())?;
                    Ok::<_, String>(DraftAttachment::load(upload))
                })
                .await;
            let _ = weak.update(cx, |screen, cx| {
                let Some(p) = screen.new_chat.as_mut() else {
                    return;
                };
                p.media_task = None;
                match result {
                    Ok(Some(attachment)) => {
                        p.attachment = Some(attachment);
                        screen.project_preferences.entry(key).or_default().upload = Some(id);
                        screen.save();
                    }
                    Ok(None) => {}
                    Err(e) => p.error = Some(e),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn discard_project_recording(&mut self, cx: &mut Context<Self>) {
        if let Some(key) = self.composing_project()
            && let Some(id) = self
                .project_preferences
                .get_mut(&key)
                .and_then(|p| p.recording.take())
        {
            if let Some(p) = &mut self.new_chat {
                p.has_recording = false;
            }
            self.save();
            if let Some(file) = self.media_path(id) {
                let _ = std::fs::remove_dir_all(file);
            }
            cx.notify();
        }
    }

    pub(crate) fn project_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.composing_project() else {
            return;
        };
        let Some(p) = self.new_chat.as_ref() else {
            return;
        };
        if p.recording {
            android::finish_dictation();
            return;
        }
        if p.media_busy() || p.creating || self.dictation_status.is_some() {
            return;
        }
        let Some(client) = p.client.clone() else {
            return;
        };
        let previous = self.project_preferences.get(&key).and_then(|p| p.recording);
        let Some(id) = previous.or_else(|| sessions::submission_id().ok()) else {
            return;
        };
        let Some(dir) = self.media_path(id) else {
            return;
        };
        let Some(p) = self.new_chat.as_mut() else {
            return;
        };
        let capture = if previous.is_some() && dir.join("0.wav").exists() {
            None
        } else {
            match std::fs::create_dir_all(&dir)
                .map_err(|e| e.to_string())
                .and_then(|_| DictationCapture::start(&dir))
            {
                Ok(c) => Some(c),
                Err(e) => {
                    p.error = Some(e);
                    cx.notify();
                    return;
                }
            }
        };
        p.recording = capture.is_some();
        p.has_recording = true;
        p.error = None;
        self.project_preferences
            .entry(key.clone())
            .or_default()
            .recording = Some(id);
        p.media_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = async {
                if let Some(c) = capture {
                    c.result().await?;
                    let _ = weak.update(cx, |s, cx| {
                        if let Some(p) = &mut s.new_chat {
                            p.recording = false;
                        }
                        cx.notify();
                    });
                }
                let path = dir.clone();
                cx.background_executor()
                    .spawn(async move {
                        let bytes =
                            crate::app::voice::finish_parts(&path).map_err(|e| e.to_string())?;
                        crate::app::voice::transcribe_recording(id, &path, bytes, |message| {
                            let client = client.clone();
                            async move { request(client, message).await.map_err(connection_error) }
                        })
                        .await
                    })
                    .await
            }
            .await;
            let _ = weak.update_in(cx, |screen, window, cx| {
                let Some(p) = screen.new_chat.as_mut() else {
                    return;
                };
                p.media_task = None;
                p.recording = false;
                match result {
                    Ok(text) => {
                        p.has_recording = false;
                        let current = p.input.read(cx).value().to_string();
                        p.input.update(cx, |input, cx| {
                            input.set_value(
                                if current.is_empty() {
                                    text
                                } else {
                                    format!("{current} {text}")
                                },
                                window,
                                cx,
                            )
                        });
                        screen.project_preferences.entry(key).or_default().recording = None;
                        let _ = std::fs::remove_dir_all(dir);
                        screen.save();
                    }
                    Err(e) => p.error = Some(e),
                }
                cx.notify();
            });
        }));
        self.save();
        cx.notify();
    }
}
