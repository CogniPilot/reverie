//! Read-only public Office commands. The server resolves identity and visibility.
mod employee;
use super::{FetchError, Response, http_uri, identity, request};
use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    fmt::Write as _,
    io::{self, IsTerminal, Read, Write},
    process::ExitCode,
};

#[derive(Parser)]
#[command(
    name = "reverie",
    about = "Inspect your Office without opening a browser",
    after_help = "Start here\n  reverie whoami                     Check the authenticated session\n  reverie channels list --json        Find channel names and IDs\n  reverie employees list              Check directory access\n  reverie employees show 'Casey Lee'  Look up one exact name\n  reverie inbox --session-stdin       Read human unread counts from the API\n  reverie office plans                Inspect visible provider quotas\n\nAuthentication\n  Set REVERIE_API_URL to HTTPS or loopback HTTP. A laptop uses its installed\n  identity. Humans pipe the reverie_owner token with --session-stdin. Never put\n  credentials on the command line. Reads do not acknowledge messages.\n\nAutomation\n  Most commands emit a versioned JSON result. Plans keeps its existing account\n  list and account object formats. See reverie office plans --help."
)]
struct Args {
    /// Emit a single versioned JSON result.
    #[arg(long, global = true)]
    json: bool,
    /// Read a human Office session from a pipe. Never pass the secret as an argument.
    #[arg(long, global = true)]
    session_stdin: bool,
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Show the authenticated human or current laptop session.
    Whoami,
    /// Look up the intended state of employees visible to this identity.
    #[command(
        subcommand,
        after_help = "Use an exact name or full employee ID. Quote names with spaces.\nExample  reverie employees show 'Casey Lee' --json\nA directory entry does not establish terminal readiness."
    )]
    Employees(employee::Action),
    /// Discover channels visible to this identity.
    Channels {
        #[command(subcommand)]
        command: Channels,
    },
    /// List channels with unread messages or mentions for this human, without marking them read.
    Inbox,
    /// Read usage and resets for the subscription plans your Office identity can see.
    #[command(
        after_help = "Examples\n  reverie office plans --json\n  reverie office plans show 'Codex Gmail'\n\nPass --session-stdin with a human session, or use your installed laptop\nidentity. Office grants determine which plans are visible. In JSON mode,\nlist returns an array and show returns the original account object.\nAn unsuccessful Plans read exits 1, with a JSON error when requested."
    )]
    Plans {
        #[command(subcommand)]
        command: Option<Plans>,
    },
}

#[derive(Subcommand)]
enum Plans {
    /// Read one visible plan by its exact label or ID, ignoring case.
    Show { name: String },
}

fn plans_path(action: &Option<Plans>) -> Result<String> {
    let mut path = String::from("/api/v1/plans?view=terminal");
    if let Some(Plans::Show { name }) = action {
        if name.encode_utf16().count() > 200 {
            return Err((
                "invalid_plan_name",
                "Plan labels and IDs are limited to 200 characters",
            ));
        }
        path.push_str("&name=");
        for byte in name.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                path.push(char::from(byte));
            } else {
                let _ = write!(path, "%{byte:02X}");
            }
        }
    }
    Ok(path)
}

fn plans_report(action: &Option<Plans>, data: &Value) -> Result<(Value, String)> {
    let result = &data["result"];
    let valid = match action {
        None => result.is_array(),
        Some(Plans::Show { .. }) => result.is_object(),
    };
    let text = data["text"].as_str().filter(|_| valid).ok_or(INVALID)?;
    Ok((result.clone(), text.to_owned()))
}

#[derive(Subcommand)]
enum Channels {
    /// List current channels without any message bodies.
    List,
}

#[derive(Deserialize, Serialize)]
struct Person {
    id: String,
    name: String,
    username: String,
    role: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Room {
    id: String,
    name: String,
    #[serde(skip_serializing)]
    archived_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unread: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mentions: Option<u64>,
}

#[derive(Deserialize)]
struct Rooms {
    #[serde(rename = "self")]
    session: Option<String>,
    rooms: Vec<Room>,
}

type Failure = (&'static str, &'static str);
type Result<T> = std::result::Result<T, Failure>;
const INVALID: Failure = ("invalid_response", "Unexpected Office response");
const AUTH: Failure = (
    "authentication_required",
    "Use an installed laptop identity or pipe your current human session with --session-stdin",
);

fn human_headers(mut input: impl Read) -> Result<String> {
    let mut raw = String::new();
    input
        .by_ref()
        .take(128)
        .read_to_string(&mut raw)
        .map_err(|_| AUTH)?;
    let raw = raw.strip_suffix('\n').unwrap_or(&raw);
    let token = raw.strip_prefix("reverie_owner=").unwrap_or(raw);
    if token.len() != 43
        || !token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(AUTH);
    }
    Ok(format!("Cookie: reverie_owner={token}\n"))
}

