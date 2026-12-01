use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn saves_return_while_disk_is_blocked_then_flush_in_order_and_retry_failures() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("checkpoint");
    let (release, blocked) = mpsc::channel();
    let (started, writing) = mpsc::channel();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let writes = observed.clone();
    let file = path.clone();
    let ui = std::thread::current().id();
    let writer = StateWriter::new(move |value: &u8| {
        assert_ne!(ui, std::thread::current().id());
        writes.lock().unwrap().push(*value);
        if *value == 1 {
            started.send(()).unwrap();
            blocked.recv().unwrap();
        }
        std::fs::write(&file, [*value])
    });
    let _first = writer.save(1);
    writing
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    let _second = writer.save(2);
    let flush = writer.flush();
    assert!(!path.exists());
    release.send(()).unwrap();
    let runtime = farcaster_pairing::runtime().unwrap();
    runtime.block_on(flush.wait()).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), [2]);
    assert_eq!(*observed.lock().unwrap(), [1, 2]);

    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(runtime.block_on(writer.save(3).wait()).is_err());
    std::fs::remove_dir(&path).unwrap();
    runtime.block_on(writer.flush().wait()).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), [3]);
}
