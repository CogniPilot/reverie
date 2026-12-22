use super::*;
use crate::sign_in::fixture::{BASE, FIRST, SECOND, Script, Wire};
use serde_json::json;

const DONE: &str = r#"{"success":true,"data":{"next":"done"}}"#;
const FACTOR: &str = r#"{"success":true,"data":{"next":"second-factor","challenge":"pending-1"}}"#;
const CHANGE: &str = r#"{"success":true,"data":{"next":"change-password"}}"#;

fn browser_cookie(session: &str) -> String {
    format!("{session}; Max-Age=43200; Path=/; HttpOnly; SameSite=Strict; Secure")
}

fn run(console: &mut Script, wire: &mut Wire) -> Result<String, Refusal> {
    sign_in(BASE, console, &mut |request| wire.send(request))
}

#[test]
fn a_password_alone_signs_in_from_the_office_origin_and_stays_hidden() {
    let mut console = Script::piped(&["owner", "correct horse \"battery\""]);
    let device = "reverie_owner_device=0d0d0d0d-0000-4000-8000-000000000000.x; Path=/api/owner";
    let mut wire = Wire::default().reply(DONE, &[&browser_cookie(FIRST), device]);

    assert_eq!(run(&mut console, &mut wire).unwrap(), FIRST);

    assert_eq!(console.asked, ["Username", "hidden Password"]);
    let [login] = &wire.sent[..] else {
        panic!("one request");
    };
    assert_eq!(login.url, "https://office.example/company/api/owner/login");
    assert_eq!(login.origin.as_deref(), Some("https://office.example"));
    assert_eq!(login.cookie, None);
    assert_eq!(
        login.body,
        json!({"username":"owner","password":"correct horse \"battery\""})
    );
}

#[test]
fn a_second_factor_sends_an_authenticator_code_or_a_recovery_code() {
    for (typed, field, sent) in [
        (" 123456 ", "code", "123456"),
        ("abcd-efgh-jkmn", "recoveryCode", "abcd-efgh-jkmn"),
        ("123456789012", "recoveryCode", "123456789012"),
    ] {
        let mut console = Script::typed(&["owner", "password", typed]);
        let mut wire = Wire::default()
            .reply(FACTOR, &[])
            .reply(DONE, &[&browser_cookie(SECOND)]);

        assert_eq!(run(&mut console, &mut wire).unwrap(), SECOND);

        assert_eq!(console.asked[2], "Authenticator code or recovery code");
        let factor = &wire.sent[1];
        assert!(factor.url.ends_with("/api/owner/login/second-factor"));
        assert_eq!(factor.cookie, None);
        assert_eq!(factor.body, json!({"challenge":"pending-1", (field): sent}));
    }
}

#[test]
fn a_refused_step_reports_the_office_reason_and_asks_nothing_more() {
    let mut console = Script::typed(&["owner", "wrong"]);
    let mut wire = Wire::default().refuse(ReadError::Api(401, "Wrong credentials".into()));
    let refusal = run(&mut console, &mut wire).unwrap_err();
    assert_eq!(
        (refusal.code, refusal.message.as_str(), refusal.status),
        ("refused", "Wrong credentials", 3)
    );
    assert_eq!(wire.sent.len(), 1);

    let mut console = Script::typed(&["owner", "password", "000000"]);
    let mut wire = Wire::default()
        .reply(FACTOR, &[])
        .refuse(ReadError::Status(429));
    let refusal = run(&mut console, &mut wire).unwrap_err();
    assert_eq!(refusal.message, "The Office refused the request (HTTP 429)");

    let mut console = Script::typed(&["owner", "password"]);
    let mut wire = Wire::default().refuse(ReadError::Unavailable);
    let refusal = run(&mut console, &mut wire).unwrap_err();
    assert_eq!((refusal.code, refusal.status), ("unavailable", 4));
}