fn credentials(human: bool) -> Result<(Option<String>, String)> {
    if human {
        if io::stdin().is_terminal() || env::var_os("REVERIE_WORKER_IDENTITY_FILE").is_some() {
            return Err(AUTH);
        }
        return Ok((None, human_headers(io::stdin().lock())?));
    }
    let id = env::var("REVERIE_SESSION_ID").map_err(|_| AUTH)?;
    if id.is_empty()
        || id.len() > 100
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(AUTH);
    }
    let token = identity::selected().ok().flatten().ok_or(AUTH)?;
    let header = format!("X-Reverie-Parent-Session: {id}\nX-Reverie-Worker-Identity: {token}\n");
    Ok((Some(id), header))
}

fn base_url(url: &str) -> Result<&str> {
    let invalid = (
        "invalid_server",
        "Set REVERIE_API_URL to HTTPS or loopback HTTP",
    );
    let base = url.trim_end_matches('/');
    let uri = http_uri(base).map_err(|_| invalid)?;
    if uri.query().is_some()
        || base.contains('\\')
        || (uri.scheme_str() != Some("https")
            && !matches!(uri.host(), Some("localhost" | "127.0.0.1" | "[::1]")))
    {
        return Err(invalid);
    }
    Ok(base)
}

fn run(args: &Args) -> Result<(Value, String)> {
    let url = env::var("REVERIE_API_URL").unwrap_or_default();
    let base = base_url(&url)?;
    let (session, headers) = credentials(args.session_stdin)?;
    let plans_path;
    let path: &str = match (&args.command, &session) {
        (Action::Plans { command }, _) => {
            plans_path = self::plans_path(command)?;
            &plans_path
        }
        (Action::Employees(_), _) => "/api/company",
        (Action::Whoami, None) => "/api/office/me",
        (Action::Inbox, Some(_)) => {
            return Err((
                "human_required",
                "Use reverie agent chat summary for employee attention",
            ));
        }
        (_, Some(_)) => "/api/v1/chatrooms?member=self",
        (_, None) => "/api/v1/chatrooms",
    };
    // Never redirect a session credential or substitute another identity.
    let value = match request(&format!("{base}{path}"), &headers, "10") {
        Ok(Response::Data(v)) if v["success"] == true => v,
        Err(FetchError::Http(401 | 403)) => {
            return Err(("refused", "Office refused this identity or action"));
        }
        Err(FetchError::Http(404)) if matches!(args.command, Action::Plans { .. }) => {
            return Err((
                "plan_missing",
                "No matching plan is visible to this session",
            ));
        }
        Err(FetchError::Http(409)) if matches!(args.command, Action::Plans { .. }) => {
            return Err((
                "plan_ambiguous",
                "More than one visible plan has that label. Use the ID from reverie office plans --json",
            ));
        }
        _ => {
            return Err((
                "unavailable",
                "Office read failed. Check the server URL and connection",
            ));
        }
    };
    project(&args.command, session.as_deref(), &value["data"])
}

fn project(action: &Action, session: Option<&str>, data: &Value) -> Result<(Value, String)> {
    if let Action::Plans { command } = action {
        return plans_report(command, data);
    }
    if let Action::Employees(command) = action {
        return employee::report(command, data);
    }
    if matches!(action, Action::Whoami) && session.is_none() {
        let p: Person = serde_json::from_value(data["person"].clone()).map_err(|_| INVALID)?;
        return Ok((
            json!(p),
            format!("{:?} ({:?}) · {:?}", p.name, p.username, p.role),
        ));
    }
    let listing = Rooms::deserialize(data).map_err(|_| INVALID)?;
    if listing.session.as_deref() != session {
        return Err(INVALID);
    }
    if let (Action::Whoami, Some(id)) = (action, session) {
        return Ok((json!({"sessionId":id}), format!("Employee session {id:?}")));
    }
    let mut visible = Vec::new();
    let mut lines = Vec::new();
    for mut room in listing
        .rooms
        .into_iter()
        .filter(|r| r.archived_at.is_none())
    {
        let suffix = if session.is_some() {
            // The channel API's counters belong to humans.
            room.unread = None;
            room.mentions = None;
            String::new()
        } else {
            let unread = room.unread.ok_or(INVALID)?;
            let mentions = room.mentions.ok_or(INVALID)?;
            if matches!(action, Action::Inbox) && unread == 0 && mentions == 0 {
                continue;
            }
            format!(" · {unread} unread · {mentions} mentions")
        };
        lines.push(format!("{:?} ({:?}){suffix}", room.name, room.id));
        visible.push(room);
    }
    if lines.is_empty() {
        lines.push(
            if matches!(action, Action::Inbox) {
                "No unread channels."
            } else {
                "No current channels."
            }
            .into(),
        );
    }
    Ok((json!({"rooms":visible}), lines.join("\n")))
}

