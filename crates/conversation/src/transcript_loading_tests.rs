use futures_lite::future::block_on;

use super::*;

#[test]
fn changed_viewport_retries_with_the_full_document_only_when_needed() {
    let mut requests = Vec::new();
    let result = block_on(load_transcript(
        Some(7),
        false,
        |revision, full| {
            requests.push((revision, full));
            std::future::ready(Ok::<_, ()>(TranscriptRead::Page(8, full)))
        },
        |presentable| presentable.then_some("document"),
    ));
    assert!(matches!(result, Ok(TranscriptRead::Page(8, "document"))));
    assert_eq!(requests, [(Some(7), false), (None, true)]);
}

#[test]
fn current_revision_and_presentable_peer_page_each_take_one_read() {
    for revision in [None, Some(1), Some(2)] {
        let mut reads = 0;
        let result = block_on(load_transcript(
            revision,
            false,
            |cached, full| {
                assert_eq!(cached, revision);
                assert!(!full);
                reads += 1;
                std::future::ready(Ok::<_, ()>(if cached == Some(2) {
                    TranscriptRead::Resident(2)
                } else {
                    TranscriptRead::Page(2, "reply")
                }))
            },
            Some,
        ));
        assert_eq!(reads, 1);
        assert!(match revision {
            Some(2) => matches!(result, Ok(TranscriptRead::Resident(2))),
            _ => matches!(result, Ok(TranscriptRead::Page(2, "reply"))),
        });
    }
}
