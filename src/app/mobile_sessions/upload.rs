use super::*;
use crate::app::composer::{
    ComposerFile,
    files::{self, PromptAttachments},
};
use gpui::AppContext as _;

pub(super) enum Submission {
    Incoming(Vec<Upload>),
    Prepared {
        submission_id: String,
        stored: Option<PromptOutcome>,
        prompt: Option<PromptAttachments>,
        expected: Box<Destination>,
    },
}

#[derive(PartialEq)]
pub(super) struct Destination {
    pub(super) target: SubmitTarget<i64>,
    pub(super) project: PathBuf,
    pub(super) trust: (PathBuf, bool),
    pub(super) backend_trust: Option<(PathBuf, bool)>,
    pub(super) harness: Backend,
    pub(super) profile: Option<String>,
    pub(super) draft: Option<(String, bool)>,
    pub(super) session: Option<crate::sessions::SessionTarget>,
}

impl Destination {
    pub(super) fn accepts_new_prompt(&self) -> bool {
        matches!(self.target, SubmitTarget::Session(_))
            || self.draft.as_ref().is_some_and(|(_, editable)| *editable)
    }
}

pub(super) struct Pending {
    pub(super) destination: Destination,
    pub(super) nonce: [u8; 16],
    pub(super) mode: Delivery,
    pub(super) text: String,
    pub(super) files: Vec<Upload>,
}

impl Pending {
    pub(super) fn prepare(
        self,
        device: DeviceId,
    ) -> Result<impl FnOnce(&mut FarcasterApp) -> Work, &'static str> {
        let Self {
            destination,
            nonce,
            mode,
            text,
            files,
        } = self;
        let session_id = match destination.target {
            SubmitTarget::Draft(id) => -id,
            SubmitTarget::Session(id) => id,
        };
        let submission_id = format!(
            "{}{}",
            link::submission_key(nonce),
            link::submission_scope(device, session_id)
        );
        let stored = persistence::shared()
            .and_then(|store| store.prompt_submission_outcome(session_id, &submission_id))
            .unwrap_or_else(|error| {
                zlog::warn!("Check mobile submission: {error}");
                Some(PromptOutcome::DeliveryUnknown)
            });
        // A promoted draft may replay a receipt, but a fresh request cannot
        // start it again. Leave its attachments untouched in that case.
        let dispatch = match stored {
            None => destination.accepts_new_prompt(),
            Some(outcome) => outcome == PromptOutcome::RejectedBeforeAcceptance,
        };
        let prompt = if dispatch && !files.is_empty() {
            Some(prepare(&text, files)?)
        } else {
            None
        };
        Ok(move |app: &mut FarcasterApp| {
            app.prepare_mobile_submission(
                destination.target,
                (device, nonce),
                mode,
                text,
                Submission::Prepared {
                    submission_id,
                    stored,
                    prompt,
                    expected: Box::new(destination),
                },
            )
        })
    }

    pub(super) fn start(
        self,
        device: DeviceId,
        origin: RequestOrigin,
        cx: &mut Context<FarcasterApp>,
    ) -> Work {
        let task = cx.background_spawn(async move { self.prepare(device) });
        let (reply, result) = async_channel::bounded(1);
        cx.spawn(async move |weak, cx| {
            let submit = match task.await {
                Ok(prepared) => prepared,
                Err(error) => {
                    let _ = reply.try_send(reject(error));
                    return;
                }
            };
            let Ok(work) = weak.update(cx, |app, _| {
                let Ok(base) = directory() else {
                    return Work::Ready(reject("Could not read the desktop pairing."));
                };
                if let Err(error) = origin.authorize(&base, device) {
                    return Work::Ready(reject(error));
                }
                submit(app)
            }) else {
                return;
            };
            let response = cx.background_executor().spawn(work.finish()).await;
            let _ = reply.try_send(response);
        })
        .detach();
        Work::Launch(result)
    }
}

fn prepare(text: &str, attachments: Vec<Upload>) -> Result<PromptAttachments, &'static str> {
    let mut files = Vec::with_capacity(attachments.len());
    for attachment in attachments {
        let inline = attachment.inline();
        let (name, bytes) = match &attachment {
            Upload::Image(image) => {
                let bytes = image.bytes();
                let reader = image::ImageReader::with_format(
                    io::Cursor::new(bytes),
                    image::ImageFormat::Jpeg,
                );
                if !reader.into_dimensions().is_ok_and(|(width, height)| {
                    (1..=2048).contains(&width) && (1..=2048).contains(&height)
                }) {
                    return Err("The phone sent an invalid image.");
                }
                ("image.jpeg".to_owned(), bytes)
            }
            Upload::File(file) => (format!("upload-{}", file.name()), file.bytes()),
        };
        let mut file = ComposerFile::store(&name, bytes)
            .map_err(|_| "Could not save the file on the paired device.")?;
        file.inline = inline;
        files.push(file);
    }
    files::prepare(text, None, &files)
        .map_err(|_| "Could not attach the files on the paired device.")
}

#[cfg(test)]
#[path = "upload_tests.rs"]
mod tests;
