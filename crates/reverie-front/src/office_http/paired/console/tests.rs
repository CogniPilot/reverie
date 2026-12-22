//! The paired front answers sign-in and account routes for every kind of caller as the console
//! did, sets the console's cookies, records the client address and closes the connections of a
//! browser whose session ended.
use super::super::{Inputs, Mount, Paired, RELAY_BUFFER};
use crate::{
    owner_identity::{Gate, now_ms},
    owner_sessions::SessionRegistry,
    owner_streams::OwnerStreams,
};
use http_body_util::{BodyExt, Full};
use hyper::{HeaderMap, Method, Request, body::Bytes, client::conn::http1 as client, header};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use std::{
    net::{IpAddr, Ipv4Addr},
    os::unix::fs::DirBuilderExt,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};
use tokio::io::{AsyncReadExt, duplex};

const PEER: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9));
const LOCAL: &str = "localhost:3000";
const LOCAL_ORIGIN: &str = "http://localhost:3000";
const PASSWORD: &str = "Synthetic-fixture-71!Harbor";
const NEXT_PASSWORD: &str = "Synthetic-fixture-72!Meadow";

/// A paired Office over a private data root. The console behind it must never see a request.
struct Fixture {
    root: PathBuf,
    paired: Arc<Paired>,
    sessions: SessionRegistry,
    streams: OwnerStreams,
    relayed: Arc<AtomicBool>,
}

struct Answer {
    status: u16,
    headers: HeaderMap,
    json: Value,
}

impl Answer {
    fn error(&self) -> (u16, &str, Option<&str>) {
        (
            self.status,
            self.json["error"].as_str().unwrap_or_default(),
            self.json["errorCode"].as_str(),
        )
    }

    fn cookies(&self) -> Vec<&str> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .map(|value| value.to_str().unwrap())
            .collect()
    }

    /// The `name=value` pair a later request sends back.
    fn session(&self) -> String {
        let cookie = self
            .cookies()
            .into_iter()
            .find(|cookie| cookie.starts_with("reverie_owner="))
            .expect("session cookie");
        cookie.split(';').next().unwrap().to_owned()
    }
}

impl Fixture {
    fn new(setup: Gate) -> Self {
        Self::mounted(setup, Mount::default())
    }

    fn mounted(setup: Gate, mount: Mount) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "rvc-{}-{}-{}",
            std::process::id(),
            now_ms(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let root = root.canonicalize().unwrap();
        let sessions = SessionRegistry::default();
        let streams = OwnerStreams::default();
        let inputs = Inputs {
            root: root.clone(),
            sessions: sessions.clone(),
            streams: streams.clone(),
            setup,
            input_owner: Arc::new(
                reverie_store::terminal_receipts::InputOwner::acquire(&root).unwrap(),
            ),
            terminals: reverie_application::office_terminals::OfficeTerminals::installed(),
        };
        let address = "127.0.0.1:3000".parse().unwrap();
        Self {
            root,
            paired: Paired::mounted(inputs, address, "0.0.0.0", false, mount),
            sessions,
            streams,
            relayed: Arc::new(AtomicBool::new(false)),
        }
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<Value>,
    ) -> Answer {
        let (user, front) = duplex(RELAY_BUFFER);
        let (mut console, relay) = self.paired.serve(front, PEER);
        tokio::spawn(relay);
        let relayed = self.relayed.clone();
        tokio::spawn(async move {
            let mut byte = [0];
            if matches!(console.read(&mut byte).await, Ok(1)) {
                relayed.store(true, Ordering::SeqCst);
            }
        });
        let (mut sender, connection) = client::Builder::new()
            .handshake(TokioIo::new(user))
            .await
            .expect("client handshake");
        tokio::spawn(connection);
        let mut request = Request::builder().method(method).uri(path);
        if !headers.iter().any(|(name, _)| *name == "host") {
            request = request.header(header::HOST, LOCAL);
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let body = match body {
            Some(body) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Bytes::from(body.to_string())
            }
            None => Bytes::new(),
        };
        let response = sender
            .send_request(request.body(Full::new(body)).unwrap())
            .await
            .expect("an answer from Rust");
        assert!(
            !self.relayed.load(Ordering::SeqCst),
            "{path} reached the console"
        );
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        Answer {
            status,
            headers,
            json: serde_json::from_slice(&bytes).expect("a JSON answer"),
        }
    }

    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Answer {
        self.call(Method::GET, path, headers, None).await
    }

