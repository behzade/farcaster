use super::{Client, Error, MachineSessionId, Request, Response, Transcript, request};
use farcaster_conversation::transcript_loading::{TranscriptRead, load_transcript};
use std::sync::Arc;

pub(super) enum RemoteFailure {
    Rejected(String),
    Connection(Error),
    Unexpected,
}

impl From<Result<Response, Error>> for RemoteFailure {
    fn from(response: Result<Response, Error>) -> Self {
        match response {
            Ok(Response::Rejected(message)) => Self::Rejected(message),
            Err(error) => Self::Connection(error),
            _ => Self::Unexpected,
        }
    }
}

pub(super) async fn read(
    client: &Arc<Client>,
    session: MachineSessionId,
    before: Option<usize>,
    resident: Option<u64>,
) -> Result<TranscriptRead<u64, Transcript>, RemoteFailure> {
    load_transcript(
        resident,
        false,
        |revision, _| async move {
            let response = request(
                client.clone(),
                Request::Transcript {
                    session,
                    before,
                    revision,
                },
            )
            .await;
            match response {
                Ok(Response::Current) if let Some(revision) = revision => {
                    Ok(TranscriptRead::Resident(revision))
                }
                Ok(Response::Transcript { revision, page }) => {
                    Ok(TranscriptRead::Page(revision, page))
                }
                Ok(Response::Rejected(message))
                    if message == "This session is no longer available." =>
                {
                    Ok(TranscriptRead::Missing)
                }
                other => Err(RemoteFailure::from(other)),
            }
        },
        Some,
    )
    .await
}
