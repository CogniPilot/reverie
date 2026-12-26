use super::*;
use http_body_util::Empty;
use hyper::body::{Body, Frame};
use std::{
    pin::Pin,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Poll},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};

mod terminal;

/// A body that yields each chunk it is sent, so a test can hold a response open.
struct Chunks(mpsc::Receiver<Bytes>);
impl Body for Chunks {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0
            .poll_recv(context)
            .map(|chunk| chunk.map(|chunk| Ok(Frame::data(chunk))))
    }
}

type ConsoleBody = UnsyncBoxBody<Bytes, Infallible>;

fn text(body: &str) -> Response<ConsoleBody> {
    Response::new(Full::new(Bytes::from(body.to_owned())).boxed_unsync())
}

/// A console that answers each request with its path and body, streams `/stream` until the
/// test sends its chunks, and accepts an upgrade on `/ws` by echoing five bytes.
async fn console(
    stream: DuplexStream,
    served: Arc<AtomicUsize>,
    chunks: Arc<Mutex<Option<mpsc::Receiver<Bytes>>>>,
) {
    let service = service_fn(move |mut request: Request<Incoming>| {
        let (served, chunks) = (served.clone(), chunks.clone());
        async move {
            served.fetch_add(1, Ordering::SeqCst);
            let path = request.uri().path().to_owned();
            if path == "/ws" {
                let upgrade = hyper::upgrade::on(&mut request);
                tokio::spawn(echo_five(upgrade));
                let mut reply = Response::new(Empty::<Bytes>::new().boxed_unsync());
                *reply.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
                let headers = reply.headers_mut();
                headers.insert(
                    header::CONNECTION,
                    header::HeaderValue::from_static("upgrade"),
                );
                headers.insert(header::UPGRADE, header::HeaderValue::from_static("echo"));
                return Ok::<_, Infallible>(reply);
            }
            if path == "/stream" {
                let receiver = chunks.lock().await.take().expect("one stream");
                return Ok(Response::new(Chunks(receiver).boxed_unsync()));
            }
            let body = request
                .into_body()
                .collect()
                .await
                .expect("body")
                .to_bytes();
            Ok(text(&format!(
                "console {path} {}",
                String::from_utf8_lossy(&body)
            )))
        }
    });
    let _ = server::Builder::new()
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades()
        .await;
}

/// The console side of an accepted upgrade: echo five bytes.
async fn echo_five(upgrade: hyper::upgrade::OnUpgrade) {
    let mut io = TokioIo::new(upgrade.await.expect("console upgrade"));
    let mut buffer = [0; 5];
    io.read_exact(&mut buffer).await.expect("tunnel read");
    io.write_all(&buffer).await.expect("tunnel write");
}

struct Harness {
    sender: client::SendRequest<Full<Bytes>>,
    served: Arc<AtomicUsize>,
    chunks: mpsc::Sender<Bytes>,
}

/// A client connected to a relay whose claimed requests are those under `/native`.
async fn harness() -> Harness {
    let (user, front) = duplex(RELAY_BUFFER);
    let (here, there) = duplex(RELAY_BUFFER);
    let served = Arc::new(AtomicUsize::new(0));
    let (chunks, receiver) = mpsc::channel(4);
    tokio::spawn(console(
        there,
        served.clone(),
        Arc::new(Mutex::new(Some(receiver))),
    ));
    tokio::spawn(relay(
        front,
        here,
        |request: Request<Incoming>| async move {
            if request.uri().path().starts_with("/native") {
                let mut reply =
                    Response::new(Full::new(Bytes::from_static(b"rust")).boxed_unsync());
                *reply.status_mut() = StatusCode::CREATED;
                Answer::Native(reply)
            } else {
                Answer::Console(request)
            }
        },
    ));
    let (sender, connection) = client::Builder::new()
        .handshake(TokioIo::new(user))
        .await
        .expect("client handshake");
    tokio::spawn(connection.with_upgrades());
    Harness {
        sender,
        served,
        chunks,
    }
}

fn request(method: Method, path: &str, body: &'static str) -> Request<Full<Bytes>> {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, "localhost")
        .body(Full::new(Bytes::from_static(body.as_bytes())))
        .expect("request")
}

async fn body(response: Response<Incoming>) -> String {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    String::from_utf8(bytes.to_vec()).expect("text")
}

