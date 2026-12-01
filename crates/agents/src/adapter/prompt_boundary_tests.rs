use super::*;
use std::time::Instant;

pub(in crate::adapter) fn request(url: &str, session: &str) -> thread::JoinHandle<String> {
    let url = url::Url::parse(url).expect("boundary URL");
    let body = serde_json::json!({"session_id":session}).to_string();
    thread::spawn(move || {
        let mut stream =
            TcpStream::connect(("127.0.0.1", url.port().expect("port"))).expect("connect hook");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("read timeout");
        write!(
            stream,
            "POST {} HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
            url.path(),
            body.len()
        )
        .expect("write hook");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("read release");
        response
    })
}

pub(in crate::adapter) fn receive(gate: &PromptBoundary) -> Boundary {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(boundary) = gate.poll() {
            return boundary;
        }
        assert!(Instant::now() < deadline, "hook did not reach gate");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn nonblocking_connection_waits_for_request_bytes() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let mut client = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
    let (stream, _) = listener.accept().expect("accept");
    stream.set_nonblocking(true).expect("nonblocking stream");

    let writer = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        let body = r#"{"session_id":"parent"}"#;
        write!(
            client,
            "POST /hook HTTP/1.1\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
    });
    let boundary = read_boundary(stream, "/hook").expect("read delayed request");
    writer.join().expect("writer thread").expect("send request");
    assert_eq!(boundary.session_id, "parent");
}

#[test]
fn partial_request_expires_while_body_bytes_keep_arriving() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let mut client = TcpStream::connect(listener.local_addr().expect("address")).expect("connect");
    let (stream, _) = listener.accept().expect("accept");
    let body = r#"{"session_id":"parent"}"#;
    let padding = 15;
    write!(
        client,
        "POST /hook HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        body.len() + padding
    )
    .expect("send headers");
    let writer = thread::spawn(move || {
        for _ in 0..padding {
            thread::sleep(Duration::from_millis(100));
            if client.write_all(b" ").is_err() {
                return;
            }
        }
        let _ = client.write_all(body.as_bytes());
    });
    let boundary = read_boundary(stream, "/hook");
    writer.join().expect("writer thread");
    assert!(
        boundary.is_none(),
        "request exceeded its total read deadline"
    );
}

#[test]
fn empty_boundary_returns_without_owner_polling() {
    let gate = PromptBoundary::new(None).expect("gate");
    let response = request(&gate.url, "parent").join().expect("request thread");
    assert!(response.ends_with("{}"));
    assert!(gate.poll().is_none());
}

#[test]
fn enabled_boundary_waits_for_explicit_release() {
    let gate = PromptBoundary::new(None).expect("gate");
    gate.enable(true);
    let response = request(&gate.url, "parent");
    let boundary = receive(&gate);
    assert_eq!(boundary.session_id, "parent");
    assert!(!response.is_finished());
    boundary.release(true);
    assert!(
        response
            .join()
            .expect("request thread")
            .contains("\"continue\":false")
    );
}

#[test]
fn closing_gate_releases_unclaimed_hooks() {
    let mut gate = PromptBoundary::new(None).expect("gate");
    gate.enable(true);
    let response = request(&gate.url, "parent");
    let boundary = receive(&gate);
    let (sender, incoming) = mpsc::sync_channel(1);
    sender.send(boundary).expect("requeue hook");
    gate.incoming = incoming;
    assert!(!response.is_finished());
    drop(gate);
    assert!(response.join().expect("request thread").ends_with("{}"));
}
