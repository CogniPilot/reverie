//! `reverie agent credentials status`: the availability of this employee's own grants. Reads no
//! local file and fetches no material.
use super::valid_name;
use crate::{
    api::Request,
    json::{Lookup, Object, Value, compact, object, string},
    ui::{Deps, exit},
};

const NOTE: &str = "Only current own grants are visible; this does not enumerate the owner registry or credentials elsewhere. Expiry is not recorded by this store. Repository labels are owner-declared, not verified GitHub access. Registration remains owner-only; no repository probe or credential installation was performed.";
const ERROR: &str = "Current named publication credential metadata could not be verified.";

#[derive(Clone, Copy)]
enum Reason {
    Forbidden,
    UnsupportedServer,
    Unreachable,
    InvalidResponse,
}

impl Reason {
    fn as_str(self) -> &'static str {
        match self {
            Self::Forbidden => "forbidden",
            Self::UnsupportedServer => "unsupported-server",
            Self::Unreachable => "unavailable",
            Self::InvalidResponse => "invalid-response",
        }
    }
}

/// An object with exactly these properties.
fn strict<'a>(value: Option<&'a Value>, keys: &[&str]) -> Option<&'a Object> {
    match value {
        Some(Value::Object(object))
            if object.len() == keys.len() && keys.iter().all(|key| object.get(key).is_some()) =>
        {
            Some(object)
        }
        _ => None,
    }
}

fn literals(value: Option<&Value>, pairs: &[(&str, &str)]) -> bool {
    let keys: Vec<&str> = pairs.iter().map(|(key, _)| *key).collect();
    strict(value, &keys).is_some_and(|object| {
        pairs
            .iter()
            .all(|(key, text)| object.get(key).is_text(text))
    })
}

/// An RFC 9562 identifier of any version, or the nil or max one.
fn rfc_uuid(id: &str) -> bool {
    let bytes = id.as_bytes();
    super::valid_id(id)
        && (matches!(bytes[14], b'1'..=b'8')
            && matches!(bytes[19], b'8' | b'9' | b'a' | b'b' | b'A' | b'B')
            || id == "00000000-0000-0000-0000-000000000000"
            || id == "ffffffff-ffff-ffff-ffff-ffffffffffff")
}

