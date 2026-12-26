use super::*;
use crate::{
    fixture::{Home, Office, Run, data, json},
    json::parse,
};
use std::{cell::RefCell, fs, os::unix::fs::PermissionsExt};

const SESSION: &str = "self-session";
const SNAPSHOT: &str = r#"{"checkedAt":1,"identity":{"kind":"agent","sessionId":"self-session","employeeId":"employee-one","name":"Jester"},"board":{"read":true,"fileIssue":true,"createDecision":true,"manageBoard":false,"clearDecision":true,"reason":"Owner-made coordinator membership."},"company":{"manageOffice":false,"recoverEmployees":true,"moveOwnPlan":false,"managePlans":false,"planPreconditions":"Grant only; target/runtime checks remain."}}"#;
const NO_GRANTS: &str =
    r#"{"employeeId":"employee-one","sessionId":"self-session","credentials":[]}"#;

/// The office: the current snapshot for the capability routes, `grants` for the credential list.
fn office<'a>(snapshot: &'a RefCell<String>, grants: &'a str) -> Office<'a> {
    Office::new(move |request| {
        if request.path == "/api/publication/credentials" {
            return data(grants);
        }
        data(&format!(
            r#"{{"capabilities":{},"roster":[{{"sessionId":"self-session","coordinator":true}}]}}"#,
            snapshot.borrow()
        ))
    })
}

fn report_of(office: &mut Office<'_>, json: bool) -> (u8, Run) {
    let mut run = Run::new().session(SESSION);
    run.json = json;
    let code = capabilities(&mut run.deps(office)).ok().unwrap();
    (code, run)
}

fn plain(snapshot: &str) -> String {
    let snapshot = RefCell::new(snapshot.to_owned());
    let (code, run) = report_of(&mut office(&snapshot, NO_GRANTS), false);
    assert_eq!(code, 0);
    assert!(run.io.err.is_empty());
    run.io.out.join("\n")
}

