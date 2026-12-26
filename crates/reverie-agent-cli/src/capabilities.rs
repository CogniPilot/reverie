//! `reverie agent capabilities`: the current authenticated grants, the supported commands and the
//! names of local credential references. Writes nothing and reads no token.
use crate::{
    api::{Failed, Request},
    commands,
    credentials::{fetch_granted, references, valid_name},
    json::{Lookup, Object, Value, display, object, pretty, string, strings, truthy},
    ui::{Deps, exit},
};

const GITHUB_CREDENTIAL_DIRECTORY: &str = ".config/reverie/credentials/github";
const GITHUB_NOTE: &str = "Local reference names only; paths are omitted. Other locations are not searched. Presence does not prove a current grant or repository access.";
const VERIFIED_NOTE: &str = "These named PAT grants permit retrieval only. Repository descriptions are owner-declared; GitHub enforces the actual token permissions. Revoking a grant prevents new retrieval, not use of a previously copied token.";
const UNAVAILABLE_NOTE: &str = "Current named PAT grants could not be verified. Local credential files do not establish a current grant.";
const OLDER_NOTE: &str = "This CLI is older than the server: it lacks the commands listed. In a laptop, reverie runs the office's own client whenever the office can hand it over, and the office rebuilds a laptop whose client cannot follow it between turns; meanwhile reverie agent api <METHOD> <route> calls the route a missing command would.";
const CURRENT_NOTE: &str =
    "This CLI has every command the server CLI has (or the server predates this check).";
const CONTEXT: &str = "A decision request is not approval to execute its proposed action. Check current grants again after role/session changes or an actual refusal. Documentation and job titles grant no authority.";
const HANDBOOK: &str = "/handbook/operations";
const MEMORY_GUIDE: &str = "/handbook/memory";
const UNKNOWN_GRANT: &str = "unknown (server does not report this grant)";

/// The commands the report names, in the order it lists them.
const COMMANDS: [(&str, &str); 23] = [
    (
        "fileDecision",
        "reverie board decision add \"<request>\" --id <stable-id> --where \"<source room>\" --option \"<choice 1>\" --option \"<choice 2>\" --recommend \"<choice 1>\" --json",
    ),
    ("inspectBoard", "reverie board show --json"),
    ("plans", "reverie plans --json"),
    ("blockedMoves", "reverie agent plan-move blocked --json"),
    (
        "inspectMoveRecovery",
        "reverie agent plan-move recovery-status <move-id> --json",
    ),
    (
        "recoverExistingMove",
        "reverie agent plan-move recover-existing <move-id> --json",
    ),
    (
        "refreshRuntime",
        "reverie agent plan-move request \"<current-account-id>\" --restart --id \"<stable-id>\" --json",
    ),
    (
        "officeEnter",
        "reverie agent office \"<employee-id>\" --in --json",
    ),
    (
        "officeLeave",
        "reverie agent office \"<employee-id>\" --out --json",
    ),
    (
        "restartEmployee",
        "reverie agent restart-employee \"<employee-id>\" --json",
    ),
    (
        "employeeModel",
        "reverie agent model \"<employee-id>\" [\"<model-id>\"] --json",
    ),
    (
        "wakeEmployee",
        "reverie agent wake-employee \"<employee-id>\" --json",
    ),
    (
        "reconnectViewer",
        "reverie agent reconnect-viewer \"<employee-id>\" --json",
    ),
    (
        "viewerStatus",
        "reverie agent viewer-status \"<employee-id>\" --json",
    ),
    (
        "forcePlanMove",
        "reverie agent plan-move force \"<account-id>\" --employee \"<employee-id>\" --id \"<stable-operation-id>\" --handoff-file \"<durable-handoff-path>\" --json",
    ),
    (
        "inspectTeamMoveRecovery",
        "reverie agent plan-move recovery-status \"<move-id>\" --employee \"<employee-id>\" --json",
    ),
    (
        "recoverTeamMove",
        "reverie agent plan-move recover-existing \"<move-id>\" --employee \"<employee-id>\" --json",
    ),
    (
        "cancelWaitingMove",
        "reverie agent plan-move cancel-recovery \"<move-id>\" --employee \"<employee-id>\" --json",
    ),
    ("channels", "reverie agent chat rooms --json"),
    (
        "readChannel",
        "reverie agent chat read --room \"<name or ID>\" -n 20 --json",
    ),
    (
        "publicationCredentials",
        "reverie agent credentials list --json",
    ),
    (
        "publicationCredentialStatus",
        "reverie agent credentials status --json",
    ),
    (
        "installPublicationCredential",
        "reverie agent credentials install \"<name>\" --json",
    ),
];