/// `^[A-Za-z0-9_.-]{1,100}/[A-Za-z0-9_.-]{1,100}$`
fn labelled_repository(repository: &str) -> bool {
    let part = |text: &str| {
        (1..=100).contains(&text.len())
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    };
    repository
        .split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

struct Entry {
    id: String,
    /// A registered grant's name; a missing registration has none.
    name: Option<String>,
    repositories: Vec<String>,
}

fn entry(value: &Value) -> Option<Entry> {
    let registered = value.field("registration").is_text("registered");
    let keys: &[&str] = if registered {
        &[
            "id",
            "expiry",
            "repositoryAccess",
            "registration",
            "grant",
            "name",
            "repositories",
        ]
    } else {
        &[
            "id",
            "expiry",
            "repositoryAccess",
            "registration",
            "grant",
            "repositories",
        ]
    };
    let object = strict(Some(value), keys)?;
    let id = object.get("id").text().filter(|id| rfc_uuid(id))?;
    let facts = literals(
        object.get("expiry"),
        &[("state", "unknown"), ("reason", "not-recorded")],
    ) && literals(
        object.get("repositoryAccess"),
        &[
            ("state", "not-verified"),
            ("basis", "owner-declared-labels"),
        ],
    );
    let repositories = object
        .get("repositories")
        .items()?
        .iter()
        .map(|item| item.text().filter(|text| labelled_repository(text)))
        .collect::<Option<Vec<_>>>()?;
    let (grant, name, most) = if registered {
        let name = object.get("name").text().filter(|name| valid_name(name))?;
        ("current", Some(name), 50)
    } else {
        ("unavailable", None, 0)
    };
    let known = registered || object.get("registration").is_text("missing");
    (facts && known && object.get("grant").is_text(grant) && repositories.len() <= most).then_some(
        Entry {
            id,
            name,
            repositories,
        },
    )
}

struct Status {
    employee_id: Vec<u16>,
    session_id: Vec<u16>,
    credentials: Vec<Entry>,
}

const TOP: [&str; 6] = [
    "version",
    "employeeId",
    "sessionId",
    "visibility",
    "registrationAuthority",
    "credentials",
];

fn parse_status(value: Option<&Value>) -> Option<Status> {
    let object = strict(value, &TOP)?;
    let bounded = |key: &str| {
        object
            .get(key)
            .units()
            .filter(|units| (1..=200).contains(&units.len()))
            .map(<[u16]>::to_vec)
    };
    let rows = object
        .get("credentials")
        .items()
        .filter(|rows| rows.len() <= 64)?;
    let credentials = rows.iter().map(entry).collect::<Option<Vec<_>>>()?;
    let unique = credentials
        .iter()
        .enumerate()
        .all(|(index, entry)| credentials[..index].iter().all(|seen| seen.id != entry.id));
    let fixed = matches!(object.get("version"), Some(Value::Number(version)) if *version == 1.0)
        && object
            .get("visibility")
            .is_text("current-employee-grants-only")
        && object.get("registrationAuthority").is_text("owner-only");
    (fixed && unique).then_some(())?;
    Some(Status {
        employee_id: bounded("employeeId")?,
        session_id: bounded("sessionId")?,
        credentials,
    })
}

fn entry_json(entry: &Entry) -> Value {
    let mut fields = vec![
        ("id", string(&entry.id)),
        (
            "expiry",
            object([
                ("state", string("unknown")),
                ("reason", string("not-recorded")),
            ]),
        ),
        (
            "repositoryAccess",
            object([
                ("state", string("not-verified")),
                ("basis", string("owner-declared-labels")),
            ]),
        ),
    ];
    match &entry.name {
        Some(name) => {
            fields.push(("registration", string("registered")));
            fields.push(("grant", string("current")));
            fields.push(("name", string(name)));
        }
        None => {
            fields.push(("registration", string("missing")));
            fields.push(("grant", string("unavailable")));
        }
    }
    fields.push((
        "repositories",
        crate::json::strings(entry.repositories.iter().map(String::as_str)),
    ));
    object(fields)
}

fn read(deps: &mut Deps<'_>) -> Result<Status, Reason> {
    // Identity only: the full Board grows with every card and once outgrew this command's bound.
    let request = Request::get("/api/board/identity").bounded(16 * 1024, 10_000);
    let identity = deps
        .api
        .request(deps.context, &request)
        .map_err(|_| Reason::Unreachable)?;
    if matches!(identity.status, 401 | 403) {
        return Err(Reason::Forbidden);
    }
    let actor = identity.data().field("identity");
    let employee = actor
        .field("employeeId")
        .units()
        .filter(|id| !id.is_empty());
    let agent = identity.status == 200
        && identity.success()
        && actor.field("kind").is_text("agent")
        && actor.field("sessionId").is_text(&deps.context.self_id);
    let Some(employee) = employee.filter(|_| agent).map(<[u16]>::to_vec) else {
        return Err(Reason::InvalidResponse);
    };
    let request = Request::get("/api/publication/credentials/status").bounded(128 * 1024, 10_000);
    let response = deps
        .api
        .request(deps.context, &request)
        .map_err(|_| Reason::Unreachable)?;
    if response.status != 200 || !response.success() {
        return Err(match response.status {
            401 | 403 => Reason::Forbidden,
            404 => Reason::UnsupportedServer,
            _ => Reason::Unreachable,
        });
    }
    parse_status(response.data())
        .filter(|status| {
            status.employee_id == employee
                && status
                    .session_id
                    .iter()
                    .copied()
                    .eq(deps.context.self_id.encode_utf16())
        })
        .ok_or(Reason::InvalidResponse)
}

fn line(entry: &Entry) -> String {
    let repositories = if entry.repositories.is_empty() {
        String::new()
    } else {
        format!(" ({})", entry.repositories.join(", "))
    };
    let (registration, grant) = match entry.name {
        Some(_) => ("registered", "current"),
        None => ("missing", "unavailable"),
    };
    format!(
        "{}: registration {registration}; grant {grant}; expiry unknown; repository access not verified{repositories}",
        entry.name.as_deref().unwrap_or(&entry.id)
    )
}

/// `reverie agent credentials status`
pub(crate) fn status(deps: &mut Deps<'_>) -> u8 {
    let status = match read(deps) {
        Ok(status) => status,
        Err(reason) => {
            let reason_text = reason.as_str();
            if deps.json {
                deps.io.out(&compact(&object([
                    ("success", Value::Bool(false)),
                    ("availability", string("unknown")),
                    ("reason", string(reason_text)),
                    ("error", string(ERROR)),
                    ("note", string(NOTE)),
                ])));
            } else {
                deps.io.err(&format!("{ERROR} {reason_text}. {NOTE}"));
            }
            return if matches!(reason, Reason::Forbidden) {
                exit::REFUSED
            } else {
                exit::ERROR
            };
        }
    };
    if deps.json {
        deps.out_json(&object([
            ("success", Value::Bool(true)),
            ("version", Value::Number(1.0)),
            ("employeeId", Value::String(status.employee_id.clone())),
            ("sessionId", Value::String(status.session_id.clone())),
            ("visibility", string("current-employee-grants-only")),
            ("registrationAuthority", string("owner-only")),
            (
                "credentials",
                Value::Array(status.credentials.iter().map(entry_json).collect()),
            ),
            ("note", string(NOTE)),
        ]));
        return exit::OK;
    }
    if status.credentials.is_empty() {
        deps.io
            .out("No current own publication grants are configured.");
    } else {
        let lines: Vec<String> = status.credentials.iter().map(line).collect();
        deps.io.out(&lines.join("\n"));
    }
    deps.io.out(NOTE);
    exit::OK
}

#[cfg(test)]
mod tests;