#[tokio::test]
async fn unclaimed_requests_reach_the_console_over_one_kept_connection() {
    let mut harness = harness().await;
    for (path, sent) in [("/api/one", "a"), ("/api/two", "bc")] {
        harness.sender.ready().await.expect("ready");
        let response = harness
            .sender
            .send_request(request(Method::POST, path, sent))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(body(response).await, format!("console {path} {sent}"));
    }
    assert_eq!(harness.served.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn claimed_requests_are_answered_here_between_console_requests() {
    let mut harness = harness().await;
    let response = harness
        .sender
        .send_request(request(Method::GET, "/native/x", ""))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(body(response).await, "rust");
    harness.sender.ready().await.expect("ready");
    let response = harness
        .sender
        .send_request(request(Method::GET, "/after", ""))
        .await
        .expect("response");
    assert_eq!(body(response).await, "console /after ");
    assert_eq!(harness.served.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_console_stream_is_relayed_as_it_arrives() {
    let mut harness = harness().await;
    let response = harness
        .sender
        .send_request(request(Method::GET, "/stream", ""))
        .await
        .expect("response headers before any chunk");
    let mut stream = response.into_body();
    harness
        .chunks
        .send(Bytes::from_static(b"first"))
        .await
        .expect("chunk");
    let frame = stream.frame().await.expect("frame").expect("data");
    assert_eq!(
        frame.into_data().expect("data"),
        Bytes::from_static(b"first")
    );
    harness
        .chunks
        .send(Bytes::from_static(b"second"))
        .await
        .expect("chunk");
    let frame = stream.frame().await.expect("frame").expect("data");
    assert_eq!(
        frame.into_data().expect("data"),
        Bytes::from_static(b"second")
    );
}

#[tokio::test]
async fn an_upgrade_the_console_accepts_joins_both_connections() {
    let mut harness = harness().await;
    let upgrade = Request::builder()
        .uri("/ws")
        .header(header::HOST, "localhost")
        .header(header::CONNECTION, "upgrade")
        .header(header::UPGRADE, "echo")
        .body(Full::new(Bytes::new()))
        .expect("request");
    let response = harness
        .sender
        .send_request(upgrade)
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
    let mut tunnel = TokioIo::new(hyper::upgrade::on(response).await.expect("client upgrade"));
    tunnel.write_all(b"hello").await.expect("write");
    let mut echoed = [0; 5];
    tunnel.read_exact(&mut echoed).await.expect("echo");
    assert_eq!(&echoed, b"hello");
}

#[tokio::test]
async fn a_closed_console_is_a_bad_gateway() {
    let (user, front) = duplex(RELAY_BUFFER);
    let (here, there) = duplex(RELAY_BUFFER);
    drop(there);
    tokio::spawn(relay(front, here, |request| async move {
        Answer::Console(request)
    }));
    let (mut sender, connection) = client::Builder::new()
        .handshake(TokioIo::new(user))
        .await
        .expect("client handshake");
    tokio::spawn(connection);
    let response = sender
        .send_request(request(Method::GET, "/api/x", ""))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(response.headers()[header::CONNECTION], "close");
}

#[test]
fn a_pattern_star_stands_for_one_non_empty_segment() {
    assert!(matches(
        "/api/chatrooms/*/messages",
        "/api/chatrooms/r1/messages"
    ));
    assert!(!matches(
        "/api/chatrooms/*/messages",
        "/api/chatrooms//messages"
    ));
    assert!(!matches(
        "/api/chatrooms/*/messages",
        "/api/chatrooms/r1/messages/m"
    ));
    assert!(!matches("/api/chatrooms/*", "/api/chatrooms"));
    assert!(matches("/api/experts", "/api/experts"));
}

#[test]
fn the_paired_host_rule_is_the_consoles() {
    let policy = HostPolicy::new("0.0.0.0", "localhost, 127.0.0.1,reverie,.example.org");
    for host in [
        "localhost",
        "127.0.0.1",
        "[::1]",
        "10.1.2.3",
        "reverie",
        "office.example.ts.net",
        "example.org",
        "a.example.org",
        "host.docker.internal",
        "0.0.0.0",
    ] {
        assert!(policy.matches(host), "{host}");
    }
    for host in [
        "evil.com",
        "reverie.evil.com",
        "ts.net.evil.com",
        "notexample.org",
    ] {
        assert!(!policy.matches(host), "{host}");
    }
}

#[test]
fn listed_routes_are_claimed_only_for_their_method_and_shape() {
    let every = Some(Claim::Every);
    assert_eq!(
        claim(&Method::GET, "/api/input-identity"),
        Some(Claim::BrowserCookie)
    );
    assert_eq!(claim(&Method::POST, "/api/input-identity"), None);
    assert_eq!(
        claim(&Method::GET, "/api/company/employees/e1/journal"),
        every
    );
    assert_eq!(claim(&Method::GET, "/api/plans/allocations"), every);
    assert_eq!(claim(&Method::POST, "/api/plans/allocations"), None);
    assert_eq!(claim(&Method::GET, "/api/company/employees//journal"), None);
    assert_eq!(
        claim(&Method::GET, "/api/company/employees/e1/journal/x"),
        None
    );
    assert_eq!(claim(&Method::GET, "/api/plans"), None);
}

#[test]
fn the_owners_chat_reads_are_claimed_and_chat_writes_are_not() {
    let owner = Some(Claim::Owner);
    for path in [
        "/api/chatrooms/search",
        "/api/chatrooms/retired",
        "/api/chatrooms/phone-status",
        "/api/chatrooms/r1/history/m1",
        "/api/chatrooms/r1/emotes",
        "/api/chatrooms/r1/emotes/wave/image",
        "/api/chatrooms/r1/files/f1",
    ] {
        assert_eq!(claim(&Method::GET, path), owner, "{path}");
    }
    for (method, path) in [
        (Method::POST, "/api/chatrooms/r1/messages"),
        (Method::POST, "/api/chatrooms/r1/files"),
        (Method::GET, "/api/chatrooms"),
        (Method::GET, "/api/chatrooms/r1"),
        (Method::PUT, "/api/chatrooms/phone-status/s1"),
    ] {
        assert_eq!(claim(&method, path), None, "{method} {path}");
    }
}

#[test]
fn the_expert_template_and_hiring_setting_routes_are_claimed_for_every_caller() {
    let every = Some(Claim::Every);
    let permission = "/api/company/employees/e1/hiring-permission";
    for (method, path) in [
        (Method::GET, "/api/experts"),
        (Method::GET, "/api/experts/alpha"),
        (Method::PUT, "/api/experts/alpha"),
        (Method::DELETE, "/api/experts/alpha"),
        (Method::PUT, "/api/experts-settings"),
        (Method::PATCH, "/api/experts-settings/hiring-limits"),
        (Method::GET, permission),
        (Method::PUT, permission),
    ] {
        assert_eq!(claim(&method, path), every, "{method} {path}");
        // Every claimed path is one the Office's expert routes take.
        assert!(
            super::super::experts::Route::at(&method, path).is_some(),
            "{method} {path}"
        );
    }
    // Hiring, hire requests, retiring and their lists stay with the console.
    for (method, path) in [
        (Method::POST, "/api/experts/alpha/hire"),
        (Method::POST, "/api/experts/alpha/retire"),
        (Method::POST, "/api/experts/alpha/hire-requests"),
        (Method::GET, "/api/experts-hire-requests"),
        (Method::POST, "/api/experts-hire-requests/r1/approve"),
        (Method::POST, "/api/experts-hire-requests/r1/decline"),
        (Method::POST, "/api/experts-hire-requests/r1/withdraw"),
        (Method::POST, "/api/experts"),
        (Method::POST, "/api/experts/alpha"),
        (Method::PATCH, "/api/experts/alpha"),
        (Method::GET, "/api/experts/"),
        (Method::GET, "/api/experts/alpha/hires"),
        (Method::GET, "/api/experts-settings"),
        (Method::PUT, "/api/experts-settings/hiring-limits"),
        (Method::POST, permission),
        (Method::DELETE, permission),
        (Method::GET, "/api/company/employees//hiring-permission"),
        (Method::GET, "/api/company/employees/e1/hiring-permission/x"),
    ] {
        assert_eq!(claim(&method, path), None, "{method} {path}");
    }
}

#[test]
fn the_board_is_claimed_for_every_caller_except_the_two_live_views() {
    use super::super::board::{Route, WriteRoute};
    let every = Some(Claim::Every);
    let reads = [
        "/api/board/identity",
        "/api/board/issue-context",
        "/api/board/waiting",
        "/api/board/issues",
        "/api/board/issues/i-1",
        "/api/board/decisions/d-1",
        "/api/board/milestones",
        "/api/board/wins",
        "/api/board/blockers",
        "/api/board/marks",
        "/api/board/agents/employee-1",
        "/api/board/polls/room/message/note",
    ];
    for path in reads {
        assert_eq!(claim(&Method::GET, path), every, "GET {path}");
        // Every claimed path is one the Office's Board takes, and not as an owner-only view.
        let uri: hyper::Uri = path.parse().unwrap();
        let route = Route::at(&Method::GET, &uri);
        assert!(route.is_some_and(|route| !route.owner_view()), "GET {path}");
    }
    let writes = [
        (Method::POST, "/api/board/issues"),
        (Method::PATCH, "/api/board/issues/i-1"),
        (Method::POST, "/api/board/issues/i-1/track"),
        (Method::POST, "/api/board/milestones"),
        (Method::PATCH, "/api/board/milestones/m-1"),
        (Method::POST, "/api/board/wins"),
        (Method::POST, "/api/board/blockers"),
        (Method::POST, "/api/board/blockers/b-1/clear"),
        (Method::PUT, "/api/board/marks"),
        (Method::POST, "/api/board/decisions"),
        (Method::PATCH, "/api/board/decisions/d-1"),
        (Method::POST, "/api/board/decisions/d-1/choose"),
        (Method::POST, "/api/board/decisions/d-1/clear"),
        (Method::PUT, "/api/board/agents/employee-1"),
        (Method::PUT, "/api/board/polls/room/message/note"),
        (Method::POST, "/api/board/import"),
    ];
    for (method, path) in writes {
        assert_eq!(claim(&method, path), every, "{method} {path}");
        let uri: hyper::Uri = path.parse().unwrap();
        assert!(WriteRoute::at(&method, &uri).is_some(), "{method} {path}");
    }
    // The Board view and the capabilities need the console's live terminals, plan rows and
    // CLI command list. Nothing else under the Board is claimed either.
    for (method, path) in [
        (Method::GET, "/api/board"),
        (Method::GET, "/api/board/capabilities"),
        (Method::GET, "/api/board/"),
        (Method::GET, "/api/board/issues/i-1/track"),
        (Method::GET, "/api/board/import"),
        (Method::DELETE, "/api/board/issues/i-1"),
        (Method::POST, "/api/board/issues/i-1"),
        (Method::POST, "/api/board/marks"),
        (Method::POST, "/api/board/decisions/d-1"),
        (Method::POST, "/api/board/agents/employee-1"),
        (Method::GET, "/api/board/polls/room/note"),
        (Method::GET, "/board"),
    ] {
        assert_eq!(claim(&method, path), None, "{method} {path}");
    }
}

#[test]
fn sign_in_and_account_routes_are_claimed_for_every_caller() {
    let every = Some(Claim::Every);
    for path in ["/api/office/me", "/api/owner/status", "/api/owner/devices"] {
        assert_eq!(claim(&Method::GET, path), every, "{path}");
        assert_eq!(claim(&Method::POST, path), None, "{path}");
    }
    for path in [
        "/api/owner/setup",
        "/api/owner/login",
        "/api/owner/login/second-factor",
        "/api/owner/password",
        "/api/owner/logout",
        "/api/owner/logout-everywhere",
        "/api/owner/2fa/start",
        "/api/owner/2fa/confirm",
        "/api/owner/2fa/disable",
        "/api/owner/recovery-codes",
    ] {
        assert_eq!(claim(&Method::POST, path), every, "{path}");
        assert_eq!(claim(&Method::GET, path), None, "{path}");
        // Each claimed route has a handler and a place in the console's access lists.
        let route = account_routes::Route::at(&Method::POST, path).expect(path);
        assert_eq!((route.method(), route.pattern()), ("POST", path));
    }
    assert_eq!(claim(&Method::DELETE, "/api/owner/devices/d1"), every);
    assert_eq!(claim(&Method::DELETE, "/api/owner/devices"), None);
    assert_eq!(claim(&Method::DELETE, "/api/owner/devices/d1/x"), None);
    assert_eq!(claim(&Method::PUT, "/api/office/me"), None);
    // The sign-in pages and their script stay with the console.
    for path in [
        "/owner/login",
        "/owner/setup",
        "/owner/account",
        "/owner/owner.js",
    ] {
        assert_eq!(claim(&Method::GET, path), None, "{path}");
    }
}

#[test]
fn plan_sign_ins_are_claimed_for_every_caller() {
    for (method, path) in [
        (Method::POST, "/api/plans/accounts/anthropic-default/login"),
        (Method::POST, "/api/plans/login-all"),
        (Method::GET, "/api/plans/logins/login-1"),
        (Method::POST, "/api/plans/logins/login-1/code"),
        (Method::DELETE, "/api/plans/logins/login-1"),
    ] {
        assert_eq!(claim(&method, path), Some(Claim::Every), "{method} {path}");
        // Every claimed sign-in route has a handler in the Office.
        assert!(
            super::super::plan_logins::Route::at(&method, path).is_some(),
            "{method} {path}"
        );
    }
    // The Plans page itself, the suggestion and the plan moves stay with the console: they read
    // its quota reader, its live sessions and its move executor.
    for (method, path) in [
        (Method::GET, "/api/plans"),
        (Method::GET, "/api/plans/move-impact"),
        (Method::POST, "/api/plans/suggest"),
        (Method::GET, "/api/plans/login-all"),
        (Method::PUT, "/api/plans/logins/login-1"),
        (Method::POST, "/api/plans/logins/login-1"),
        (Method::POST, "/api/plans/moves/recent"),
        (Method::POST, "/api/plans/moves/preview"),
        (Method::POST, "/api/plans/moves/force"),
        (Method::POST, "/api/plans/moves/move-1/status"),
        (Method::POST, "/api/plans/moves/move-1/resolve"),
        (Method::POST, "/api/plans/moves/move-1/cancel"),
        (Method::POST, "/api/plans/moves/move-1/abandon"),
        (Method::POST, "/api/plans/moves/move-1/close-restored"),
        // So does the account catalogue: the console's CLI registry and live sessions decide
        // what it lists and what may be removed.
        (Method::GET, "/api/subscription-profiles"),
        (Method::POST, "/api/subscription-profiles"),
        (Method::PATCH, "/api/subscription-profiles/openai-1"),
        (Method::DELETE, "/api/subscription-profiles/openai-1"),
        (Method::GET, "/api/subscription-profiles/usage"),
    ] {
        assert_eq!(claim(&method, path), None, "{method} {path}");
    }
}

#[test]
fn terminal_management_is_claimed_for_every_caller() {
    for (method, path) in [
        (Method::GET, "/api/mux-sessions"),
        (Method::POST, "/api/mux-sessions/reconcile"),
        (Method::POST, "/api/mux-sessions/stats/start"),
        (Method::POST, "/api/mux-sessions/stats/stop"),
        (Method::DELETE, "/api/mux-sessions/session-1"),
        // The console's router read any one segment as the session id.
        (Method::DELETE, "/api/mux-sessions/reconcile"),
    ] {
        assert_eq!(claim(&method, path), Some(Claim::Every), "{method} {path}");
        // Every claimed terminal route has a handler in the Office.
        assert!(
            super::super::mux::Manage::at(&method, path).is_some(),
            "{method} {path}"
        );
    }
    for (method, path) in [
        (Method::DELETE, "/api/mux-sessions"),
        (Method::DELETE, "/api/mux-sessions/stats/start"),
        (Method::POST, "/api/mux-sessions"),
        (Method::GET, "/api/mux-sessions/reconcile"),
        (Method::GET, "/api/mux-sessions/stats/start"),
        (Method::POST, "/api/mux-sessions/stats"),
    ] {
        assert_eq!(claim(&method, path), None, "{method} {path}");
        assert!(
            super::super::mux::Manage::at(&method, path).is_none(),
            "{method} {path}"
        );
    }
}

#[test]
fn the_paired_front_claims_only_the_input_hold_routes() {
    let hold = "/api/sessions/session-1/input-hold";
    assert_eq!(claim(&Method::GET, hold), Some(Claim::Every));
    assert_eq!(claim(&Method::POST, hold), Some(Claim::Every));
    assert_eq!(claim(&Method::DELETE, hold), None);
    assert_eq!(claim(&Method::POST, "/api/sessions/session-1/input"), None);
}