fn with_company(extra: &str) -> String {
    SNAPSHOT.replace(
        r#""managePlans":false,"#,
        &format!(r#""managePlans":false,{extra}"#),
    )
}

#[test]
fn reports_goal_management_its_revocation_and_an_older_server() {
    let preconditions = "Canonical Goal broker, current same-owner bindings and exact CAS required; not provider-native /goal.";
    let allowed = plain(&with_company(&format!(
        r#""manageGoals":true,"goalPreconditions":"{preconditions}","#
    )));
    assert!(allowed.contains("Canonical team Goal management: allowed"));
    assert!(allowed.contains(&format!("Goal preconditions: {preconditions}")));
    assert!(
        plain(&with_company(r#""manageGoals":false,"#))
            .contains("Canonical team Goal management: denied")
    );
    let older = plain(SNAPSHOT);
    assert!(
        older.contains(
            "Canonical team Goal management: unknown (server does not report this grant)"
        )
    );
    assert!(older.contains("Goal preconditions: Requires verified Goal identity, private company storage and current grants. Provider-native goals use their own controls."));
}

#[test]
fn reports_the_model_grant_its_revocation_and_an_older_server() {
    for (extra, word) in [
        (r#""manageModels":true,"#, "allowed"),
        (r#""manageModels":false,"#, "denied"),
        ("", "unknown (server does not report this grant)"),
    ] {
        let text = plain(&with_company(extra));
        assert!(
            text.contains(&format!(
                "Set employee models: {word}; read or set with reverie agent model \"<employee-id>\" [\"<model-id>\"] --json"
            )),
            "{text}"
        );
    }
}

#[test]
fn uses_the_authenticated_snapshot_performs_only_get_and_sees_a_revoked_grant() {
    let snapshot = RefCell::new(SNAPSHOT.to_owned());
    let mut office = office(&snapshot, NO_GRANTS);
    let (code, first) = report_of(&mut office, true);
    assert_eq!(code, 0);
    let report = parse(&first.io.out[0]).unwrap();
    let text = |value: Option<&Value>| value.text().unwrap();
    assert_eq!(
        report.field("board").field("createDecision").boolean(),
        Some(true)
    );
    assert_eq!(
        report.field("company").field("manageOffice").boolean(),
        Some(false)
    );
    assert_eq!(
        report.field("company").field("moveOwnPlan").boolean(),
        Some(false)
    );
    let commands = report.field("commands");
    assert!(text(commands.field("refreshRuntime")).contains("--restart"));
    assert_eq!(
        text(commands.field("officeEnter")),
        r#"reverie agent office "<employee-id>" --in --json"#
    );
    assert_eq!(
        text(commands.field("wakeEmployee")),
        r#"reverie agent wake-employee "<employee-id>" --json"#
    );
    assert_eq!(
        text(report.field("website").field("redeploy").field("status")),
        "unavailable"
    );
    assert_eq!(
        text(report.field("website").field("restart").field("status")),
        "unknown"
    );

    *snapshot.borrow_mut() = SNAPSHOT
        .replace(r#""createDecision":true"#, r#""createDecision":false"#)
        .replace(
            r#""checkedAt":1"#,
            r#""checkedAt":2,"officeUpdate":"prepared-v1""#,
        );
    let (code, second) = report_of(&mut office, true);
    assert_eq!(code, 0);
    let report = parse(&second.io.out[0]).unwrap();
    assert_eq!(
        report.field("board").field("createDecision").boolean(),
        Some(false)
    );
    let redeploy = report.field("website").field("redeploy");
    assert_eq!(text(redeploy.field("status")), "unknown");
    assert_eq!(
        text(redeploy.field("endpoint")),
        "POST /api/company/office-update"
    );
    assert_eq!(
        office.paths(),
        [
            "/api/board/capabilities",
            "/api/publication/credentials",
            "/api/board/capabilities",
            "/api/publication/credentials"
        ]
    );
    // The capability report alone, bounded, never the whole Board.
    assert!(
        office.calls[0]
            .bounds
            .is_some_and(|bounds| bounds.max_bytes <= 64 * 1024)
    );
    for call in &office.calls {
        assert_eq!(call.method.as_str(), "GET");
        assert!(call.body.is_none());
    }
}

#[test]
fn prints_the_whole_report_as_the_node_client_did() {
    let snapshot = RefCell::new(SNAPSHOT.to_owned());
    let (_, run) = report_of(&mut office(&snapshot, NO_GRANTS), true);
    let printed = &run.io.out[0];
    // The server's report first and unchanged, then what this client adds, two-space indented.
    assert!(
        printed.starts_with("{\n  \"checkedAt\": 1,\n  \"identity\": {\n    \"kind\": \"agent\",")
    );
    let keys: Vec<&str> = printed
        .lines()
        .filter(|line| line.starts_with("  \""))
        .map(|line| line[3..].split('"').next().unwrap())
        .collect();
    assert_eq!(
        keys,
        [
            "checkedAt",
            "identity",
            "board",
            "company",
            "cliCompatibility",
            "website",
            "github",
            "publication",
            "commands",
            "context",
            "handbook",
            "memoryGuide"
        ]
    );
    assert!(printed.contains(&format!(
        "  \"cliCompatibility\": {{\n    \"missing\": [],\n    \"note\": \"{CURRENT_NOTE}\"\n  }},"
    )));
    assert!(printed.contains(&format!(
        "  \"github\": {{\n    \"bindings\": [],\n    \"note\": \"{GITHUB_NOTE}\"\n  }},"
    )));
    assert!(printed.contains(&format!("  \"publication\": {{\n    \"status\": \"verified\",\n    \"credentials\": [],\n    \"note\": \"{VERIFIED_NOTE}\"\n  }},")));
    assert!(printed.ends_with(&format!("  \"context\": \"{CONTEXT}\",\n  \"handbook\": \"/handbook/operations\",\n  \"memoryGuide\": \"/handbook/memory\"\n}}")));
}

#[test]
fn asks_an_older_server_without_the_capability_route_for_the_board() {
    let mut office = Office::new(|request| match request.path.as_str() {
        "/api/board/capabilities" => json(404, r#"{"success":false}"#),
        "/api/publication/credentials" => data(NO_GRANTS),
        _ => data(&format!(r#"{{"capabilities":{SNAPSHOT}}}"#)),
    });
    let (code, run) = report_of(&mut office, true);
    assert_eq!(code, 0);
    let report = parse(&run.io.out[0]).unwrap();
    assert_eq!(
        report.field("board").field("createDecision").boolean(),
        Some(true)
    );
    assert_eq!(
        office.paths(),
        [
            "/api/board/capabilities",
            "/api/board",
            "/api/publication/credentials"
        ]
    );
}

#[test]
fn refuses_to_infer_grants_from_roster_title_or_a_forged_session() {
    let other = RefCell::new(SNAPSHOT.replace(
        r#""sessionId":"self-session""#,
        r#""sessionId":"other-agent""#,
    ));
    let (code, run) = report_of(&mut office(&other, NO_GRANTS), true);
    assert_eq!(code, 4);
    assert!(run.io.err[0].starts_with("Authenticated caller differs from this agent session."));
    assert!(run.io.out.is_empty());

    let mut roster_only =
        Office::new(|_| data(r#"{"roster":[{"sessionId":"self-session","coordinator":true}]}"#));
    let (code, run) = report_of(&mut roster_only, true);
    assert_eq!(code, 1);
    assert!(run.io.err[0].contains("no permissions were inferred"));

    // An older broad Board report is not relabelled as full authority.
    for field in [
        r#""clearDecision":true,"#,
        r#""manageBoard":false,"#,
        r#","planPreconditions":"Grant only; target/runtime checks remain.""#,
    ] {
        let old = RefCell::new(SNAPSHOT.replace(field, ""));
        let (code, run) = report_of(&mut office(&old, NO_GRANTS), true);
        assert_eq!(code, 1, "{field}");
        assert!(run.io.err[0].contains("no permissions were inferred"));
    }
    let owner = RefCell::new(SNAPSHOT.replace(r#""kind":"agent""#, r#""kind":"owner""#));
    assert_eq!(report_of(&mut office(&owner, NO_GRANTS), true).0, 4);
}

#[test]
fn reports_a_real_refusal_without_converting_it_into_a_deny_all_report() {
    for (status, exit) in [(403, 4), (401, 4), (500, 1)] {
        let mut office = Office::new(|_| {
            json(
                status,
                r#"{"success":false,"error":"Unknown caller session SECRET /private/owner"}"#,
            )
        });
        let (code, run) = report_of(&mut office, true);
        assert_eq!(code, exit);
        assert_eq!(
            run.io.out,
            [format!(
                r#"{{"success":false,"error":"Capabilities could not be verified: HTTP {status}. Do not guess grants from a title or old chat."}}"#
            )]
        );
        let (code, run) = report_of(&mut office, false);
        assert_eq!(code, exit);
        assert_eq!(
            run.io.err,
            [format!(
                "Capabilities could not be verified: HTTP {status}. Do not guess grants from a title or old chat."
            )]
        );
        assert!(!run.io.all().contains("SECRET") && !run.io.all().contains("/private"));
    }
    let mut run = Run::new().session(SESSION);
    let mut down = Office::new(|_| crate::fixture::thrown("connect ECONNREFUSED"));
    assert!(capabilities(&mut run.deps(&mut down)).is_err());
}

#[test]
fn reports_named_grant_metadata_without_retrieving_or_printing_material() {
    let grants = r#"{"employeeId":"employee-one","sessionId":"self-session","credentials":[{"id":"44444444-4444-4444-8444-444444444444","name":"project-publish","repositories":["example/project"],"createdAt":1,"updatedAt":1,"token":"SYNTHETIC-SECRET-MUST-NOT-PRINT","label":"/private/free-form-label"}]}"#;
    let snapshot = RefCell::new(SNAPSHOT.to_owned());
    let mut office = office(&snapshot, grants);
    let (code, run) = report_of(&mut office, true);
    assert_eq!(code, 0);
    let report = parse(&run.io.out[0]).unwrap();
    let publication = report.field("publication");
    assert!(publication.field("status").is_text("verified"));
    assert_eq!(
        crate::json::compact(publication.field("credentials").unwrap()),
        r#"[{"id":"44444444-4444-4444-8444-444444444444","name":"project-publish","repositories":["example/project"],"createdAt":1,"updatedAt":1}]"#
    );
    assert!(
        report
            .field("commands")
            .field("installPublicationCredential")
            .text()
            .unwrap()
            .contains("credentials install")
    );
    assert!(
        report
            .field("commands")
            .field("publicationCredentialStatus")
            .is_text("reverie agent credentials status --json")
    );
    let all = run.io.all();
    assert!(!all.contains("SYNTHETIC-SECRET") && !all.contains("/private/"));
    assert!(
        office
            .calls
            .iter()
            .all(|call| call.method.as_str() == "GET" && !call.path.contains("/material"))
    );
    let (_, human) = report_of(&mut office, false);
    assert!(human.io.out.join("\n").contains(&format!(
        "Named PAT grants: project-publish. {VERIFIED_NOTE}"
    )));
}

#[test]
fn says_when_the_named_grants_could_not_be_verified() {
    let snapshot = RefCell::new(SNAPSHOT.to_owned());
    let mut office = office(
        &snapshot,
        r#"{"employeeId":"someone-else","sessionId":"self-session","credentials":[]}"#,
    );
    let (code, run) = report_of(&mut office, true);
    assert_eq!(code, 0);
    let report = parse(&run.io.out[0]).unwrap();
    assert!(
        report
            .field("publication")
            .field("status")
            .is_text("unavailable")
    );
    assert!(
        report
            .field("publication")
            .field("note")
            .is_text(UNAVAILABLE_NOTE)
    );
    let (_, human) = report_of(&mut office, false);
    assert!(human.io.out.join("\n").contains(&format!(
        "Named PAT grants: unavailable. {UNAVAILABLE_NOTE}"
    )));
}

#[test]
fn names_local_references_and_never_their_paths_or_bytes() {
    let home = Home::new("capabilities");
    let folder = home.join(GITHUB_CREDENTIAL_DIRECTORY);
    fs::create_dir_all(&folder).unwrap();
    for level in [
        ".config",
        ".config/reverie",
        ".config/reverie/credentials",
        GITHUB_CREDENTIAL_DIRECTORY,
    ] {
        fs::set_permissions(home.join(level), fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(folder.join("release.token"), "SECRET-SENTINEL-DO-NOT-READ").unwrap();
    fs::set_permissions(
        folder.join("release.token"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let snapshot = RefCell::new(SNAPSHOT.to_owned());
    let mut office = office(&snapshot, NO_GRANTS);
    let run_in = |office: &mut Office<'_>, json: bool| {
        let mut run = Run::new().session(SESSION).env(&[
            ("REVERIE_AGENT_HOME", home.path()),
            ("HOME", "/nonexistent"),
        ]);
        run.json = json;
        assert_eq!(capabilities(&mut run.deps(office)).ok(), Some(0));
        run.io.all()
    };
    let printed = run_in(&mut office, true);
    assert!(
        printed
            .contains("\"bindings\": [\n      {\n        \"name\": \"release\"\n      }\n    ],"),
        "{printed}"
    );
    assert!(!printed.contains(home.path()) && !printed.contains("SECRET"));
    let human = run_in(&mut office, false);
    assert!(human.contains(&format!(
        "GitHub credential reference names: release. {GITHUB_NOTE}"
    )));
    assert!(!human.contains(home.path()) && !human.contains("SECRET"));
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        run_in(&mut office, false)
            .contains("GitHub credential reference names: none in the supported location.")
    );
}

#[test]
fn gives_plain_language_commands_and_distinguishes_filing_from_approval() {
    let text = plain(SNAPSHOT);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "Jester \u{b7} current session self-session");
    assert_eq!(
        lines[1],
        "Board decision cards: allowed; clear: allowed \u{2014} Owner-made coordinator membership."
    );
    assert_eq!(
        lines[2],
        "File an issue: allowed; manage board tasks and schedule: denied"
    );
    assert_eq!(
        lines[3],
        "Office attendance/restarts: denied; recover colleagues: allowed; move own plan: denied; manage team plans: denied"
    );
    assert!(
        lines[4].starts_with(
            "Viewer-only recovery: allowed through the explicit recoverEmployees grant;"
        )
    );
    assert_eq!(
        lines[6],
        "Plan preconditions: Grant only; target/runtime checks remain."
    );
    assert!(text.contains("Decision command: reverie board decision add"));
    assert!(text.contains("not approval"));
    assert!(
        lines
            .last()
            .unwrap()
            .ends_with("Handbook: /handbook/operations")
    );
    assert!(text.contains("Channels: reverie agent chat rooms --json; read: reverie agent chat read --room \"<name or ID>\" -n 20 --json. Memory: /handbook/memory"));
    assert_eq!(lines.len(), 17);

    let with_build = plain(&SNAPSHOT.replace(
        r#""checkedAt":1,"#,
        r#""checkedAt":1,"build":{"version":"1.2.3","revision":null},"#,
    ));
    assert!(with_build.contains("\nOffice 1.2.3 \u{b7} revision unavailable\n"));
    let revised = plain(&SNAPSHOT.replace(
        r#""checkedAt":1,"#,
        r#""checkedAt":1,"build":{"version":"1.2.3","revision":"abc123"},"#,
    ));
    assert!(revised.contains("\nOffice 1.2.3 \u{b7} abc123\n"));
    let editing =
        plain(&SNAPSHOT.replace(r#""read":true,"#, r#""read":true,"editBoardIssues":true,"#));
    assert!(editing.contains(
        "\nUpdate own board work: allowed. Only the verified owner answers decision requests.\n"
    ));
}

fn with_server_commands(extra: &[&str]) -> String {
    let mut all = crate::commands::native();
    all.extend(extra.iter().map(|path| (*path).to_owned()));
    let list: Vec<String> = all.iter().map(|path| format!("\"{path}\"")).collect();
    SNAPSHOT.replace(
        r#""checkedAt":1,"#,
        &format!(
            r#""checkedAt":1,"cli":{{"commands":[{}]}},"#,
            list.join(",")
        ),
    )
}

#[test]
fn names_the_commands_the_server_client_has_and_this_one_lacks() {
    let snapshot = RefCell::new(with_server_commands(&["agent absent-a", "agent absent-b"]));
    let (_, run) = report_of(&mut office(&snapshot, NO_GRANTS), true);
    assert!(run.io.out[0].contains(&format!(
        "  \"cliCompatibility\": {{\n    \"missing\": [\n      \"agent absent-a\",\n      \"agent absent-b\"\n    ],\n    \"note\": \"{OLDER_NOTE}\"\n  }},"
    )));
    let one = plain(&with_server_commands(&["agent absent-a"]));
    assert!(one.contains("! This CLI is older than the server and lacks 1 command: agent absent-a. reverie agent api <METHOD> <route> calls the route a missing command would."));
    let two = plain(&with_server_commands(&["agent absent-a", "agent absent-b"]));
    assert!(two.contains("lacks 2 commands: agent absent-a, agent absent-b. reverie"));
    let many: Vec<String> = (0..13)
        .map(|index| format!("agent absent-{index:02}"))
        .collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    assert!(plain(&with_server_commands(&many)).contains("agent absent-11, .... reverie"));
}

#[test]
fn reports_nothing_missing_when_the_lists_match_or_the_server_predates_the_check() {
    for snapshot in [with_server_commands(&[]), SNAPSHOT.to_owned()] {
        let text = plain(&snapshot);
        assert!(!text.contains("older than the server"));
        let snapshot = RefCell::new(snapshot);
        let (_, run) = report_of(&mut office(&snapshot, NO_GRANTS), true);
        assert!(run.io.out[0].contains("\"missing\": [],"));
    }
}
