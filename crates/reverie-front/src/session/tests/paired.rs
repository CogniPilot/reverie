//! The paired front answers a claimed route itself and relays any other request to the console.
use super::*;
use std::os::unix::fs::DirBuilderExt;

/// A private data root, as an installed Office has, removed with the fixture.
struct Root(std::path::PathBuf);
impl Root {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("rvp-{}-{nanos}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .unwrap();
        Self(path.canonicalize().unwrap())
    }
    fn inputs(&self) -> PairedInputs {
        self.inputs_with(
            Default::default(),
            Default::default(),
            crate::owner_identity::Gate::from_environment(),
        )
    }
    fn inputs_with(
        &self,
        sessions: crate::owner_sessions::SessionRegistry,
        streams: OwnerStreams,
        setup: crate::owner_identity::Gate,
    ) -> PairedInputs {
        PairedInputs {
            root: self.0.clone(),
            sessions,
            streams,
            setup,
            input_owner: std::sync::Arc::new(
                reverie_store::terminal_receipts::InputOwner::acquire(&self.0).unwrap(),
            ),
            terminals: reverie_application::office_terminals::OfficeTerminals::installed(),
        }
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn paired(root: &Root) -> Harness {
    paired_with(root.inputs(), OwnerStreams::default())
}

/// A session whose paired Office and connection table share `streams`, as the supervisor
/// gives both the same custody of browser connections.
fn paired_with(inputs: PairedInputs, streams: OwnerStreams) -> Harness {
    let (socket, peer) = UnixStream::pair().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    peer.set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let channel = Channel::start(socket).unwrap();
    let mut state = State::new(NonZeroU64::new(1).unwrap(), 4, 4 * 64 * 1024).unwrap();
    state.paired_inputs = Some(inputs);
    state.owner_streams = streams;
    let (signals, rx) = watch::channel(None);
    let task = tokio::spawn(run_bounded(channel, state, rx));
    Harness {
        peer: Peer(peer),
        signals,
        task,
    }
}

async fn reply_text(client: &mut tokio::net::TcpStream) -> String {
    let mut reply = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        let read = tokio::time::timeout(Duration::from_secs(10), client.read(&mut buffer))
            .await
            .expect("reply in time")
            .unwrap();
        if read == 0 {
            break;
        }
        reply.extend_from_slice(&buffer[..read]);
        let text = String::from_utf8_lossy(&reply);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if body.len() >= length {
                break;
            }
        }
    }
    String::from_utf8(reply).unwrap()
}

#[test]
fn a_claimed_route_is_answered_in_rust_and_another_reaches_the_console() {
    runtime().block_on(qualify_paired());
}
async fn qualify_paired() {
    let root = Root::new();
    let h = paired(&root);
    let port = h.peer.bind(Listener::Main).await;
    h.peer.send(0, Body::ServiceReady).await;
    let (id, mut client) = h.peer.open(port, Listener::Main).await;

    // A claimed route with no browser session is refused by Rust; the console sees no bytes.
    client
        .write_all(b"GET /api/plans/allocations HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let refused = reply_text(&mut client).await;
    assert!(refused.starts_with("HTTP/1.1 401"), "{refused}");

    // Any other request is relayed to the console as the bytes of an HTTP request.
    client
        .write_all(b"GET /api/elsewhere HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    h.peer.send(id, Body::Credit(64 * 1024)).await;
    let mut relayed = Vec::new();
    while !relayed.ends_with(b"\r\n\r\n") {
        match h.peer.non_credit().await.body {
            Body::Data(bytes) => relayed.extend_from_slice(&bytes),
            other => panic!("console request: {other:?}"),
        }
    }
    let relayed = String::from_utf8(relayed).unwrap();
    assert!(
        relayed.starts_with("GET /api/elsewhere HTTP/1.1\r\n"),
        "{relayed}"
    );
    assert!(
        relayed.to_ascii_lowercase().contains("host: localhost"),
        "{relayed}"
    );
    let answer = b"HTTP/1.1 200 OK\r\ncontent-length: 7\r\n\r\nconsole".to_vec();
    let answered = answer.len() as u64;
    h.peer.send(id, Body::Data(answer)).await;
    let reply = reply_text(&mut client).await;
    assert!(reply.starts_with("HTTP/1.1 200 OK"), "{reply}");
    assert!(reply.ends_with("console"), "{reply}");
    loop {
        if h.peer.non_credit().await.body == Body::Written(answered) {
            break;
        }
    }
    drop(client);
    drop(h);
}

fn header_value<'a>(reply: &'a str, name: &str) -> &'a str {
    reply
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case(name).then_some(value.trim())
        })
        .unwrap_or_else(|| panic!("{name} in {reply}"))
}

