use super::super::{DraftEdit, MachineSessionId, SidebarCounts, decode_response};
use super::*;
use crate::DeviceKey;

#[test]
fn conditional_catalogs_reuse_only_the_requested_page() {
    let machine = DeviceKey::generate().public();
    let cache = Cache::default();
    let read = |query: &str, offset| {
        let mut request = RemoteRequest::catalog(query.to_owned(), offset);
        let read = cache.prepare(&mut request).expect("catalog read");
        (read, request.requested_revision())
    };
    let mut response = Response::Catalog {
        sessions: vec![],
        counts: SidebarCounts::default(),
        machine_name: "Desk".into(),
    };
    let (first, stamp) = read("", 0);
    assert!(stamp.is_none());
    cache
        .decode(machine, first, encode(&response, stamp))
        .expect("seed");
    for (query, offset) in [("find", 0), ("", 100)] {
        assert!(read(query, offset).1.is_none());
    }
    let (pending, revision) = read("", 0);
    let unchanged = encode(&response, revision);
    assert!(matches!(decode_response(&unchanged), Ok(Response::Current)));
    let (later, revision) = read("", 0);
    let Response::Catalog { counts, .. } = &mut response else {
        unreachable!()
    };
    counts.active = 1;
    assert!(matches!(
        cache.decode(machine, later, encode(&response, revision)),
        Ok(RemoteResponse::Catalog {
            counts: SidebarCounts { active: 1, .. },
            ..
        })
    ));
    assert!(matches!(
        cache.decode(machine, pending, unchanged),
        Ok(RemoteResponse::Catalog {
            counts: SidebarCounts { active: 0, .. },
            ..
        })
    ));
    let (missing, _) = read("missing", 0);
    assert!(matches!(
        cache.decode(machine, missing, encode_response(&Response::Current)),
        Err(Error::Protocol)
    ));
}

#[test]
fn conditional_draft_reads_never_hide_writes_conflicts_or_errors() {
    let machine = DeviceKey::generate().public();
    let cache = Cache::default();
    let read = |session| {
        let mut request = RemoteRequest::ReadDraft {
            session: MachineSessionId::new(machine, session),
            revision: None,
        };
        let read = cache.prepare(&mut request).expect("draft read");
        (read, request.requested_revision())
    };
    let draft = |text: &str| DraftEdit {
        revision: "a".into(),
        text: text.into(),
    };
    let response = Response::ComposerDraft(draft("desktop text"));
    let (first, stamp) = read(9);
    assert!(stamp.is_none());
    cache
        .decode(machine, first, encode_response(&response))
        .expect("seed draft");
    assert!(read(8).1.is_none());
    let (next, stamp) = read(9);
    let frame = encode(&response, stamp);
    assert!(matches!(decode_response(&frame), Ok(Response::Current)));
    assert!(
        matches!(cache.decode(machine, next, frame), Ok(RemoteResponse::ComposerDraft(draft)) if draft.text == "desktop text")
    );
    // A conflicting edit can return the exact same draft that the phone already has.
    let mut write = RemoteRequest::WriteDraft {
        session: MachineSessionId::new(machine, 9),
        change: draft("phone edit"),
    };
    assert!(cache.prepare(&mut write).is_none());
    assert!(write.requested_revision().is_none());
    let (next, stamp) = read(9);
    let frame = encode(&Response::Rejected("gone".into()), stamp);
    assert!(matches!(
        cache.decode(machine, next, frame),
        Ok(RemoteResponse::Rejected(_))
    ));
    let (next, stamp) = read(9);
    let frame = encode(&Response::ComposerDraft(draft("")), stamp);
    assert!(
        matches!(cache.decode(machine, next, frame), Ok(RemoteResponse::ComposerDraft(draft)) if draft.text.is_empty())
    );
    assert!(read(9).1.is_none());
}
