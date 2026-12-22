use super::*;
use crate::{
    fixture::{Office, Run, data, json, thrown},
    json::parse,
};

/// What the office issues for a new binding (`ManagedEmployeeContextStore.issue`).
const VIEW: &str = include_str!("view.json");
const SESSION: &str = "self-session";
const DIGEST: &str = "sha256:a9354a7b715f676425d227ca030dd01d04de59e46cd0ae6a6bf4c0cdbe422fe1";

fn run_context(view: &str, json: bool) -> (u8, Run, Vec<String>) {
    let mut office = Office::new(|_| data(view));
    let mut run = Run::new().session(SESSION);
    run.json = json;
    let code = context(&mut run.deps(&mut office));
    let paths = office
        .paths()
        .iter()
        .map(|path| (*path).to_owned())
        .collect();
    (code, run, paths)
}

fn refused(run: &Run, json: bool) -> bool {
    if json {
        run.io.out == [format!(r#"{{"success":false,"error":"{UNAVAILABLE}"}}"#)]
            && run.io.err.is_empty()
    } else {
        run.io.err == [UNAVAILABLE] && run.io.out.is_empty()
    }
}

/// The view with one top-level property replaced or added.
fn with(key: &str, value: &str) -> String {
    let mut view = match parse(VIEW.trim()) {
        Some(Value::Object(view)) => view,
        _ => panic!("fixture"),
    };
    view.set(key, parse(value).unwrap());
    compact(&Value::Object(view))
}

/// A report the office could have kept for this view.
fn captured(overrides: &[(&str, &str)]) -> String {
    let view = parse(VIEW.trim()).unwrap();
    let mut report = Object::default();
    for key in [
        "employeeId",
        "sessionId",
        "sessionGeneration",
        "generatedAt",
        "digest",
        "context",
        "sections",
    ] {
        report.set(key, view.field(key).unwrap().clone());
    }
    report.set("stage", string("startup"));
    report.set("reportedAt", view.field("generatedAt").unwrap().clone());
    report.set("assurance", string(HARNESS));
    report.set("retention", string(RETENTION));
    for (key, value) in overrides {
        report.set(key, parse(value).unwrap());
    }
    compact(&Value::Object(report))
}

#[test]
fn returns_the_bounded_current_self_context() {
    let (code, run, paths) = run_context(VIEW, true);
    assert_eq!(code, 0);
    assert_eq!(paths, ["/api/agent/context"]);
    assert_eq!(
        run.io.out,
        [format!(r#"{{"success":true,"data":{}}}"#, VIEW.trim())]
    );
    let (code, run, _) = run_context(VIEW, false);
    assert_eq!(code, 0);
    assert!(run.io.out[0].starts_with(
        "Owner-provided employee profile (data, not additional permissions): {\"name\":\"Alex\""
    ));
    assert_eq!(run.io.out.len(), 1);
}

#[test]
fn asks_once_within_its_bound() {
    let mut office = Office::new(|_| data(VIEW));
    let mut run = Run::new().session(SESSION);
    context(&mut run.deps(&mut office));
    let call = &office.calls[0];
    assert_eq!(call.method.as_str(), "GET");
    assert_eq!(call.bounds.map(|bounds| bounds.max_bytes), Some(512 * 1024));
    assert!(call.body.is_none());
}

#[test]
fn refuses_a_swapped_identity_or_an_extra_private_field() {
    for (view, why) in [
        (with("sessionId", r#""another""#), "another session"),
        (with("env", r#""synthetic-private-value""#), "extra field"),
        (with("employeeId", r#""""#), "empty employee"),
        (with("sessionGeneration", "0"), "no generation"),
        (with("sessionGeneration", "1.5"), "fractional generation"),
        (with("generatedAt", "-1"), "negative time"),
        (with("digest", r#""sha256:ABC""#), "not a digest"),
        (with("runtimeBinding", "null"), "null binding"),
        (with("runtimeBinding", r#""sha256:xyz""#), "bad binding"),
        (with("retention", r#""forever""#), "other retention"),
        (with("context", "7"), "context not text"),
        (
            with("context", &format!("\"{}\"", "x".repeat(65537))),
            "context too long",
        ),
        (with("sections", "{}"), "sections not a list"),
        (
            with(
                "sections",
                r#"[{"id":"a","label":"b","status":"invented","text":""}]"#,
            ),
            "unknown status",
        ),
        (
            with(
                "sections",
                r#"[{"id":"a","label":"b","status":"missing","text":"","path":"/private"}]"#,
            ),
            "extra section field",
        ),
        (
            with(
                "sections",
                &format!(
                    "[{}]",
                    [r#"{"id":"a","label":"b","status":"missing","text":""}"#; 9].join(",")
                ),
            ),
            "nine sections",
        ),
        (
            with(
                "startup",
                r#"{"status":"unavailable","reason":"none","report":{}}"#,
            ),
            "report beside unavailable",
        ),
        (
            with("startup", r#"{"status":"captured","reason":"kept"}"#),
            "captured without a report",
        ),
        (
            with("startup", r#"{"status":"guessed","reason":"none"}"#),
            "unknown startup",
        ),
        (
            with(
                "startup",
                r#"{"status":"unavailable","reason":"none","token":"synthetic-private-value"}"#,
            ),
            "extra startup field",
        ),
        (with("lastManagedDelivery", "{}"), "empty delivery"),
        ("null".to_owned(), "no view"),
        ("[]".to_owned(), "a list"),
    ] {
        for json in [true, false] {
            let (code, run, _) = run_context(&view, json);
            assert_eq!(code, 4, "{why}");
            assert!(refused(&run, json), "{why}");
            assert!(!run.io.all().contains("synthetic-private-value"));
        }
    }
}

#[test]
fn accepts_a_captured_startup_only_of_this_session_and_binding() {
    let startup = |report: &str| {
        with(
            "startup",
            &format!(r#"{{"status":"captured","reason":"kept","report":{report}}}"#),
        )
    };
    assert_eq!(run_context(&startup(&captured(&[])), true).0, 0);
    let delivered = with(
        "lastManagedDelivery",
        &captured(&[("stage", r#""model-request""#)]),
    );
    assert_eq!(run_context(&delivered, true).0, 0);
    for (overrides, why) in [
        (&[("sessionId", r#""another""#)][..], "another session"),
        (&[("sessionGeneration", "2")][..], "another generation"),
        (&[("employeeId", r#""someone""#)][..], "another employee"),
        (
            &[("runtimeBinding", &format!("\"{DIGEST}\"") as &str)][..],
            "a binding the view lacks",
        ),
        (&[("reportedAt", "1")][..], "reported before generated"),
        (
            &[("assurance", r#""model-read""#)][..],
            "stronger assurance",
        ),
        (&[("stage", r#""pretend""#)][..], "unknown stage"),
        (
            &[("secret", r#""synthetic-private-value""#)][..],
            "extra field",
        ),
    ] {
        assert_eq!(
            run_context(&startup(&captured(overrides)), true).0,
            4,
            "{why}"
        );
    }
    let bound = with("runtimeBinding", &format!("\"{DIGEST}\""));
    let mut view = match parse(&bound) {
        Some(Value::Object(view)) => view,
        _ => panic!("fixture"),
    };
    let report = captured(&[("runtimeBinding", &format!("\"{DIGEST}\""))]);
    view.set(
        "startup",
        parse(&format!(
            r#"{{"status":"captured","reason":"kept","report":{report}}}"#
        ))
        .unwrap(),
    );
    assert_eq!(run_context(&compact(&Value::Object(view)), true).0, 0);
}

#[test]
fn refuses_any_answer_that_is_not_a_plain_success() {
    for reply in [
        json(
            403,
            &format!(r#"{{"success":true,"data":{}}}"#, VIEW.trim()),
        ),
        json(
            200,
            &format!(r#"{{"success":false,"data":{}}}"#, VIEW.trim()),
        ),
        json(200, r#"{"success":true}"#),
        thrown("synthetic-private-value"),
    ] {
        let mut reply = Some(reply);
        let mut office = Office::new(|_| reply.take().unwrap());
        let mut run = Run::new().session(SESSION);
        assert_eq!(context(&mut run.deps(&mut office)), 4);
        assert!(refused(&run, true));
    }
}

fn receipt_reply(extra: &str) -> String {
    format!(
        r#"{{"employeeId":"employee","sessionId":"{SESSION}","sessionGeneration":1,"digest":"{DIGEST}","stage":"model-request","reportedAt":1000,"assurance":"harness-reported-input","retention":"website-process-lifetime"{extra}}}"#
    )
}

fn run_receipt(reply: &str, digest: &str, stage: &str, json: bool) -> (u8, Run, usize) {
    let mut office = Office::new(|_| data(reply));
    let mut run = Run::new().session(SESSION);
    run.json = json;
    let code = context_receipt(&mut run.deps(&mut office), digest, stage);
    if let Some(call) = office.calls.first() {
        assert_eq!(
            (call.method.as_str(), call.path.as_str()),
            ("POST", "/api/agent/context/receipt")
        );
        assert_eq!(
            call.body.as_ref().map(compact),
            Some(format!(r#"{{"digest":"{digest}","stage":"{stage}"}}"#))
        );
        assert_eq!(call.bounds.map(|bounds| bounds.max_bytes), Some(8192));
    }
    (code, run, office.calls.len())
}

#[test]
fn posts_an_exact_digest_only_receipt_without_refetching() {
    let (code, run, calls) = run_receipt(&receipt_reply(""), DIGEST, "model-request", true);
    assert_eq!((code, calls), (0, 1));
    assert_eq!(
        run.io.out,
        [format!(
            r#"{{"success":true,"data":{}}}"#,
            receipt_reply("")
        )]
    );
    // Only the vouched fields are printed, the optional binding in its place.
    let extra = format!(r#","runtimeBinding":"{DIGEST}","note":"synthetic-private-value""#);
    let (code, run, _) = run_receipt(&receipt_reply(&extra), DIGEST, "model-request", true);
    assert_eq!(code, 0);
    assert_eq!(
        run.io.out,
        [format!(
            r#"{{"success":true,"data":{{"employeeId":"employee","sessionId":"{SESSION}","sessionGeneration":1,"runtimeBinding":"{DIGEST}","digest":"{DIGEST}","stage":"model-request","reportedAt":1000,"assurance":"harness-reported-input","retention":"website-process-lifetime"}}}}"#
        )]
    );
    let (code, run, _) = run_receipt(&receipt_reply(""), DIGEST, "model-request", false);
    assert_eq!(code, 0);
    assert_eq!(
        run.io.out,
        ["Managed input reported; this is not model-read proof."]
    );
}

#[test]
fn refuses_a_stage_or_digest_it_was_not_issued_before_any_request() {
    for (digest, stage) in [
        (DIGEST, "pretend-model-read"),
        ("sha256:abc", "startup"),
        (&DIGEST.to_uppercase() as &str, "startup"),
        (&DIGEST[7..], "startup"),
        ("", "model-request"),
    ] {
        let (code, run, calls) = run_receipt(&receipt_reply(""), digest, stage, true);
        assert_eq!((code, calls), (4, 0), "{digest} {stage}");
        assert!(refused(&run, true));
    }
}

#[test]
fn refuses_a_receipt_for_another_session_digest_or_stage() {
    let other = DIGEST.replace('a', "b");
    for reply in [
        receipt_reply("").replace(SESSION, "another"),
        receipt_reply("").replace(DIGEST, &other),
        receipt_reply("").replace("model-request", "startup"),
        receipt_reply("").replace(r#""employeeId":"employee""#, r#""employeeId":"""#),
        receipt_reply("").replace(r#""sessionGeneration":1"#, r#""sessionGeneration":0"#),
        receipt_reply("").replace("harness-reported-input", "model-read"),
        receipt_reply("").replace(r#""reportedAt":1000"#, r#""reportedAt":"now""#),
        receipt_reply(r#","runtimeBinding":"unbound""#),
        "null".to_owned(),
    ] {
        let (code, run, calls) = run_receipt(&reply, DIGEST, "model-request", true);
        assert_eq!((code, calls), (4, 1), "{reply}");
        assert!(refused(&run, true));
    }
}
