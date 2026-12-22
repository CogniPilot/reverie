use super::*;
use crate::fixture::{Office, Run, json};

const ID: &str = "44444444-4444-4444-8444-444444444444";
const SESSION: &str = "own-session";
const EMPLOYEE: &str = "employee-one";
const REGISTERED: &str = r#"{"id":"44444444-4444-4444-8444-444444444444","name":"release","repositories":["example/project"],"registration":"registered","grant":"current","expiry":{"state":"unknown","reason":"not-recorded"},"repositoryAccess":{"state":"not-verified","basis":"owner-declared-labels"}}"#;
const MISSING: &str = r#"{"id":"44444444-4444-4444-8444-444444444444","registration":"missing","grant":"unavailable","repositories":[],"expiry":{"state":"unknown","reason":"not-recorded"},"repositoryAccess":{"state":"not-verified","basis":"owner-declared-labels"}}"#;

fn report(credentials: &str) -> String {
    format!(
        r#"{{"version":1,"employeeId":"{EMPLOYEE}","sessionId":"{SESSION}","visibility":"current-employee-grants-only","registrationAuthority":"owner-only","credentials":[{credentials}]}}"#
    )
}

/// The office of the TypeScript fixture: a secret-adjacent error beside every status reply.
fn office<'a>(code: u16, data: Option<String>) -> Office<'a> {
    Office::new(move |request| {
        if request.path == "/api/board/identity" {
            return json(
                200,
                &format!(
                    r#"{{"success":true,"data":{{"identity":{{"kind":"agent","employeeId":"{EMPLOYEE}","sessionId":"{SESSION}","ids":["{ID}"]}}}}}}"#
                ),
            );
        }
        let data = data
            .as_ref()
            .map_or(String::new(), |data| format!(r#""data":{data},"#));
        json(
            code,
            &format!(
                r#"{{"success":{},{data}"error":"expired SECRET at /private/token","errorCode":"SECRET"}}"#,
                code == 200
            ),
        )
    })
}

fn run_with(office: &mut Office<'_>, plain: bool) -> (u8, Run) {
    let mut run = Run::new().session(SESSION);
    run.json = !plain;
    let code = status(&mut run.deps(office));
    (code, run)
}

fn leaks(run: &Run) -> bool {
    let printed = run.io.all();
    [
        "SECRET",
        "/private",
        "expired",
        "someone-else",
        "another-session",
    ]
    .iter()
    .any(|word| printed.contains(word))
}

#[test]
fn performs_only_bounded_own_gets_and_no_material_install_or_probe_request() {
    let mut office = office(200, Some(report(REGISTERED)));
    let (code, run) = run_with(&mut office, false);
    assert_eq!(code, 0);
    assert_eq!(
        run.io.out,
        [format!(
            r#"{{"success":true,"version":1,"employeeId":"{EMPLOYEE}","sessionId":"{SESSION}","visibility":"current-employee-grants-only","registrationAuthority":"owner-only","credentials":[{{"id":"{ID}","expiry":{{"state":"unknown","reason":"not-recorded"}},"repositoryAccess":{{"state":"not-verified","basis":"owner-declared-labels"}},"registration":"registered","grant":"current","name":"release","repositories":["example/project"]}}],"note":"{NOTE}"}}"#
        )]
    );
    // Identity comes from the identity-only route, never the whole Board.
    assert_eq!(
        office.paths(),
        ["/api/board/identity", "/api/publication/credentials/status"]
    );
    for call in &office.calls {
        assert_eq!(call.method.as_str(), "GET");
        assert!(call.bounds.is_some() && call.body.is_none());
    }
    assert!(
        office.calls[0]
            .bounds
            .is_some_and(|bounds| bounds.max_bytes <= 16 * 1024)
    );
    assert!(!leaks(&run));
}

#[test]
fn reports_typed_unavailability_without_secret_adjacent_errors() {
    for (code, reason, exit) in [
        (403, "forbidden", 4),
        (404, "unsupported-server", 1),
        (503, "unavailable", 1),
    ] {
        let (status, run) = run_with(&mut office(code, None), false);
        assert_eq!(status, exit);
        assert_eq!(
            run.io.out,
            [format!(
                r#"{{"success":false,"availability":"unknown","reason":"{reason}","error":"{ERROR}","note":"{NOTE}"}}"#
            )]
        );
        assert!(!leaks(&run));
        let (status, run) = run_with(&mut office(code, None), true);
        assert_eq!(status, exit);
        assert_eq!(run.io.err, [format!("{ERROR} {reason}. {NOTE}")]);
    }
}

#[test]
fn refuses_mismatched_or_unsafe_status() {
    let forged = REGISTERED.replace(
        r#"{"state":"not-verified","basis":"owner-declared-labels"}"#,
        r#"{"state":"verified"}"#,
    );
    let token = report(REGISTERED).replace(r#"{"version":1,"#, r#"{"token":"SECRET","version":1,"#);
    for (mode, data) in [
        (
            "foreign employee",
            report(REGISTERED).replace(EMPLOYEE, "someone-else"),
        ),
        (
            "foreign session",
            report(REGISTERED).replace(SESSION, "another-session"),
        ),
        ("extra material", token),
        (
            "future version",
            report(REGISTERED).replace(r#""version":1"#, r#""version":2"#),
        ),
        ("forged verified", report(&forged)),
        (
            "missing but current",
            report(&MISSING.replace("unavailable", "current")),
        ),
        (
            "claims non-expiry",
            report(&REGISTERED.replace(
                r#"{"state":"unknown","reason":"not-recorded"}"#,
                r#"{"state":"valid"}"#,
            )),
        ),
        ("repeated id", report(&format!("{REGISTERED},{REGISTERED}"))),
        (
            "named missing",
            report(&MISSING.replace(r#""registration""#, r#""name":"release","registration""#)),
        ),
        (
            "missing with repositories",
            report(&MISSING.replace("[]", r#"["example/project"]"#)),
        ),
        (
            "path name",
            report(&REGISTERED.replace(r#""release""#, r#""/secret/name""#)),
        ),
        (
            "path repository",
            report(&REGISTERED.replace("example/project", "/private/token")),
        ),
        (
            "not an id",
            report(&REGISTERED.replace(ID, "44444444-4444-0444-8444-444444444444")),
        ),
    ] {
        let (code, run) = run_with(&mut office(200, Some(data)), false);
        assert_eq!(code, 1, "{mode}");
        assert!(
            run.io.out[0].contains(r#""reason":"invalid-response""#),
            "{mode}"
        );
        assert!(!leaks(&run), "{mode}");
    }
}

#[test]
fn an_identity_the_board_denies_or_misreports_is_never_a_status() {
    for (code, body, exit, reason) in [
        (403, r#"{"success":false}"#.to_owned(), 4, "forbidden"),
        (401, r#"{"success":false}"#.to_owned(), 4, "forbidden"),
        (
            200,
            r#"{"success":true,"data":{"identity":{"kind":"owner"}}}"#.to_owned(),
            1,
            "invalid-response",
        ),
        (
            200,
            format!(
                r#"{{"success":true,"data":{{"identity":{{"kind":"agent","employeeId":"{EMPLOYEE}","sessionId":"other"}}}}}}"#
            ),
            1,
            "invalid-response",
        ),
    ] {
        let mut office = Office::new(|_| json(code, &body));
        let (status, run) = run_with(&mut office, false);
        assert_eq!(status, exit);
        assert!(run.io.out[0].contains(&format!(r#""reason":"{reason}""#)));
        assert_eq!(office.calls.len(), 1);
    }
    let mut office = Office::new(|_| crate::fixture::thrown("SECRET"));
    let (status, run) = run_with(&mut office, false);
    assert_eq!(status, 1);
    assert!(run.io.out[0].contains(r#""reason":"unavailable""#) && !leaks(&run));
}

#[test]
fn an_empty_success_states_its_visibility_limit() {
    let (code, run) = run_with(&mut office(200, Some(report(""))), true);
    assert_eq!(code, 0);
    assert_eq!(
        run.io.out,
        ["No current own publication grants are configured.", NOTE]
    );
    assert!(NOTE.contains("does not enumerate the owner registry or credentials elsewhere"));
    assert!(!run.io.all().contains("release"));
}

#[test]
fn prints_one_line_for_each_own_grant() {
    let both = format!("{REGISTERED},{}", MISSING.replace("4444-8444", "4444-9444"));
    let (code, run) = run_with(&mut office(200, Some(report(&both))), true);
    assert_eq!(code, 0);
    assert_eq!(
        run.io.out,
        [
            "release: registration registered; grant current; expiry unknown; repository access not verified (example/project)\n44444444-4444-4444-9444-444444444444: registration missing; grant unavailable; expiry unknown; repository access not verified",
            NOTE
        ]
    );
}

#[test]
fn accepts_the_identifiers_the_schema_accepted() {
    for (id, expected) in [
        (ID, true),
        ("00000000-0000-0000-0000-000000000000", true),
        ("ffffffff-ffff-ffff-ffff-ffffffffffff", true),
        ("FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF", false),
        ("44444444-4444-9444-8444-444444444444", false),
        ("44444444-4444-4444-7444-444444444444", false),
        ("44444444-4444-8444-B444-444444444444", true),
        ("not-an-id", false),
    ] {
        assert_eq!(rfc_uuid(id), expected, "{id}");
    }
}