fn command(key: &str) -> &'static str {
    COMMANDS
        .iter()
        .find(|(name, _)| *name == key)
        .map_or("", |(_, text)| text)
}

/// The local reference names. An unavailable or unsafe directory gives none, and no search, token
/// read or file system error.
fn local_references(deps: &Deps<'_>) -> Vec<String> {
    let home = match deps.env.filled("REVERIE_AGENT_HOME") {
        Some(home) => Some(home.to_owned()),
        None => deps.env.home(),
    };
    home.and_then(|home| references::names(&format!("{home}/{GITHUB_CREDENTIAL_DIRECTORY}")).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|name| valid_name(name))
        .collect()
}

/// Whether the report has every field this command reads without guessing.
fn current_report(capabilities: Option<&Value>) -> bool {
    let kind = capabilities.field("identity").field("kind");
    let board = capabilities.field("board");
    (kind.is_text("owner") || kind.is_text("agent"))
        && ["createDecision", "clearDecision", "manageBoard"]
            .iter()
            .all(|key| board.field(key).boolean().is_some())
        && capabilities
            .field("company")
            .field("planPreconditions")
            .units()
            .is_some()
}

fn website(capabilities: &Value) -> Value {
    let redeploy = if capabilities.field("officeUpdate").is_text("prepared-v1") {
        object([
            ("status", string("unknown")),
            (
                "reason",
                string(
                    "Requires a current boxed laptop and a one-use owner grant for the exact prepared release.",
                ),
            ),
            ("endpoint", string("POST /api/company/office-update")),
            (
                "body",
                object([
                    ("operation", string("<operation-id>")),
                    ("image", string("sha256:<image-id>")),
                    ("confirmed", Value::Bool(true)),
                ]),
            ),
            (
                "next",
                string(
                    "Check the host deployment receipt for completion. See /handbook/operations.",
                ),
            ),
        ])
    } else {
        object([
            ("status", string("unavailable")),
            (
                "reason",
                string(
                    "The isolated-laptop updater is not yet connected to a reviewed host image-swap executor. A restart does not install source.",
                ),
            ),
            (
                "next",
                string(
                    "Prepare the exact source/image acceptance handoff for the owner-appointed host operator. See /handbook/operations.",
                ),
            ),
        ])
    };
    object([
        (
            "restart",
            object([
                ("status", string("unknown")),
                (
                    "reason",
                    string(
                        "Separate host maintenance-session grant; company and Board permissions do not grant it.",
                    ),
                ),
                ("endpoint", string("POST /api/system/restart-website")),
                ("body", object([("confirmed", Value::Bool(true))])),
            ]),
        ),
        ("redeploy", redeploy),
    ])
}

/// What the named grants are now, or that they could not be verified.
struct Publication {
    verified: bool,
    credentials: Value,
    names: Vec<String>,
}

fn publication(deps: &mut Deps<'_>, identity: Option<&Value>) -> Publication {
    match fetch_granted(deps, identity) {
        Ok(list) => Publication {
            verified: true,
            credentials: list.metadata(false),
            names: list.credentials.into_iter().map(|c| c.name).collect(),
        },
        Err(_) => Publication {
            verified: false,
            credentials: Value::Array(Vec::new()),
            names: Vec::new(),
        },
    }
}

impl Publication {
    fn note(&self) -> &'static str {
        if self.verified {
            VERIFIED_NOTE
        } else {
            UNAVAILABLE_NOTE
        }
    }

    fn json(&self) -> Value {
        object([
            (
                "status",
                string(if self.verified {
                    "verified"
                } else {
                    "unavailable"
                }),
            ),
            ("credentials", self.credentials.clone()),
            ("note", string(self.note())),
        ])
    }
}