    /// A state change from this console's own page.
    async fn post(&self, path: &str, cookie: &str, body: Value) -> Answer {
        let mut headers = vec![("origin", LOCAL_ORIGIN)];
        if !cookie.is_empty() {
            headers.push(("cookie", cookie));
        }
        self.call(Method::POST, path, &headers, Some(body)).await
    }

    async fn claim(&self) -> String {
        let claimed = self
            .post(
                "/api/owner/setup",
                "",
                json!({ "username": "keeper", "password": PASSWORD, "confirmation": PASSWORD }),
            )
            .await;
        assert_eq!(claimed.status, 200, "{}", claimed.json);
        claimed.session()
    }

    async fn sign_in(&self, username: &str, password: &str) -> Answer {
        let answer = self
            .post(
                "/api/owner/login",
                "",
                json!({ "username": username, "password": password }),
            )
            .await;
        assert_eq!(answer.status, 200, "{}", answer.json);
        answer
    }

    /// Bind connection `id` to the browser holding `cookie`, as the console binds an event
    /// stream or a WebSocket it serves for that browser.
    async fn hold_open(&self, id: u64, cookie: &str) {
        let token = cookie.strip_prefix("reverie_owner=").unwrap();
        let ticket = self
            .sessions
            .lock()
            .await
            .browser(token, now_ms())
            .expect("a live session");
        self.streams.open(id);
        assert!(self.streams.bind(id, ticket, false).is_some());
    }

    /// The primary owner invites a limited person: their id and one-time password.
    async fn invite(&self, owner: &str) -> (Value, String) {
        let office = &self.paired.office;
        let browser = office
            .current_browser(owner.strip_prefix("reverie_owner="))
            .await
            .unwrap_or_else(|_| panic!("the owner's session"));
        let command = serde_json::from_value(json!({
            "input": { "username": "guest", "profile": { "name": "Guest", "role": "limited", "rooms": [] } }
        }))
        .unwrap();
        let invited = office
            .run_account(move |auth| auth.invite_person(browser, command))
            .await
            .unwrap_or_else(|problem| panic!("invitation: {}", problem.error));
        let id = serde_json::to_value(&invited).unwrap()["id"].take();
        (id, invited.one_time_password)
    }