#[test]
fn missing_answers_and_malformed_replies_never_yield_a_session() {
    let mut wire = Wire::default();
    let incomplete: [&[&'static str]; 3] = [&["", "password"], &["owner", ""], &["owner"]];
    for answers in incomplete {
        let refusal = run(&mut Script::piped(answers), &mut wire).unwrap_err();
        assert_eq!(refusal.status, 2);
    }
    assert!(wire.sent.is_empty());

    let session = browser_cookie(FIRST);
    let malformed: [(&str, &[&str]); 6] = [
        (DONE, &[]),
        (DONE, &[session.as_str(), session.as_str()]),
        (DONE, &["reverie_owner=short; Path=/"]),
        (
            r#"{"success":false,"data":{"next":"done"}}"#,
            &[session.as_str()],
        ),
        (r#"{"success":true,"data":{}}"#, &[session.as_str()]),
        ("<html>", &[session.as_str()]),
    ];
    for (body, cookies) in malformed {
        let mut wire = Wire::default().reply(body, cookies);
        let refusal = run(&mut Script::piped(&["owner", "password"]), &mut wire).unwrap_err();
        assert_eq!(refusal.code, "invalid_response", "{body}");
    }

    let mut wire = Wire::default().reply(FACTOR, &[]).reply(FACTOR, &[]);
    let refusal = run(
        &mut Script::piped(&["owner", "password", "123456"]),
        &mut wire,
    );
    assert_eq!(refusal.unwrap_err().code, "invalid_response");
}

#[test]
fn an_unknown_step_is_named_and_its_session_is_ended() {
    let mut console = Script::typed(&["owner", "password"]);
    let mut wire = Wire::default()
        .reply(
            r#"{"success":true,"data":{"next":"passkey"}}"#,
            &[&browser_cookie(FIRST)],
        )
        .reply("{}", &[]);
    let refusal = run(&mut console, &mut wire).unwrap_err();
    assert_eq!(refusal.code, "unsupported_step");
    assert!(refusal.message.contains("Sign in with a browser"));
    assert!(wire.sent[1].url.ends_with("/api/owner/logout"));
    assert_eq!(wire.sent[1].cookie.as_deref(), Some(FIRST));
}

#[test]
fn a_one_time_password_is_replaced_in_a_terminal_until_the_office_accepts() {
    let mut console = Script::typed(&[
        "owner",
        "one-time", // sign-in
        "",
        "first new password",
        "a different entry", // the two entries differ
        "",
        "too short",
        "too short", // the Office refuses it
        "casey",
        "a longer new password",
        "a longer new password",
    ]);
    let mut wire = Wire::default()
        .reply(CHANGE, &[&browser_cookie(FIRST)])
        .refuse(ReadError::Api(400, "Use at least 12 characters".into()))
        .reply(
            r#"{"success":true,"data":{"changed":true}}"#,
            &[&browser_cookie(SECOND)],
        );

    assert_eq!(run(&mut console, &mut wire).unwrap(), SECOND);

    assert_eq!(console.asked[2], "Login username [owner]");
    assert_eq!(console.asked[3], "hidden New password");
    assert_eq!(console.asked[4], "hidden Repeat the new password");
    assert!(console.notes[0].contains("one-time password"));
    assert_eq!(
        console.notes[1..],
        ["The two passwords differ.", "Use at least 12 characters"]
    );
    let [_, refused, changed] = &wire.sent[..] else {
        panic!("three requests");
    };
    assert_eq!(
        refused.body,
        json!({"current":"one-time","next":"too short","username":"owner"})
    );
    assert_eq!(
        changed.url,
        "https://office.example/company/api/owner/password"
    );
    assert_eq!(changed.origin.as_deref(), Some("https://office.example"));
    assert_eq!(changed.cookie.as_deref(), Some(FIRST));
    assert_eq!(
        changed.body,
        json!({"current":"one-time","next":"a longer new password","username":"casey"})
    );
}

#[test]
fn a_one_time_password_is_never_left_half_changed() {
    // Without a terminal the command explains itself and ends the restricted session.
    let mut console = Script::piped(&["owner", "one-time"]);
    let mut wire = Wire::default()
        .reply(CHANGE, &[&browser_cookie(FIRST)])
        .reply("{}", &[]);
    let refusal = run(&mut console, &mut wire).unwrap_err();
    assert_eq!(refusal.code, "password_change_required");
    assert!(refusal.message.contains("Run reverie login in a terminal"));
    assert!(wire.sent[1].url.ends_with("/api/owner/logout"));
    assert_eq!(wire.sent[1].cookie.as_deref(), Some(FIRST));

    // Wrong credentials stop at once. Correctable entries stop after three tries.
    let mut console = Script::typed(&["owner", "one-time", "", "next password", "next password"]);
    let mut wire = Wire::default()
        .reply(CHANGE, &[&browser_cookie(FIRST)])
        .refuse(ReadError::Api(401, "Wrong credentials".into()))
        .reply("{}", &[]);
    let refusal = run(&mut console, &mut wire).unwrap_err();
    assert_eq!(refusal.message, "Wrong credentials");
    assert!(wire.sent[2].url.ends_with("/api/owner/logout"));

    let mut console = Script::typed(&[
        "owner", "one-time", "", "a", "b", "", "c", "d", "", "e", "f",
    ]);
    let mut wire = Wire::default()
        .reply(CHANGE, &[&browser_cookie(FIRST)])
        .reply("{}", &[]);
    let refusal = run(&mut console, &mut wire).unwrap_err();
    assert_eq!(refusal.code, "password_unchanged");
    assert!(wire.sent[1].url.ends_with("/api/owner/logout"));
}

#[test]
fn sign_out_presents_the_session_from_the_office_origin() {
    let mut wire = Wire::default().reply(r#"{"success":true}"#, &[]);
    sign_out("http://127.0.0.1:3000", FIRST, &mut |request| {
        wire.send(request)
    })
    .unwrap();
    let [logout] = &wire.sent[..] else {
        panic!("one request");
    };
    assert_eq!(logout.url, "http://127.0.0.1:3000/api/owner/logout");
    assert_eq!(logout.origin.as_deref(), Some("http://127.0.0.1:3000"));
    assert_eq!(logout.cookie.as_deref(), Some(FIRST));
    assert_eq!(logout.body, json!({}));

    let mut ended = Wire::default().refuse(ReadError::Status(401));
    assert!(sign_out(BASE, FIRST, &mut |request| ended.send(request)).is_ok());
    let mut failed = Wire::default().refuse(ReadError::Status(503));
    let refusal = sign_out(BASE, FIRST, &mut |request| failed.send(request)).unwrap_err();
    assert_eq!((refusal.http, refusal.status), (Some(503), 4));
}