fn allowed(value: Option<&Value>) -> &'static str {
    if truthy(value) { "allowed" } else { "denied" }
}

/// A grant an older server may not report at all.
fn reported(value: Option<&Value>) -> &'static str {
    match value.boolean() {
        Some(true) => "allowed",
        Some(false) => "denied",
        None => UNKNOWN_GRANT,
    }
}

fn plain(
    deps: &mut Deps<'_>,
    capabilities: &Value,
    missing: &[String],
    github: &[String],
    grants: &Publication,
) {
    let identity = capabilities.field("identity");
    let board = capabilities.field("board");
    let company = capabilities.field("company");
    let mut say = |line: String| deps.io.out(&line);
    say(format!(
        "{} \u{b7} current session {}",
        display(identity.field("name")),
        display(identity.field("sessionId"))
    ));
    let build = capabilities.field("build");
    if truthy(build) {
        let revision = match build.field("revision") {
            None | Some(Value::Null) => "revision unavailable".to_owned(),
            other => display(other),
        };
        say(format!(
            "Office {} \u{b7} {revision}",
            display(build.field("version"))
        ));
    }
    if !missing.is_empty() {
        let shown: Vec<&str> = missing.iter().take(12).map(String::as_str).collect();
        say(format!(
            "! This CLI is older than the server and lacks {} command{}: {}{}. reverie agent api <METHOD> <route> calls the route a missing command would.",
            missing.len(),
            if missing.len() == 1 { "" } else { "s" },
            shown.join(", "),
            if missing.len() > 12 { ", ..." } else { "" }
        ));
    }
    say(format!(
        "Board decision cards: {}; clear: {} \u{2014} {}",
        allowed(board.field("createDecision")),
        allowed(board.field("clearDecision")),
        display(board.field("reason"))
    ));
    say(format!(
        "File an issue: {}; manage board tasks and schedule: {}",
        allowed(board.field("fileIssue")),
        allowed(board.field("manageBoard"))
    ));
    if board.field("editBoardIssues").boolean().is_some() {
        say(format!(
            "Update own board work: {}. Only the verified owner answers decision requests.",
            allowed(board.field("editBoardIssues"))
        ));
    }
    let recover = allowed(company.field("recoverEmployees"));
    say(format!(
        "Office attendance/restarts: {}; recover colleagues: {recover}; move own plan: {}; manage team plans: {}",
        reported(company.field("manageOffice")),
        allowed(company.field("moveOwnPlan")),
        allowed(company.field("managePlans"))
    ));
    say(format!(
        "Viewer-only recovery: {recover} through the explicit recoverEmployees grant; current same-owner SID/generation, native health and asynchronous revocation checks still apply. Use viewer-status to inspect refusals/backoff."
    ));
    say("Forced plan/provider transfer requires the applicable explicit Move own plan or Manage plans grant, fresh native office proof, a stable operation ID and a truthful durable operator handoff. Unknown delivery/stop outcomes remain fenced; no owner identity or agent approval is synthesized.".into());
    say(format!(
        "Plan preconditions: {}",
        display(company.field("planPreconditions"))
    ));
    say(format!(
        "Canonical team Goal management: {}",
        reported(company.field("manageGoals"))
    ));
    let goal = match company.field("goalPreconditions") {
        None | Some(Value::Null) => "Requires verified Goal identity, private company storage and current grants. Provider-native goals use their own controls.".to_owned(),
        other => display(other),
    };
    say(format!("Goal preconditions: {goal}"));
    say(format!(
        "Set employee models: {}; read or set with {}",
        reported(company.field("manageModels")),
        command("employeeModel")
    ));
    plain_references(deps, github, grants);
}