pub(crate) fn entry(raw: impl Iterator<Item = OsString>) -> ExitCode {
    let argv: Vec<_> = std::iter::once(OsString::from("reverie"))
        .chain(raw)
        .collect();
    let args = match Args::try_parse_from(&argv) {
        Ok(args) => args,
        Err(error) if error.use_stderr() && argv.iter().any(|arg| arg == "--json") => {
            let message = json!({"version":1,"success":false,"error":{"code":"usage","message":"Run reverie office --help for supported commands and arguments."}});
            let _ = writeln!(io::stdout().lock(), "{message}");
            return ExitCode::from(2);
        }
        Err(error) => error.exit(),
    };
    let plans = matches!(args.command, Action::Plans { .. });
    let (text, code) = match run(&args) {
        Ok((data, text)) => (
            match (args.json, plans) {
                (false, _) => text,
                (true, true) => data.to_string(),
                (true, false) => json!({"version":1,"success":true,"data":data}).to_string(),
            },
            0,
        ),
        Err((code, message)) => {
            let status = if plans {
                1
            } else if matches!(
                code,
                "refused"
                    | "authentication_required"
                    | "human_required"
                    | "employee_missing"
                    | "employee_ambiguous"
            ) {
                3
            } else {
                4
            };
            if !args.json {
                eprintln!("reverie: {message}");
                return ExitCode::from(status);
            }
            let error = if plans {
                json!({"success":false,"error":message})
            } else {
                json!({"version":1,"success":false,"error":{"code":code,"message":message}})
            };
            (error.to_string(), status)
        }
    };
    if writeln!(io::stdout().lock(), "{text}").is_err() {
        return ExitCode::from(4);
    }
    ExitCode::from(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_session_input_and_transport() {
        let key = "g".repeat(43);
        let cookie = format!("reverie_owner={key}");
        for value in [key.clone(), format!("{cookie}\n")] {
            assert_eq!(
                human_headers(value.as_bytes()).unwrap(),
                format!("Cookie: {cookie}\n")
            );
        }
        for value in ["x", &format!("{key}\nX: header"), &format!("{key};a=b")] {
            assert!(human_headers(value.as_bytes()).is_err());
        }
        for url in [
            "http://office.example",
            "https://owner@office.example",
            "http://localhost.example",
            "https://office.example/?t=1",
        ] {
            assert!(base_url(url).is_err());
        }
        assert!(base_url("http://127.0.0.1:3000").is_ok());
        assert!(base_url("https://office.example/company").is_ok());
    }

    #[test]
    fn inbox_projects_only_unread_active_rooms_and_escapes_control_characters() {
        let data = json!({"rooms":[
            {"id":"r","name":"a\n\u{1b}[31m","unread":0,"mentions":1,"lastMessage":"private"},
            {"id":"s","name":"quiet","unread":0,"mentions":0},
            {"id":"t","name":"old","unread":1,"mentions":1,"archivedAt":123}
        ]});
        let (out, text) = project(&Action::Inbox, None, &data).unwrap();
        assert_eq!(out["rooms"].as_array().unwrap().len(), 1);
        assert!(out["rooms"][0].get("lastMessage").is_none());
        assert!(!text.contains(['\n', '\u{1b}']));
        assert!(!text.contains("private"));
    }

    #[test]
    fn session_must_match_and_never_inherits_owner_counts() {
        let data =
            json!({"self":"agent","rooms":[{"id":"r","name":"chat","unread":10,"mentions":1}]});
        let list = Action::Channels {
            command: Channels::List,
        };
        assert!(project(&list, None, &data).is_err());
        assert!(project(&list, Some("other"), &data).is_err());
        let (out, _) = project(&list, Some("agent"), &data).unwrap();
        assert_eq!(out["rooms"][0], json!({"id":"r","name":"chat"}));
    }
}
