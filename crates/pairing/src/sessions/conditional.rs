use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use super::{
    DeviceId, Error, RemoteRequest, RemoteResponse, Response, encode_response, fingerprint,
    wire::decode_remote,
};

// Hash the actual frame so the two ends never have to agree on a serializer
// or compressor version. The desktop still authorizes and executes every read.
fn revision(frame: &[u8]) -> u64 {
    u64::from_le_bytes(fingerprint(blake3::hash(frame)))
}

pub(super) fn encode(response: &Response, previous: Option<u64>) -> Vec<u8> {
    let frame = encode_response(response);
    if matches!(
        response,
        Response::Catalog { .. } | Response::ComposerDraft(_)
    ) && previous.is_some_and(|old| old == revision(&frame))
    {
        return encode_response(&Response::Current);
    }
    frame
}

#[derive(PartialEq)]
enum Key {
    Catalog { query: String, offset: usize },
    Draft(i64),
}

struct Entry {
    key: Key,
    revision: u64,
    frame: Arc<[u8]>,
}

// Each Client belongs to one authenticated desktop. Keep at most 1 MiB
// of reply frames in memory, never on disk.
#[derive(Default)]
pub(super) struct Cache(Mutex<VecDeque<Entry>>);

pub(super) struct Read {
    key: Key,
    // Keep this request's exact baseline even if another refresh wins a race.
    previous: Option<Arc<[u8]>>,
}

impl Cache {
    pub(super) fn prepare(&self, request: &mut RemoteRequest) -> Option<Read> {
        let (key, stamp) = match request {
            RemoteRequest::Catalog {
                query,
                offset,
                revision,
            } => (
                Key::Catalog {
                    query: query.clone(),
                    offset: *offset,
                },
                revision,
            ),
            RemoteRequest::ReadDraft { session, revision } => (Key::Draft(session.local), revision),
            _ => return None,
        };
        *stamp = None;
        let mut entries = self.0.lock().ok()?;
        let previous = entries
            .iter()
            .position(|entry| entry.key == key)
            .and_then(|i| entries.remove(i))
            .map(|entry| {
                *stamp = Some(entry.revision);
                let frame = entry.frame.clone();
                entries.push_front(entry);
                frame
            });
        Some(Read { key, previous })
    }

    pub(super) fn decode(
        &self,
        machine: DeviceId,
        read: Read,
        frame: Vec<u8>,
    ) -> Result<RemoteResponse, Error> {
        let response = decode_remote(machine, &frame)?;
        if matches!(response, RemoteResponse::Current) {
            return decode_remote(machine, read.previous.as_deref().ok_or(Error::Protocol)?);
        }
        let cacheable = match (&read.key, &response) {
            (Key::Catalog { .. }, RemoteResponse::Catalog { .. }) => true,
            (Key::Draft(_), RemoteResponse::ComposerDraft(draft)) => !draft.text.is_empty(),
            _ => return Ok(response),
        };
        if let Ok(mut entries) = self.0.lock() {
            entries.retain(|entry| entry.key != read.key);
            if cacheable && frame.len() <= 256 * 1024 {
                entries.push_front(Entry {
                    key: read.key,
                    revision: revision(&frame),
                    frame: frame.into(),
                });
                entries.truncate(4);
            }
        }
        Ok(response)
    }
}

#[cfg(test)]
#[path = "conditional_tests.rs"]
mod tests;
