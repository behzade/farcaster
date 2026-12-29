use farcaster_conversation::transcript_loading::{TranscriptRead, load_transcript};
use farcaster_pairing::{
    Error,
    sessions::{
        Client, MachineSessionId, Rejection, RemoteRequest as Request, RemoteResponse as Response,
        Row, RowKind, SubmitTarget, Transcript, TranscriptQuery,
    },
};
use std::sync::Arc;

pub fn submission_target(session: MachineSessionId) -> SubmitTarget<MachineSessionId> {
    if session.local < 0 {
        SubmitTarget::Draft(session)
    } else {
        SubmitTarget::Session(session)
    }
}

pub enum RemoteFailure {
    Rejected(Rejection),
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
    last: Option<&Row>,
) -> Result<TranscriptRead<u64, Transcript>, RemoteFailure> {
    load_transcript(
        resident,
        false,
        |revision, _| async move {
            let base = revision.zip(last).filter(|_| before.is_none());
            let response = request(
                client.clone(),
                Request::Transcript {
                    session,
                    query: match (before, revision) {
                        (Some(end), _) => TranscriptQuery::Before(end),
                        (None, Some(revision)) => TranscriptQuery::Refresh {
                            revision,
                            edit_last: base.is_some(),
                        },
                        (None, None) => TranscriptQuery::Latest,
                    },
                },
            )
            .await;
            let (current, mut page) = match response {
                Ok(Response::Current) if let Some(revision) = revision => {
                    return Ok(TranscriptRead::Resident(revision));
                }
                Ok(Response::Transcript { revision, page }) => (revision, page),
                Ok(Response::TranscriptDelta(delta)) if let Some((stamp, row)) = base => {
                    // A stale or unusable base gets one full read without a revision.
                    let Ok(expanded) = delta.expand(stamp, row) else {
                        return Ok(TranscriptRead::Page(stamp, None));
                    };
                    expanded
                }
                Ok(Response::Rejected(Rejection::SessionMissing)) => {
                    return Ok(TranscriptRead::Missing);
                }
                other => return Err(RemoteFailure::from(other)),
            };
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
            // History and retry confirmation both compare against this phone's local key.
            let scope = client.submission_scope(session.local);
            for row in &mut page.rows {
                if row.kind == RowKind::User
                    && let Some(key) = row.submission_id.as_deref()
                    && key.starts_with("mobile-")
                    && let Some(local) = key.strip_suffix(&scope)
                {
                    Arc::make_mut(row).submission_id = Some(local.to_owned());
                }
            }
            Ok(TranscriptRead::Page(current, Some(page)))
        },
        std::convert::identity,
    )
    .await
}

pub async fn request(client: Arc<Client>, message: Request) -> Result<Response, Error> {
    farcaster_pairing::run(async move { client.request(message).await }).await
}