/// The closing lines: what is installed here, what is granted, and the commands to use.
fn plain_references(deps: &mut Deps<'_>, github: &[String], grants: &Publication) {
    let mut say = |line: String| deps.io.out(&line);
    say("Website restart: host grant must be checked. Redeploy: host operator required; restart does not install new code.".into());
    let names = if github.is_empty() {
        "none in the supported location".to_owned()
    } else {
        github.join(", ")
    };
    say(format!(
        "GitHub credential reference names: {names}. {GITHUB_NOTE}"
    ));
    let named = match (grants.verified, grants.names.is_empty()) {
        (false, _) => "unavailable".to_owned(),
        (true, true) => "none".to_owned(),
        (true, false) => grants.names.join(", "),
    };
    say(format!("Named PAT grants: {named}. {}", grants.note()));
    say(format!(
        "PATs: {}; availability: {}; install privately: {}",
        command("publicationCredentials"),
        command("publicationCredentialStatus"),
        command("installPublicationCredential")
    ));
    say(format!("Decision command: {}", command("fileDecision")));
    say(format!(
        "Channels: {}; read: {}. Memory: {MEMORY_GUIDE}",
        command("channels"),
        command("readChannel")
    ));
    say(format!("{CONTEXT} Handbook: {HANDBOOK}"));
}

/// The whole report: the server's own, then what this client adds.
fn report(
    capabilities: &Value,
    missing: &[String],
    github: &[String],
    grants: &Publication,
) -> Value {
    let mut report = match capabilities {
        Value::Object(object) => object.clone(),
        _ => Object::default(),
    };
    let note = if missing.is_empty() {
        CURRENT_NOTE
    } else {
        OLDER_NOTE
    };
    report.set(
        "cliCompatibility",
        object([
            ("missing", strings(missing.iter().map(String::as_str))),
            ("note", string(note)),
        ]),
    );
    report.set("website", website(capabilities));
    let bindings = github.iter().map(|name| object([("name", string(name))]));
    report.set(
        "github",
        object([
            ("bindings", Value::Array(bindings.collect())),
            ("note", string(GITHUB_NOTE)),
        ]),
    );
    report.set("publication", grants.json());
    report.set(
        "commands",
        object(COMMANDS.iter().map(|(key, text)| (*key, string(text)))),
    );
    report.set("context", string(CONTEXT));
    report.set("handbook", string(HANDBOOK));
    report.set("memoryGuide", string(MEMORY_GUIDE));
    Value::Object(report)
}

/// `reverie agent capabilities`
pub(crate) fn capabilities(deps: &mut Deps<'_>) -> Result<u8, Failed> {
    // The capability report alone, not the whole Board, which grows with every card. A server
    // that predates the route answers 404 and is asked for the Board as before.
    let request = Request::get("/api/board/capabilities").bounded(64 * 1024, 10_000);
    let mut response = deps.api.request(deps.context, &request)?;
    if response.status == 404 {
        let board = Request::get("/api/board").timeout_ms(10_000);
        response = deps.api.request(deps.context, &board)?;
    }
    if !response.success() {
        // An error body can hold a path beside a secret; report only the transport status.
        let error = format!(
            "Capabilities could not be verified: HTTP {}. Do not guess grants from a title or old chat.",
            response.status
        );
        let code = if matches!(response.status, 401 | 403) {
            exit::REFUSED
        } else {
            exit::ERROR
        };
        return Ok(deps.fail_plain(&error, code));
    }
    let Some(capabilities) = response
        .data()
        .field("capabilities")
        .filter(|c| current_report(Some(c)))
    else {
        deps.io.err("This server predates the capabilities report. Read /handbook/permissions and ask the operator to update it; no permissions were inferred.");
        return Ok(exit::ERROR);
    };
    let identity = capabilities.field("identity");
    if !identity.field("kind").is_text("agent")
        || !identity.field("sessionId").is_text(&deps.context.self_id)
    {
        deps.io.err("Authenticated caller differs from this agent session. Check your office phone/session binding; do not reuse another identity.");
        return Ok(exit::REFUSED);
    }
    // The report carries names only; a path is never part of it.
    let github = local_references(deps);
    let grants = publication(deps, identity);
    // A seat CLI older than the server lacks commands the server's own CLI has; say which, since
    // the version string cannot.
    let missing = commands::missing(capabilities.field("cli").field("commands"));
    if deps.json {
        deps.io
            .out(&pretty(&report(capabilities, &missing, &github, &grants)));
    } else {
        plain(deps, capabilities, &missing, &github, &grants);
    }
    Ok(exit::OK)
}

#[cfg(test)]
mod tests;
