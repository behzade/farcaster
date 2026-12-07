use super::*;

#[test]
fn pause_and_resume_do_not_reuse_the_old_transport_or_activity() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path();
    let url = "https://relay.example.com/".parse().unwrap();
    let other = "https://other.example.com/".parse().unwrap();
    let original = RelayControl::active(base).unwrap();
    assert_eq!(status(base, Some(&url)), RelayStatus::Idle);
    original.note_activity(&url);
    assert_eq!(status(base, Some(&url)), RelayStatus::InUse);
    assert_eq!(status(base, Some(&other)), RelayStatus::Idle);

    set_paused(base, true).unwrap();
    assert!(!original.is_current());
    assert!(RelayControl::active(base).is_none());
    assert_eq!(status(base, Some(&url)), RelayStatus::Paused);

    set_paused(base, false).unwrap();
    assert!(!original.is_current());
    assert_eq!(status(base, Some(&url)), RelayStatus::Idle);
    let resumed = RelayControl::active(base).unwrap();
    resumed.note_activity(&url);
    assert_eq!(status(base, Some(&url)), RelayStatus::InUse);
}

#[tokio::test]
async fn pause_wakes_a_listener_using_the_previous_generation() {
    let temp = tempfile::tempdir().unwrap();
    let control = RelayControl::active(temp.path()).unwrap();
    let listener = tokio::spawn(async move { control.changed().await });
    tokio::task::yield_now().await;
    set_paused(temp.path(), true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), listener)
        .await
        .expect("pause did not wake the listener")
        .unwrap();
}
