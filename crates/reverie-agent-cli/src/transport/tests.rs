use super::*;
use crate::{
    api::Method,
    context::Password,
    fixture::{Office, Run, http_json, json, serve},
    json::{Lookup, object, string},
};
use std::cell::{Cell, RefCell};

fn laptop(url: &str) -> Context {
    Context {
        api_url: url.to_owned(),
        self_id: "session-1".into(),
        auth: None,
        worker_identity: Some("laptop-credential".into()),
    }
}

fn console(url: &str) -> Context {
    Context {
        api_url: url.to_owned(),
        self_id: "session-1".into(),
        auth: Some(Password {
            username: "admin".into(),
            password: "pass word".into(),
        }),
        worker_identity: None,
    }
}

fn raw(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut reply = format!("HTTP/1.1 {status}\r\nConnection: close\r\n").into_bytes();
    for (name, value) in headers {
        reply.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    reply.extend_from_slice(b"\r\n");
    reply.extend_from_slice(body);
    reply
}

#[test]
fn writes_a_query_as_url_search_params_does() {
    let mut request = Request::get("/api/chat/messages");
    request.query = vec![
        ("room".into(), "general chat".into()),
        ("q".into(), "a&b=c/d~\u{e9}".into()),
    ];
    assert_eq!(
        target(&request),
        "/api/chat/messages?room=general+chat&q=a%26b%3Dc%2Fd%7E%C3%A9"
    );
    request.path = "/api/x?already=1".into();
    assert!(target(&request).starts_with("/api/x?already=1&room="));
    assert_eq!(
        encode_component("a b/c~(d)'!*\u{e9}"),
        "a%20b%2Fc~(d)'!*%C3%A9"
    );
}

#[test]
fn a_laptop_credential_is_sent_alone_and_a_password_only_without_one() {
    let sent = headers(&laptop("http://office"), &Request::get("/api/board"))
        .ok()
        .unwrap();
    assert_eq!(
        sent,
        [
            ("Accept".to_owned(), "application/json".to_owned()),
            (
                "X-Reverie-Parent-Session".to_owned(),
                "session-1".to_owned()
            ),
            (
                "x-reverie-worker-identity".to_owned(),
                "laptop-credential".to_owned()
            ),
        ]
    );
    let sent = headers(&console("http://office"), &Request::get("/api/board"))
        .ok()
        .unwrap();
    assert_eq!(
        sent[2],
        (
            "Authorization".to_owned(),
            "Basic YWRtaW46cGFzcyB3b3Jk".to_owned()
        )
    );
    let mut mixed = laptop("http://office");
    mixed.auth = console("").auth;
    let error = headers(&mixed, &Request::get("/api/board")).err().unwrap();
    assert_eq!(error.0, "Worker and human credentials cannot be mixed");
    let mut octets = Request::post("/api/x");
    octets.headers = vec![("accept", "application/octet-stream".into())];
    let sent = headers(&console("http://office"), &octets).ok().unwrap();
    assert_eq!(sent.len(), 3);
    assert_eq!(
        sent[2],
        ("accept".to_owned(), "application/octet-stream".to_owned())
    );
}

#[test]
fn refuses_to_carry_a_laptop_credential_elsewhere_before_connecting() {
    let unreachable = "http://127.0.0.1:1";
    for path in [
        "//example.org/x",
        "/\\example.org",
        "https://example.org/x",
        "api/board",
        "",
    ] {
        let error = Http
            .request(&laptop(unreachable), &Request::get(path))
            .err()
            .unwrap();
        assert_eq!(
            error.0, "Worker credential target or header override refused",
            "{path:?}"
        );
        let error = Http
            .request(&console(unreachable), &Request::get(path))
            .err()
            .unwrap();
        assert_eq!(error.0, "Invalid URL", "{path:?}");
    }
    for name in [
        "Authorization",
        "x-reverie-worker-identity",
        "X-Reverie-Parent-Session",
        "Cookie",
        "X-Reverie-Service-Token",
    ] {
        let mut request = Request::get("/api/board");
        request.headers = vec![(name, "forged".into())];
        let error = Http.request(&laptop(unreachable), &request).err().unwrap();
        assert_eq!(
            error.0, "Worker credential target or header override refused",
            "{name}"
        );
    }
    let zero = Request::get("/api/board").bounded(0, 1000);
    assert_eq!(
        Http.request(&console(unreachable), &zero).err().unwrap().0,
        "invalid bounded download request"
    );
}

#[test]
fn sends_one_json_request_and_reads_the_reply() {
    let (url, server) = serve(1, |_| http_json(201, r#"{"success":true,"data":{"n":1}}"#));
    let mut request = Request::new(Method::Post, "/api/thing");
    request.query = vec![("a".into(), "b c".into())];
    request.body = Some(object([("text", string("h\u{e9}llo"))]));
    let response = Http.request(&laptop(&url), &request).ok().unwrap();
    assert_eq!(response.status, 201);
    assert!(response.success());
    assert_eq!(
        response
            .data()
            .field("n")
            .map(crate::json::compact)
            .as_deref(),
        Some("1")
    );
    assert!(response.bytes.is_none() && response.headers.is_empty());
    let seen = server.join().unwrap().remove(0);
    let lower = seen.to_ascii_lowercase();
    assert!(
        seen.starts_with("POST /api/thing?a=b+c HTTP/1.1\r\n"),
        "{seen}"
    );
    for line in [
        "accept: application/json\r\n",
        "x-reverie-parent-session: session-1\r\n",
        "x-reverie-worker-identity: laptop-credential\r\n",
        "content-type: application/json\r\n",
        "accept-encoding: identity\r\n",
        "connection: close\r\n",
    ] {
        assert!(lower.contains(line), "{line} in {seen}");
    }
    assert!(!lower.contains("authorization:"));
    assert!(
        seen.ends_with("\r\n\r\n{\"text\":\"h\u{e9}llo\"}"),
        "{seen}"
    );
}

#[test]
fn keeps_a_plain_text_reply_as_text() {
    let (url, server) = serve(1, |_| raw("503 Busy", &[("Content-Length", "4")], b"nope"));
    let response = Http
        .request(&console(&url), &Request::get("/api/x"))
        .ok()
        .unwrap();
    assert_eq!((response.status, response.text.as_str()), (503, "nope"));
    assert!(response.json.is_none() && !response.success());
    assert!(
        server.join().unwrap()[0]
            .to_ascii_lowercase()
            .contains("authorization: basic ")
    );
}

#[test]
fn stops_a_bounded_reply_at_its_limit() {
    let declared = serve(1, |_| {
        http_json(200, &format!(r#"{{"pad":"{}"}}"#, "x".repeat(200)))
    });
    let request = Request::get("/api/x").bounded(64, 5000);
    assert_eq!(
        Http.request(&console(&declared.0), &request)
            .err()
            .unwrap()
            .0,
        "download exceeds byte limit"
    );
    declared.1.join().unwrap();
    // No declared length: the bound is enforced as the body arrives.
    let streamed = serve(1, |_| raw("200 OK", &[], "y".repeat(200).as_bytes()));
    assert_eq!(
        Http.request(&console(&streamed.0), &request)
            .err()
            .unwrap()
            .0,
        "download exceeds byte limit"
    );
    streamed.1.join().unwrap();
    let fits = serve(1, |_| http_json(200, r#"{"success":true}"#));
    assert!(
        Http.request(&console(&fits.0), &request)
            .ok()
            .unwrap()
            .success()
    );
    fits.1.join().unwrap();
}

fn binary() -> Request {
    let mut request = Request::post("/api/material");
    request.binary = Some(Bounds::new(16, 5000));
    request
}

#[test]
fn a_binary_reply_needs_a_declared_unencoded_length_and_returns_only_binding_headers() {
    let whole = serve(1, |_| {
        raw(
            "200 OK",
            &[
                ("Content-Length", "5"),
                ("Content-Type", "application/octet-stream"),
                ("Cache-Control", "no-store"),
                ("X-Reverie-Employee-Id", "employee-1"),
                ("Set-Cookie", "not=returned"),
            ],
            b"bytes",
        )
    });
    let response = Http.request(&laptop(&whole.0), &binary()).ok().unwrap();
    assert_eq!(
        response.bytes.as_ref().map(|bytes| bytes.as_slice()),
        Some(&b"bytes"[..])
    );
    assert!(response.text.is_empty() && response.json.is_none());
    assert_eq!(
        response.header("content-type"),
        Some("application/octet-stream")
    );
    assert_eq!(response.header("cache-control"), Some("no-store"));
    assert_eq!(response.header("x-reverie-employee-id"), Some("employee-1"));
    assert_eq!(response.headers.len(), 3);
    whole.1.join().unwrap();

    for (headers, body, error) in [
        (
            vec![],
            &b"bytes"[..],
            "download requires an unencoded declared length",
        ),
        (
            vec![("Content-Length", "5"), ("Content-Encoding", "gzip")],
            &b"bytes"[..],
            "download requires an unencoded declared length",
        ),
        (
            vec![("Content-Length", "17")],
            &b"seventeen bytes!!"[..],
            "download exceeds byte limit",
        ),
    ] {
        let headers = headers.clone();
        let server = serve(1, move |_| raw("200 OK", &headers, body));
        assert_eq!(
            Http.request(&laptop(&server.0), &binary()).err().unwrap().0,
            error
        );
        server.1.join().unwrap();
    }
    // A refusal carries no bytes worth binding, and needs no declared length.
    let refused = serve(1, |_| raw("403 Forbidden", &[], b""));
    let response = Http.request(&laptop(&refused.0), &binary()).ok().unwrap();
    assert_eq!(response.status, 403);
    refused.1.join().unwrap();
}

#[test]
fn reports_a_connection_that_cannot_be_made() {
    let error = Http
        .request(&console("http://127.0.0.1:1"), &Request::get("/api/x"))
        .err()
        .unwrap();
    assert!(
        error.0.starts_with("connect 127.0.0.1:1 failed: "),
        "{}",
        error.0
    );
    for url in ["ftp://office", "not a url", ""] {
        assert_eq!(
            Http.request(&console(url), &Request::get("/api/x"))
                .err()
                .unwrap()
                .0,
            "Invalid URL"
        );
    }
}

/// A clock that only the fixture's sleep advances.
struct Waited {
    elapsed: Cell<Duration>,
    notices: RefCell<Vec<String>>,
}

fn waiting(context: &Context, office: &mut Office<'_>) -> (Response, Waited) {
    let start = Instant::now();
    let waited = Waited {
        elapsed: Cell::new(Duration::ZERO),
        notices: RefCell::new(Vec::new()),
    };
    let response = {
        let mut api = Reconnecting {
            inner: Forward(office),
            sleep: &mut |pause| waited.elapsed.set(waited.elapsed.get() + pause),
            now: &mut || start + waited.elapsed.get(),
            notice: &mut |line| waited.notices.borrow_mut().push(line.to_owned()),
        };
        api.request(context, &Request::get("/api/board"))
            .ok()
            .unwrap()
    };
    (response, waited)
}

struct Forward<'a, 'b>(&'a mut Office<'b>);

impl Api for Forward<'_, '_> {
    fn request(&mut self, context: &Context, request: &Request) -> Reply {
        self.0.request(context, request)
    }
}

fn restarting() -> Reply {
    Ok(Response {
        status: 503,
        text: format!("{RECONNECTING}\n"),
        ..Response::default()
    })
}

#[test]
fn a_laptop_waits_out_an_office_restart_and_says_so_once() {
    let calls = Cell::new(0);
    let mut office = Office::new(|_| {
        calls.set(calls.get() + 1);
        if calls.get() < 4 {
            restarting()
        } else {
            json(200, r#"{"success":true}"#)
        }
    });
    let (response, waited) = waiting(&laptop("http://office"), &mut office);
    assert_eq!(response.status, 200);
    assert_eq!(office.calls.len(), 4);
    assert_eq!(waited.elapsed.get(), Duration::from_secs(9));
    assert_eq!(
        *waited.notices.borrow(),
        ["The office restarted and is reconnecting to this laptop; waiting for it (up to 90 s)."]
    );
}

#[test]
fn gives_the_refusal_back_after_ninety_seconds() {
    let mut office = Office::new(|_| restarting());
    let (response, waited) = waiting(&laptop("http://office"), &mut office);
    assert_eq!(response.status, 503);
    assert_eq!(waited.elapsed.get(), Duration::from_secs(90));
    assert_eq!(office.calls.len(), 31);
    assert_eq!(waited.notices.borrow().len(), 1);
}

#[test]
fn only_a_laptop_and_only_that_exact_answer_wait() {
    let mut office = Office::new(|_| restarting());
    let (response, waited) = waiting(&console("http://office"), &mut office);
    assert_eq!((response.status, office.calls.len()), (503, 1));
    assert!(waited.notices.borrow().is_empty());
    let mut other = Office::new(|_| json(503, r#"{"success":false,"error":"busy"}"#));
    let (_, waited) = waiting(&laptop("http://office"), &mut other);
    assert_eq!(other.calls.len(), 1);
    assert_eq!(waited.elapsed.get(), Duration::ZERO);
    let mut run = Run::new();
    run.context = laptop("http://office");
    let mut down = Office::new(|_| crate::fixture::thrown("connect failed"));
    let mut api = Reconnecting {
        inner: Forward(&mut down),
        sleep: &mut |_| panic!("a failed connection is not waited out"),
        now: &mut Instant::now,
        notice: &mut |_| {},
    };
    assert!(
        api.request(&run.context, &Request::get("/api/board"))
            .is_err()
    );
}