    fn audit(&self) -> String {
        std::fs::read_to_string(self.root.join("owner-auth-audit.jsonl")).unwrap_or_default()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[tokio::test]
async fn the_paired_front_owns_terminal_stream_admission() {
    let office = Fixture::new(Gate::open());
    let path = "/api/sessions/synthetic-stream/terminal/stream";
    assert_eq!(office.get(path, &[]).await.status, 401);

    let owner = office.claim().await;
    assert_eq!(office.get(path, &[("cookie", &owner)]).await.status, 404);

    let (_, password) = office.invite(&owner).await;
    let restricted = office.sign_in("guest", &password).await.session();
    let guest = office
        .post(
            "/api/owner/password",
            &restricted,
            json!({ "current": password, "next": NEXT_PASSWORD }),
        )
        .await
        .session();
    assert_eq!(office.get(path, &[("cookie", &guest)]).await.status, 403);
}

#[tokio::test]
async fn signed_out_callers_get_the_consoles_answers() {
    let office = Fixture::new(Gate::open());
    let agent = [(
        "x-reverie-parent-session",
        "00000000-0000-4000-8000-000000000001",
    )];
    let service = [("x-reverie-service-token", "synthetic")];

    // The public flags, for a browser, an agent and a laptop's health probe alike.
    for headers in [&[][..], &agent[..], &[("host", "localhost")][..]] {
        let status = office.get("/api/owner/status", headers).await;
        assert_eq!(status.status, 200);
        assert_eq!(
            status.json["data"],
            json!({ "configured": false, "setupAvailable": true, "signedIn": false, "policy": "enforce" })
        );
    }

    // While sign-in is enforced the console's policy refuses the account routes first.
    let devices = office.get("/api/owner/devices", &[]).await;
    assert_eq!(
        devices.error(),
        (401, "Sign in as the owner", Some("UNAUTHORIZED"))
    );
    assert_eq!(devices.json["success"], false);
    let owner_only = (403, "Only the owner may do this", Some("FORBIDDEN"));
    assert_eq!(
        office.get("/api/office/me", &agent).await.error(),
        owner_only
    );
    assert_eq!(
        office
            .call(Method::POST, "/api/owner/logout-everywhere", &service, None)
            .await
            .error(),
        owner_only
    );
    assert_eq!(
        office
            .call(Method::DELETE, "/api/owner/devices/d1", &agent, None)
            .await
            .error(),
        owner_only
    );

    // The public sign-in routes reach their handlers, which refuse another credential.
    let credentials = json!({ "username": "keeper", "password": PASSWORD });
    let human = (403, "Use your human login", None);
    for headers in [
        &agent[..],
        &service[..],
        &[("authorization", "Basic eDp5")][..],
    ] {
        let login = office
            .call(
                Method::POST,
                "/api/owner/login",
                headers,
                Some(credentials.clone()),
            )
            .await;
        assert_eq!(login.error(), human);
    }
    let setup = json!({ "username": "keeper", "password": PASSWORD, "confirmation": PASSWORD });
    assert_eq!(
        office
            .call(Method::POST, "/api/owner/setup", &[], Some(setup))
            .await
            .error(),
        (
            403,
            "Setup must come from this console in your browser",
            None
        )
    );
}

#[tokio::test]
async fn another_site_is_not_this_console() {
    let office = Fixture::new(Gate::open());
    let credentials = json!({ "username": "keeper", "password": PASSWORD });

    // Another site, and this site's name on another port, are refused.
    let elsewhere = (403, "Requests must come from this console", None);
    for origin in ["http://evil.example", "http://localhost:9", "null"] {
        let login = office
            .call(
                Method::POST,
                "/api/owner/login",
                &[("origin", origin)],
                Some(credentials.clone()),
            )
            .await;
        assert_eq!(login.error(), elsewhere, "{origin}");
    }
    assert_eq!(
        office
            .get("/api/owner/status", &[("origin", "http://localhost:9")])
            .await
            .error(),
        elsewhere
    );
    assert_eq!(
        office
            .get("/api/owner/status", &[("sec-fetch-site", "cross-site")])
            .await
            .error(),
        elsewhere
    );
    assert_eq!(
        office
            .get("/api/owner/status", &[("host", "evil.example")])
            .await
            .status,
        421
    );

    // Signing out with no session ends none, so it needs no origin.
    let out = office
        .call(Method::POST, "/api/owner/logout", &[], None)
        .await;
    assert_eq!(
        out.json,
        json!({ "success": true, "data": { "signedOut": true } })
    );
    assert_eq!(
        out.cookies(),
        ["reverie_owner=; Max-Age=0; Path=/; HttpOnly; SameSite=Strict"]
    );
}

#[tokio::test]
async fn an_unclaimed_office_without_setup_has_no_policy_to_enforce() {
    let office = Fixture::new(Gate::from_environment());
    let status = office.get("/api/owner/status", &[]).await;
    assert_eq!(
        status.json["data"],
        json!({ "configured": false, "setupAvailable": false, "signedIn": false, "policy": "off" })
    );
    // With the policy off the console's handlers answered, in their own words.
    let sign_in = (401, "Sign in first", None);
    assert_eq!(office.get("/api/owner/devices", &[]).await.error(), sign_in);
    assert_eq!(office.get("/api/office/me", &[]).await.error(), sign_in);
    let agent = [(
        "x-reverie-parent-session",
        "00000000-0000-4000-8000-000000000001",
    )];
    assert_eq!(
        office.get("/api/owner/devices", &agent).await.error(),
        sign_in
    );
    assert_eq!(
        office
            .post("/api/owner/logout-everywhere", "", json!({}))
            .await
            .error(),
        sign_in
    );
    // A laptop credential is held to the enforced policy all the same.
    let laptop = [("x-reverie-worker-identity", "synthetic")];
    assert_eq!(
        office.get("/api/owner/devices", &laptop).await.error(),
        (403, "Only the owner may do this", Some("FORBIDDEN"))
    );
}

#[tokio::test]
async fn the_owner_signs_in_with_the_consoles_cookies_and_answers() {
    let office = Fixture::new(Gate::open());

    // Behind an HTTPS tunnel this listener still speaks HTTP: the cookie is `Secure` unless
    // the browser named a loopback host.
    let tunnel = [
        ("host", "office.example.ts.net"),
        ("origin", "https://office.example.ts.net"),
    ];
    let setup = json!({ "username": "keeper", "password": PASSWORD, "confirmation": PASSWORD });
    let claimed = office
        .call(Method::POST, "/api/owner/setup", &tunnel, Some(setup))
        .await;
    assert_eq!(
        claimed.json,
        json!({ "success": true, "data": { "created": true } })
    );
    let first = claimed.session();
    assert_eq!(
        claimed.cookies(),
        [format!(
            "{first}; Max-Age=604800; Path=/; HttpOnly; SameSite=Strict; Secure"
        )]
    );
    let signed_in = office.sign_in("keeper", PASSWORD).await;
    assert_eq!(signed_in.json["data"], json!({ "next": "done" }));
    let cookie = signed_in.session();
    assert_eq!(
        signed_in.cookies(),
        [format!(
            "{cookie}; Max-Age=604800; Path=/; HttpOnly; SameSite=Strict"
        )]
    );

    let session = [("cookie", cookie.as_str())];
    let status = office.get("/api/owner/status", &session).await;
    assert_eq!(status.json["data"]["signedIn"], true);
    assert_eq!(status.json["data"]["identity"]["id"], "owner");
    assert_eq!(status.json["data"]["policy"], "enforce");
    let me = office.get("/api/office/me", &session).await;
    assert_eq!(me.json["data"]["person"]["username"], "keeper");
    assert_eq!(
        office.get("/api/owner/devices", &session).await.json["data"],
        json!({ "devices": [] })
    );

    // A browser session that also presents an agent credential is refused by the handlers.
    let both = [
        ("cookie", cookie.as_str()),
        (
            "x-reverie-parent-session",
            "00000000-0000-4000-8000-000000000001",
        ),
    ];
    let human = (403, "Use your human login", None);
    assert_eq!(office.get("/api/owner/status", &both).await.error(), human);
    assert_eq!(office.get("/api/office/me", &both).await.error(), human);
    // The identity read asked only about an agent's or a service's credential.
    let basic = [("cookie", cookie.as_str()), ("authorization", "Basic eDp5")];
    assert_eq!(office.get("/api/owner/status", &basic).await.error(), human);
    assert_eq!(office.get("/api/office/me", &basic).await.status, 200);
    // The owner's state change without this console's origin is refused by the policy.
    let change = json!({ "current": PASSWORD, "next": NEXT_PASSWORD });
    assert_eq!(
        office
            .call(Method::POST, "/api/owner/password", &session, Some(change))
            .await
            .error(),
        (
            403,
            "Owner requests must come from this console",
            Some("FORBIDDEN")
        )
    );
}

#[tokio::test]
async fn the_signed_in_browser_reads_its_original_input_partition() {
    let office = Fixture::new(Gate::open());
    let first = office.claim().await;
    let second = office.sign_in("keeper", PASSWORD).await.session();
    let account = std::fs::read(office.root.join("owner-auth.json")).unwrap();
    let saved: Value = serde_json::from_slice(&account).unwrap();
    let input = office
        .get("/api/input-identity", &[("cookie", &second)])
        .await;
    let scope = json!([saved["accountId"], "owner"]).to_string();
    assert_eq!(input.status, 200);
    assert_eq!(input.headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(input.headers[header::VARY], "Cookie, Authorization");
    assert_eq!(
        input.json["data"],
        json!({
            "version": 1, "kind": "account", "scopeId": scope, "epoch": saved["epoch"],
        })
    );
    let previous = office
        .get("/api/input-identity", &[("cookie", &first)])
        .await;
    assert_eq!(previous.json, input.json);
    assert_eq!(
        std::fs::read(office.root.join("owner-auth.json")).unwrap(),
        account
    );
}

#[tokio::test]
async fn a_session_that_ends_closes_its_connections() {
    let office = Fixture::new(Gate::open());
    let first = office.claim().await;
    let cookie = office.sign_in("keeper", PASSWORD).await.session();
    let session = [("cookie", cookie.as_str())];
    let change = json!({ "current": PASSWORD, "next": NEXT_PASSWORD });

    // Signing out closes what the console serves for that browser, and no other browser.
    office.hold_open(7, &cookie).await;
    office.hold_open(8, &first).await;
    let out = office.post("/api/owner/logout", &cookie, json!({})).await;
    assert_eq!(out.json["data"], json!({ "signedOut": true }));
    assert_eq!(office.streams.take_close(), Some(7));
    assert_eq!(office.streams.take_close(), None);
    assert_eq!(
        office.get("/api/owner/status", &session).await.json["data"]["signedIn"],
        false
    );

    // A password change ends every older session and gives this browser a new one.
    let changed = office.post("/api/owner/password", &first, change).await;
    assert_eq!(changed.json["data"], json!({ "changed": true }));
    assert_eq!(office.streams.take_close(), Some(8));
    let kept = changed.session();
    assert_ne!(kept, first);

    // Signing out everywhere clears both cookies and closes the rest.
    office.hold_open(9, &kept).await;
    let everywhere = office
        .post("/api/owner/logout-everywhere", &kept, json!({}))
        .await;
    assert_eq!(everywhere.json["data"], json!({ "signedOut": true }));
    assert_eq!(
        everywhere.cookies(),
        [
            "reverie_owner=; Max-Age=0; Path=/; HttpOnly; SameSite=Strict",
            "reverie_owner_device=; Max-Age=0; Path=/api/owner; HttpOnly; SameSite=Strict",
        ]
    );
    assert_eq!(office.streams.take_close(), Some(9));

    // Every outcome is audited with the address of the client, not of this front.
    let audit = office.audit();
    for event in [
        "owner_setup",
        "login_ok",
        "password_changed",
        "logout_everywhere",
    ] {
        let line = audit
            .lines()
            .find(|line| line.contains(&format!(r#""event":"{event}""#)))
            .unwrap_or_else(|| panic!("{event} in {audit}"));
        assert!(line.contains(r#""ip":"203.0.113.9""#), "{line}");
    }
}

#[tokio::test]
async fn failed_sign_ins_are_counted_against_the_clients_address() {
    let office = Fixture::new(Gate::open());
    office.claim().await;
    let wrong = json!({ "username": "keeper", "password": "not the password" });
    for _ in 0..3 {
        let refused = office.post("/api/owner/login", "", wrong.clone()).await;
        assert_eq!(refused.error(), (401, "Wrong credentials", None));
    }
    // After three free attempts the same source waits, even with the right password.
    let delayed = office
        .post(
            "/api/owner/login",
            "",
            json!({ "username": "keeper", "password": PASSWORD }),
        )
        .await;
    assert_eq!(delayed.error(), (429, "Wait before trying again", None));
    assert!(
        delayed.json["retryAfter"]
            .as_u64()
            .is_some_and(|wait| wait > 0)
    );
    assert_eq!(
        delayed.headers[header::RETRY_AFTER],
        delayed.json["retryAfter"].to_string().as_str()
    );
    let failures = office
        .audit()
        .lines()
        .filter(|line| {
            line.contains(r#""event":"login_failed""#)
                && line.contains(r#""bucket":"src:203.0.113.9""#)
        })
        .count();
    assert_eq!(failures, 3);
}

#[tokio::test]
async fn an_invited_persons_one_time_password_reaches_only_the_password_change() {
    let office = Fixture::new(Gate::open());
    let owner = office.claim().await;
    let (id, one_time_password) = office.invite(&owner).await;
    let first = office.sign_in("guest", &one_time_password).await;
    assert_eq!(first.json["data"], json!({ "next": "change-password" }));
    let restricted = first.session();
    let one_time = (
        403,
        "Change the one-time password first",
        Some("PASSWORD_CHANGE_REQUIRED"),
    );
    assert_eq!(
        office
            .get("/api/owner/devices", &[("cookie", restricted.as_str())])
            .await
            .error(),
        one_time
    );
    assert_eq!(
        office
            .get("/api/office/me", &[("cookie", restricted.as_str())])
            .await
            .error(),
        one_time
    );
    let changed = office
        .post(
            "/api/owner/password",
            &restricted,
            json!({ "current": one_time_password, "next": NEXT_PASSWORD }),
        )
        .await;
    assert_eq!(changed.json["data"], json!({ "changed": true }));
    let guest = changed.session();
    let session = [("cookie", guest.as_str())];

    // Then its own account routes answer.
    let me = office.get("/api/office/me", &session).await;
    assert_eq!(me.json["data"]["person"]["role"], "limited");
    assert_eq!(me.json["data"]["person"]["id"], id);
    assert_eq!(office.get("/api/owner/devices", &session).await.status, 200);
    assert_eq!(
        office.get("/api/owner/status", &session).await.json["data"]["username"],
        "guest"
    );
}

#[tokio::test]
async fn an_invited_person_keeps_the_limited_route_list() {
    let office = Fixture::new(Gate::open());
    let owner = office.claim().await;
    let (_, one_time_password) = office.invite(&owner).await;
    let restricted = office.sign_in("guest", &one_time_password).await.session();
    let guest = office
        .post(
            "/api/owner/password",
            &restricted,
            json!({ "current": one_time_password, "next": NEXT_PASSWORD }),
        )
        .await
        .session();
    let session = [("cookie", guest.as_str())];

    // Every other route is refused before a handler, whatever the owner policy is.
    assert_eq!(
        office
            .post(
                "/api/owner/login",
                &guest,
                json!({ "username": "guest", "password": NEXT_PASSWORD })
            )
            .await
            .error(),
        (
            403,
            "This login has limited channel access",
            Some("FORBIDDEN")
        )
    );
    let both = [
        ("cookie", guest.as_str()),
        ("x-reverie-service-token", "synthetic"),
    ];
    assert_eq!(
        office.get("/api/owner/status", &both).await.error(),
        (
            403,
            "A human login cannot act as an agent or service",
            Some("FORBIDDEN")
        )
    );
    assert_eq!(
        office
            .call(Method::POST, "/api/owner/logout", &session, None)
            .await
            .error(),
        (
            403,
            "Requests must come from this console",
            Some("FORBIDDEN")
        )
    );

    // Its sign-out closes its own connections.
    office.hold_open(4, &guest).await;
    office.hold_open(5, &owner).await;
    let out = office.post("/api/owner/logout", &guest, json!({})).await;
    assert_eq!(out.status, 200);
    assert_eq!(office.streams.take_close(), Some(4));
    assert_eq!(office.streams.take_close(), None);
}

#[tokio::test]
async fn sign_in_is_answered_at_every_address_the_console_served_it_at() {
    let office = Fixture::mounted(Gate::open(), Mount::new("/office"));
    let setup = json!({ "username": "keeper", "password": PASSWORD, "confirmation": PASSWORD });
    let claimed = office.post("/office/api/owner/setup", "", setup).await;
    assert_eq!(claimed.status, 200, "{}", claimed.json);
    let cookie = claimed.session();
    let session = [("cookie", cookie.as_str())];
    // Behind the mount, straight to the port, and by the versioned alias of either.
    for path in [
        "/office/api/owner/status",
        "/api/owner/status",
        "/office/api/v1/owner/status",
        "/api/v1/owner/status?fresh=1",
    ] {
        let status = office.get(path, &session).await;
        assert_eq!(status.json["data"]["username"], "keeper", "{path}");
    }
    let me = office.get("/office/api/v1/office/me", &session).await;
    assert_eq!(me.json["data"]["person"]["id"], "owner");
    let revoked = office
        .call(
            Method::DELETE,
            "/office/api/owner/devices/unknown",
            &[("cookie", cookie.as_str()), ("origin", LOCAL_ORIGIN)],
            None,
        )
        .await;
    assert_eq!(revoked.error(), (404, "No such device", None));
}
