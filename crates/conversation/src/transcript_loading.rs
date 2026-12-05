//! Open a transcript from a revision-aware source.

pub enum TranscriptRead<R, P> {
    Resident(R),
    Page(R, P),
    Missing,
}

impl<R: Copy, P> TranscriptRead<R, P> {
    pub fn revision(&self) -> Option<R> {
        match self {
            Self::Resident(revision) | Self::Page(revision, _) => Some(*revision),
            Self::Missing => None,
        }
    }
}

/// Try the requested viewport. If it cannot be presented, read the full document
/// without a cached revision so the source must return the rows.
pub async fn load_transcript<R, Raw, P, E, F>(
    resident: Option<R>,
    mut full: bool,
    mut fetch: impl FnMut(Option<R>, bool) -> F,
    prepare: impl Fn(Raw) -> Option<P>,
) -> Result<TranscriptRead<R, P>, E>
where
    F: Future<Output = Result<TranscriptRead<R, Raw>, E>>,
{
    let mut revision = resident;
    loop {
        match fetch(revision.take(), full).await? {
            TranscriptRead::Resident(stamp) => return Ok(TranscriptRead::Resident(stamp)),
            TranscriptRead::Missing => return Ok(TranscriptRead::Missing),
            TranscriptRead::Page(stamp, raw) => {
                if let Some(page) = prepare(raw) {
                    return Ok(TranscriptRead::Page(stamp, page));
                }
                if full {
                    return Ok(TranscriptRead::Missing);
                }
                full = true;
            }
        }
    }
}

#[cfg(test)]
#[path = "transcript_loading_tests.rs"]
mod tests;
