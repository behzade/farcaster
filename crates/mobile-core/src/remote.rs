use farcaster_conversation::transcript_loading::{TranscriptRead, load_transcript};
use farcaster_pairing::{
    Error,
    sessions::{
        Client, MachineSessionId, RemoteRequest as Request, RemoteResponse as Response, Transcript,
    },
};
use std::sync::Arc;

pub enum RemoteFailure {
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

pub async fn read(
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
                Ok(Response::Transcript {
                    revision: current,
                    page,
                }) => {
                    let end = before.unwrap_or(page.total);
                    let Some(start) = end.checked_sub(page.rows.len()) else {
                        return Err(RemoteFailure::Unexpected);
                    };
                    if end > page.total
                        || page.first > start
                        || end - page.first > farcaster_pairing::sessions::TRANSCRIPT_PAGE_SIZE
                        || (page.first != start && (before.is_some() || revision.is_none()))
                        || !page
                            .rows
                            .iter()
                            .zip(start..)
                            .all(|(row, index)| row.index == index as u64)
                    {
                        return Err(RemoteFailure::Unexpected);
                    }
                    Ok(TranscriptRead::Page(current, page))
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

pub async fn request(client: Arc<Client>, message: Request) -> Result<Response, Error> {
    farcaster_pairing::run(async move { client.request(message).await }).await
}
