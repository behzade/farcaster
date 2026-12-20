use std::sync::Arc;

use farcaster_conversation::TranscriptItem;
use farcaster_pairing::sessions::Row;

pub(super) use farcaster_mobile_core::remote::{RemoteFailure, read};

pub(super) fn item(row: Arc<Row>) -> Arc<TranscriptItem> {
    Arc::new(Arc::unwrap_or_clone(row).into())
}