#[test]
fn signing_out_in_rust_closes_the_stream_the_console_serves_for_that_browser() {
    runtime().block_on(qualify_sign_out());
}
async fn qualify_sign_out() {
    let root = Root::new();
    let sessions = crate::owner_sessions::SessionRegistry::default();
    let streams = OwnerStreams::default();
    let inputs = root.inputs_with(
        sessions.clone(),
        streams.clone(),
        crate::owner_identity::Gate::open(),
    );
    let h = paired_with(inputs, streams.clone());
    let port = h.peer.bind(Listener::Main).await;
    h.peer.send(0, Body::ServiceReady).await;

    // The browser claims the installation. Rust answers; the console sees no bytes.
    let (_, mut browser) = h.peer.open(port, Listener::Main).await;
    let setup = r#"{"username":"keeper","password":"Synthetic-fixture-71!Harbor","confirmation":"Synthetic-fixture-71!Harbor"}"#;
    let request = format!(
        "POST /api/owner/setup HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{setup}",
        setup.len()
    );
    browser.write_all(request.as_bytes()).await.unwrap();
    let claimed = reply_text(&mut browser).await;
    assert!(claimed.starts_with("HTTP/1.1 200"), "{claimed}");
    let cookie = header_value(&claimed, "set-cookie")
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let token = cookie.strip_prefix("reverie_owner=").expect("a session");

    // The console serves that browser an event stream on a second connection and binds the
    // connection to the browser's session, as its session lane does.
    let (stream_id, mut stream) = h.peer.open(port, Listener::Main).await;
    let events = format!("GET /api/events HTTP/1.1\r\nHost: localhost\r\nCookie: {cookie}\r\n\r\n");
    stream.write_all(events.as_bytes()).await.unwrap();
    h.peer.send(stream_id, Body::Credit(64 * 1024)).await;
    // The console may answer once it has the request and the front has granted it credit.
    let (mut relayed, mut granted) = (Vec::new(), false);
    while !(granted && relayed.ends_with(b"\r\n\r\n")) {
        let frame = h.peer.receive().await;
        match frame.body {
            Body::Data(bytes) => relayed.extend_from_slice(&bytes),
            Body::Credit(_) => granted |= frame.id == stream_id,
            other => panic!("console request: {other:?}"),
        }
    }
    let ticket = sessions
        .lock()
        .await
        .browser(token, crate::owner_identity::now_ms())
        .expect("a live session");
    assert!(streams.bind(stream_id, ticket, true).is_some());
    let head =
        b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n5\r\nfirst\r\n";
    h.peer.send(stream_id, Body::Data(head.to_vec())).await;
    let mut seen = Vec::new();
    let mut buffer = [0; 1024];
    while !String::from_utf8_lossy(&seen).contains("first") {
        let read = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buffer))
            .await
            .expect("the stream starts")
            .unwrap();
        assert_ne!(read, 0, "the stream is open");
        seen.extend_from_slice(&buffer[..read]);
    }

    // The browser signs out. Rust answers, and the front ends the stream's connection.
    let out = format!(
        "POST /api/owner/logout HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost\r\n\
         Cookie: {cookie}\r\nContent-Length: 0\r\n\r\n"
    );
    browser.write_all(out.as_bytes()).await.unwrap();
    let signed_out = reply_text(&mut browser).await;
    assert!(signed_out.starts_with("HTTP/1.1 200"), "{signed_out}");
    assert!(signed_out.contains(r#""signedOut":true"#), "{signed_out}");
    loop {
        let frame = h.peer.non_credit().await;
        if frame.id == stream_id && matches!(frame.body, Body::Abort(_)) {
            break;
        }
    }
    let ended = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match stream.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    })
    .await;
    assert!(ended.is_ok(), "the browser's stream stayed open");
    drop(browser);
    drop(h);
}
