use super::*;
use crate::{
    api::Reply,
    fixture::{Office, Run, data, json, thrown},
};

const EMPLOYEE: &str = "b70db8c4-2f39-43d0-95e6-6c1851bea5b9";
const SESSION: &str = "99999999-9999-4999-8999-999999999999";
const SELF: &str = "33333333-3333-4333-8333-333333333333";

fn employee(extra: &str) -> String {
    format!(
        r#"{{"id":"{EMPLOYEE}","sessionId":"{SESSION}","name":"Alex","sessionGeneration":4,"onVacation":false,"desiredRunning":true{extra}}}"#
    )
}

fn company(employees: &str) -> Reply {
    data(&format!(r#"{{"employees":[{employees}]}}"#))
}

/// An office that answers each request with the next reply and fails any further one.
fn answering<'a>(replies: Vec<Reply>) -> Office<'a> {
    let mut replies = replies.into_iter();
    Office::new(move |_| {
        replies
            .next()
            .unwrap_or_else(|| thrown("Unexpected request"))
    })
}

struct Outcome {
    code: u8,
    run: Run,
    calls: Vec<(String, String, Option<String>)>,
}

fn sent(office: &Office<'_>) -> Vec<(String, String, Option<String>)> {
    office
        .calls
        .iter()
        .map(|call| {
            (
                call.method.as_str().to_owned(),
                call.path.clone(),
                call.body.as_ref().map(compact),
            )
        })
        .collect()
}

fn run_office(replies: Vec<Reply>, id: &str, action: Action, json: bool) -> Outcome {
    let mut office = answering(replies);
    let mut run = Run::new().session(SELF);
    run.json = json;
    let code = office_command(&mut run, &mut office, id, action);
    Outcome {
        code,
        run,
        calls: sent(&office),
    }
}

fn office_command(run: &mut Run, office: &mut Office<'_>, id: &str, action: Action) -> u8 {
    office_fn(&mut run.deps(office), id, action)
}

use super::office as office_fn;

#[test]
fn makes_one_exact_attendance_transition() {
    for action in [Action::In, Action::Out] {
        let out = action == Action::Out;
        let saved = employee("").replace(
            r#""onVacation":false,"desiredRunning":true"#,
            &format!(r#""onVacation":{out},"desiredRunning":{}"#, !out),
        );
        let startup = if out {
            ""
        } else {
            r#","startup":{"state":"started"}"#
        };
        let result = format!(r#"{{"employee":{saved}{startup}}}"#);
        let outcome = run_office(
            vec![company(&employee("")), data(&result)],
            EMPLOYEE,
            action,
            true,
        );
        assert_eq!(outcome.code, 0);
        assert_eq!(
            outcome.calls,
            [
                ("GET".to_owned(), "/api/company".to_owned(), None),
                (
                    "POST".to_owned(),
                    format!("/api/company/employees/{EMPLOYEE}/vacation"),
                    Some(format!(r#"{{"enabled":{out}}}"#))
                ),
            ]
        );
        assert_eq!(outcome.run.io.out, std::slice::from_ref(&result));
        let plain = run_office(
            vec![company(&employee("")), data(&result)],
            EMPLOYEE,
            action,
            false,
        );
        let line = if out {
            format!("Employee {EMPLOYEE} is out of office.")
        } else {
            format!(
                "Employee {EMPLOYEE} is in office; startup started. Check native status before assigning work."
            )
        };
        assert_eq!(plain.run.io.out, [line]);
    }
}

#[test]
fn reports_blocked_startup_as_saved_attendance_but_not_success() {
    let result = format!(
        r#"{{"employee":{},"startup":{{"state":"blocked","reason":"capacity"}}}}"#,
        employee("")
    );
    let outcome = run_office(
        vec![company(&employee("")), data(&result)],
        EMPLOYEE,
        Action::In,
        true,
    );
    assert_eq!(outcome.code, 4);
    assert_eq!(outcome.run.io.out, [result]);
    assert_eq!(outcome.calls.len(), 2);
}

#[test]
fn confirms_only_the_selected_current_session_for_a_restart() {
    for force in [false, true] {
        let result = format!(
            r#"{{"employee":{},"sessionId":"{SESSION}","recovery":"normal-launch-requested"}}"#,
            employee("")
        );
        let outcome = run_office(
            vec![company(&employee("")), data(&result)],
            EMPLOYEE,
            Action::Restart { force },
            false,
        );
        assert_eq!(outcome.code, 0);
        let body = if force {
            format!(r#"{{"forceRestart":true,"confirmSessionId":"{SESSION}"}}"#)
        } else {
            "{}".to_owned()
        };
        assert_eq!(
            outcome.calls[1],
            (
                "POST".to_owned(),
                format!("/api/company/employees/{EMPLOYEE}/restart"),
                Some(body)
            )
        );
        assert_eq!(
            outcome.run.io.out,
            [format!(
                "Normal restart requested for employee {EMPLOYEE}; native readiness is not proved by this reply."
            )]
        );
    }
}

#[test]
fn refuses_names_prefixes_and_unconfirmed_bindings_before_dispatch() {
    for id in ["Alex", &EMPLOYEE[..8], &EMPLOYEE.to_uppercase()] {
        let outcome = run_office(vec![], id, Action::Out, false);
        assert_eq!(outcome.code, 4);
        assert!(outcome.calls.is_empty());
        assert_eq!(outcome.run.io.err, [NOT_AN_ID]);
    }
    let twice = format!("{0},{0}", employee(""));
    for employees in [
        String::new(),
        twice,
        employee("").replace(r#""sessionGeneration":4,"#, ""),
        employee("").replace(r#""sessionGeneration":4"#, r#""sessionGeneration":0"#),
        employee("").replace(SESSION, "unknown"),
    ] {
        let outcome = run_office(vec![company(&employees)], EMPLOYEE, Action::In, false);
        assert_eq!(outcome.code, 4, "{employees}");
        assert_eq!(outcome.calls.len(), 1);
        assert_eq!(
            outcome.run.io.err,
            [
                "A unique current employee/session/generation binding could not be confirmed. Nothing was requested."
            ]
        );
    }
}

#[test]
fn preserves_a_real_denial_and_a_lost_reply_without_replay() {
    let denied = run_office(
        vec![
            company(&employee("")),
            json(
                403,
                r#"{"success":false,"error":"Office permission revoked"}"#,
            ),
        ],
        EMPLOYEE,
        Action::Out,
        true,
    );
    assert_eq!(denied.code, 4);
    assert_eq!(denied.run.io.err, ["Office permission revoked"]);
    assert!(denied.run.io.out.is_empty());
    let lost = run_office(
        vec![company(&employee("")), thrown("lost reply")],
        EMPLOYEE,
        Action::In,
        false,
    );
    assert_eq!(lost.code, 1);
    assert_eq!(
        lost.run.io.err,
        [
            "Employee operation outcome is unconfirmed. It was not retried; read current status before another action."
        ]
    );
    assert_eq!(lost.calls.len(), 2);
    for (status, code) in [(401, 4), (403, 4), (500, 1)] {
        let unread = run_office(
            vec![json(status, r#"{"success":false}"#)],
            EMPLOYEE,
            Action::In,
            false,
        );
        assert_eq!(unread.code, code);
        assert_eq!(
            unread.run.io.err,
            ["Current company bindings could not be read."]
        );
    }
    let down = run_office(vec![thrown("down")], EMPLOYEE, Action::In, false);
    assert_eq!(down.code, 1);
    assert_eq!(
        down.run.io.err,
        ["Current company bindings could not be read. Nothing was requested."]
    );
    for (status, code) in [(409, 4), (500, 1)] {
        let refused = run_office(
            vec![company(&employee("")), json(status, r#"{"success":false}"#)],
            EMPLOYEE,
            Action::Out,
            false,
        );
        assert_eq!(refused.code, code);
        assert_eq!(
            refused.run.io.err,
            ["Employee operation was refused or unconfirmed."]
        );
    }
}

#[test]
fn never_accepts_another_employee_session_generation_or_attendance_as_confirmation() {
    for saved in [
        employee("").replace(EMPLOYEE, SESSION),
        employee("").replace(SESSION, SELF),
        employee("").replace(r#""sessionGeneration":4"#, r#""sessionGeneration":5"#),
        employee("").replace(r#""onVacation":false"#, r#""onVacation":true"#),
        employee("").replace(r#""desiredRunning":true"#, r#""desiredRunning":1"#),
    ] {
        let result = format!(r#"{{"employee":{saved},"startup":{{"state":"started"}}}}"#);
        let outcome = run_office(
            vec![company(&employee("")), data(&result)],
            EMPLOYEE,
            Action::In,
            true,
        );
        assert_eq!(outcome.code, 1, "{saved}");
        assert!(outcome.run.io.out.is_empty());
        assert_eq!(outcome.calls.len(), 2);
    }
    let unknown = format!(
        r#"{{"employee":{},"startup":{{"state":"queued"}}}}"#,
        employee("")
    );
    let outcome = run_office(
        vec![company(&employee("")), data(&unknown)],
        EMPLOYEE,
        Action::In,
        true,
    );
    assert_eq!(outcome.code, 1);
    assert_eq!(
        outcome.run.io.err,
        ["Office attendance was saved, but startup status is unconfirmed. It was not retried."]
    );
}

#[test]
fn does_not_take_a_generic_success_for_a_restart_confirmation() {
    let result = format!(r#"{{"employee":{}}}"#, employee(""));
    let outcome = run_office(
        vec![company(&employee("")), data(&result)],
        EMPLOYEE,
        Action::Restart { force: false },
        true,
    );
    assert_eq!(outcome.code, 1);
    assert!(outcome.run.io.out.is_empty());
    assert_eq!(
        outcome.run.io.err,
        ["Restart result is unconfirmed. It was not retried; inspect current status."]
    );
}

fn run_model(
    replies: Vec<Reply>,
    id: &str,
    chosen: Option<&str>,
    effort: Option<&str>,
    json: bool,
) -> Outcome {
    let mut office = answering(replies);
    let mut run = Run::new().session(SELF);
    run.json = json;
    let code = model(&mut run.deps(&mut office), id, chosen, effort).unwrap_or(99);
    Outcome {
        code,
        run,
        calls: sent(&office),
    }
}

#[test]
fn reads_with_get_and_chooses_with_put() {
    let read = run_model(
        vec![data(
            r#"{"name":"Stan","supported":true,"live":"Fable 5.2","state":"none"}"#,
        )],
        EMPLOYEE,
        None,
        None,
        false,
    );
    assert_eq!(read.code, 0);
    assert_eq!(
        read.calls,
        [(
            "GET".to_owned(),
            format!("/api/company/employees/{EMPLOYEE}/model"),
            None
        )]
    );
    assert_eq!(read.run.io.out, ["Stan: running Fable 5.2."]);
    let status = r#"{"name":"Stan","supported":true,"live":"Fable 5.2","target":"claude-opus-5-5","state":"pending","reason":"something is typed in its composer","preferred":{"model":"claude-opus-5-5","by":"employee Burt"}}"#;
    let choose = run_model(
        vec![data(status)],
        EMPLOYEE,
        Some("claude-opus-5-5"),
        Some("high"),
        true,
    );
    assert_eq!(choose.code, 0);
    assert_eq!(
        choose.calls,
        [(
            "PUT".to_owned(),
            format!("/api/company/employees/{EMPLOYEE}/model"),
            Some(r#"{"model":"claude-opus-5-5","effort":"high"}"#.to_owned())
        )]
    );
    assert_eq!(choose.run.io.out, [status]);
    let plain = run_model(
        vec![data(status)],
        EMPLOYEE,
        Some("claude-opus-5-5"),
        None,
        false,
    );
    assert_eq!(
        plain.calls[0].2.as_deref(),
        Some(r#"{"model":"claude-opus-5-5"}"#)
    );
    assert_eq!(
        plain.run.io.out,
        [
            "Stan: running Fable 5.2; chosen claude-opus-5-5 by employee Burt; pending: something is typed in its composer."
        ]
    );
}

#[test]
fn refuses_a_name_a_malformed_model_and_a_stray_effort_before_any_request() {
    let long = "a".repeat(101);
    for (id, chosen, effort) in [
        ("Stan", None, None),
        (EMPLOYEE, Some("-opus"), None),
        (EMPLOYEE, Some("opus\r/clear"), None),
        (EMPLOYEE, Some(""), None),
        (EMPLOYEE, Some(long.as_str()), None),
        (EMPLOYEE, None, Some("high")),
        (EMPLOYEE, Some("opus"), Some("ultracode")),
    ] {
        let outcome = run_model(vec![], id, chosen, effort, false);
        assert_eq!(outcome.code, 4, "{id} {chosen:?} {effort:?}");
        assert!(outcome.calls.is_empty());
        assert_eq!(outcome.run.io.err.len(), 1);
    }
    assert!(valid_model("claude-opus-5-5[1m]") && valid_model("a.b_c"));
    let stray = run_model(vec![], EMPLOYEE, None, Some("high"), false);
    assert_eq!(
        stray.run.io.err,
        ["--effort needs a model and one of low, medium, high, xhigh, max."]
    );
}

#[test]
fn passes_a_refusal_through_and_exits_nonzero_on_a_failed_switch() {
    let refused = run_model(
        vec![json(
            403,
            r#"{"success":false,"error":"Employee model permission is required"}"#,
        )],
        EMPLOYEE,
        Some("opus"),
        None,
        false,
    );
    assert_eq!(refused.code, 4);
    assert_eq!(
        refused.run.io.err,
        ["Employee model permission is required"]
    );
    let failed = run_model(
        vec![data(
            r#"{"name":"Stan","supported":true,"target":"opus","state":"failed","reason":"not confirmed"}"#,
        )],
        EMPLOYEE,
        Some("opus"),
        None,
        false,
    );
    assert_eq!(failed.code, 1);
    assert_eq!(
        failed.run.io.out,
        ["Stan: running an unreported model; failed: not confirmed."]
    );
    for (status, code) in [(400, 4), (404, 4), (409, 4), (500, 1), (502, 1)] {
        let other = run_model(
            vec![json(status, r#"{"success":false}"#)],
            EMPLOYEE,
            None,
            None,
            false,
        );
        assert_eq!(other.code, code);
        assert_eq!(other.run.io.err, ["Refused."]);
    }
    let unread = run_model(vec![thrown("down")], EMPLOYEE, None, None, false);
    assert_eq!(
        (unread.code, unread.run.io.err[0].as_str()),
        (1, "The model could not be read.")
    );
    let lost = run_model(vec![thrown("down")], EMPLOYEE, Some("opus"), None, false);
    assert_eq!(
        lost.run.io.err,
        ["The outcome is unconfirmed. It was not retried; read the model before choosing again."]
    );
}

#[test]
fn describes_each_state_in_one_line() {
    let line = |status: &str| describe(crate::json::parse(status).as_ref()).ok().unwrap();
    // Date.UTC(2026, 10, 26, 4, 2)
    assert_eq!(
        line(
            r#"{"name":"Stan","supported":true,"live":"Opus 5.5","target":"claude-opus-5-5","state":"applied","fallback":{"to":"claude-opus-5-5","family":"fable","restore":"claude-fable-5-2","restoreAt":1795665720000}}"#
        ),
        "Stan: running Opus 5.5; on claude-opus-5-5 after the fable limit, back to claude-fable-5-2 after 2026-11-26T04:02:00.000Z; applied."
    );
    assert_eq!(
        line(r#"{"employeeId":"e-1","fallback":{"to":"opus"}}"#),
        "e-1: running an unreported model; on opus after the model limit, back to nothing named after the reset."
    );
    assert_eq!(line("{}"), "Employee: running an unreported model.");
    assert_eq!(
        line(r#"{"name":"Stan","supported":false,"live":"x"}"#),
        "Stan: this employee's CLI does not take a model this way."
    );
    assert_eq!(
        line(r#"{"name":"Stan","preferred":{"model":"opus","effort":"max"}}"#),
        "Stan: running an unreported model; chosen opus (effort max) by unknown."
    );
}

#[test]
fn writes_a_time_as_to_iso_string_does() {
    for (millis, expected) in [
        (0.0, "1970-01-01T00:00:00.000Z"),
        (1_795_665_720_000.0, "2026-11-26T04:02:00.000Z"),
        (951_782_400_123.0, "2000-02-29T00:00:00.123Z"),
        (-1.0, "1969-12-31T23:59:59.999Z"),
        (1_709_251_199_999.5, "2024-02-29T23:59:59.999Z"),
        (253_402_300_800_000.0, "+010000-01-01T00:00:00.000Z"),
        (-62_198_755_200_000.0, "-000001-01-01T00:00:00.000Z"),
    ] {
        assert_eq!(iso_time(millis).as_deref(), Some(expected), "{millis}");
    }
    assert!(iso_time(f64::NAN).is_none() && iso_time(8.64e15 + 1.0).is_none());
}
