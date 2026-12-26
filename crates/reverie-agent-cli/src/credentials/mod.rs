//! Named publication credentials: what this employee is granted, and one private local copy.
//! Material is never decoded into a diagnostic or an output line.
mod custody;
mod install;
pub(crate) mod references;
mod status;

use crate::{
    api::{Bounds, Request},
    json::{Lookup, Value, number, object, safe_count, string, strings},
    ui::{Deps, exit},
};
pub(crate) use install::install;
pub(crate) use status::status;
use zeroize::Zeroizing;

/// `^[a-z][a-z0-9-]{0,47}$`
pub(crate) fn valid_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=48).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}

/// `^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$`, in either case.
pub(crate) fn valid_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

fn repository_part(part: &str, underscore: bool, most: usize) -> bool {
    (1..=most).contains(&part.len())
        && part.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(byte, b'.' | b'-')
                || (underscore && byte == b'_')
        })
}

/// `^[A-Za-z0-9.-]+/[A-Za-z0-9_.-]{1,100}$`
pub(crate) fn valid_repository(repository: &str) -> bool {
    repository.split_once('/').is_some_and(|(owner, name)| {
        repository_part(owner, false, usize::MAX) && repository_part(name, true, 100)
    })
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Granted {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) repositories: Vec<String>,
    pub(crate) label: Option<Value>,
    pub(crate) created_at: f64,
    pub(crate) updated_at: f64,
}

impl Granted {
    /// What the installed record and the receipt name: never a label or a time.
    pub(crate) fn binding(&self) -> Value {
        object([
            ("id", string(&self.id)),
            ("name", string(&self.name)),
            (
                "repositories",
                strings(self.repositories.iter().map(String::as_str)),
            ),
        ])
    }

    fn metadata(&self, label: bool) -> Value {
        let mut entries = vec![
            ("id", string(&self.id)),
            ("name", string(&self.name)),
            (
                "repositories",
                strings(self.repositories.iter().map(String::as_str)),
            ),
        ];
        if let Some(text) = self.label.as_ref().filter(|_| label) {
            entries.push(("label", text.clone()));
        }
        entries.push(("createdAt", number(self.created_at)));
        entries.push(("updatedAt", number(self.updated_at)));
        object(entries)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GrantedList {
    pub(crate) employee_id: Vec<u16>,
    pub(crate) session_id: String,
    pub(crate) credentials: Vec<Granted>,
}

impl GrantedList {
    pub(crate) fn employee(&self) -> String {
        String::from_utf16_lossy(&self.employee_id)
    }

    /// The list as `credentials list --json` prints it; `labels` keeps the owner's label.
    pub(crate) fn metadata(&self, labels: bool) -> Value {
        Value::Array(
            self.credentials
                .iter()
                .map(|credential| credential.metadata(labels))
                .collect(),
        )
    }
}

/// Every failure here is the same refusal: which check failed could describe a secret.
pub(crate) struct Refused;

/// A label is free text of at most 120 UTF-16 units without a C0 control.
fn label(value: Option<&Value>) -> Result<Option<Value>, Refused> {
    match value {
        None => Ok(None),
        Some(Value::String(units))
            if units.len() <= 120 && units.iter().all(|unit| *unit >= 32) =>
        {
            Ok(value.cloned())
        }
        Some(_) => Err(Refused),
    }
}

fn granted(value: &Value) -> Result<Granted, Refused> {
    let id = value.field("id").text().filter(|id| valid_id(id));
    let name = value.field("name").text().filter(|name| valid_name(name));
    let repositories = value
        .field("repositories")
        .items()
        .filter(|items| items.len() <= 50);
    let (Some(id), Some(name), Some(repositories)) = (id, name, repositories) else {
        return Err(Refused);
    };
    let repositories = repositories
        .iter()
        .map(|item| {
            item.text()
                .filter(|text| valid_repository(text))
                .ok_or(Refused)
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Select metadata explicitly: a malformed server cannot smuggle material through an extra field.
    Ok(Granted {
        id,
        name,
        repositories,
        label: label(value.field("label"))?,
        created_at: safe_count(value.field("createdAt")).ok_or(Refused)?,
        updated_at: safe_count(value.field("updatedAt")).ok_or(Refused)?,
    })
}

/// The caller as the Board identifies it: this session's agent, with an employee.
fn agent_employee<'a>(deps: &Deps<'_>, actor: Option<&'a Value>) -> Result<&'a [u16], Refused> {
    let employee = actor
        .field("employeeId")
        .units()
        .filter(|id| !id.is_empty());
    match employee {
        Some(employee)
            if actor.field("kind").is_text("agent")
                && actor.field("sessionId").is_text(&deps.context.self_id) =>
        {
            Ok(employee)
        }
        _ => Err(Refused),
    }
}

/// Metadata only: binds the current caller's identity to the granted-name list on its own, and
/// never retrieves material. `expected` reuses an identity the same command has already validated.
pub(crate) fn fetch_granted(
    deps: &mut Deps<'_>,
    expected: Option<&Value>,
) -> Result<GrantedList, Refused> {
    let fetched;
    let actor = match expected {
        Some(actor) => Some(actor),
        None => {
            let request = Request::get("/api/board/identity").bounded(16 * 1024, 10_000);
            fetched = deps
                .api
                .request(deps.context, &request)
                .map_err(|_| Refused)?;
            if fetched.status != 200 || !fetched.success() {
                return Err(Refused);
            }
            fetched.data().field("identity")
        }
    };
    let employee = agent_employee(deps, actor)?.to_vec();
    let request = Request::get("/api/publication/credentials").bounded(128 * 1024, 10_000);
    let result = deps
        .api
        .request(deps.context, &request)
        .map_err(|_| Refused)?;
    let list = result.data();
    let rows = list
        .field("credentials")
        .items()
        .filter(|rows| rows.len() <= 64);
    let bound = list.field("employeeId").units() == Some(&employee)
        && list.field("sessionId").is_text(&deps.context.self_id);
    let (200, true, true, Some(rows)) = (result.status, result.success(), bound, rows) else {
        return Err(Refused);
    };
    let mut credentials: Vec<Granted> = Vec::with_capacity(rows.len());
    for row in rows {
        let next = granted(row)?;
        if credentials
            .iter()
            .any(|seen| seen.id == next.id || seen.name == next.name)
        {
            return Err(Refused);
        }
        credentials.push(next);
    }
    Ok(GrantedList {
        employee_id: employee,
        session_id: deps.context.self_id.clone(),
        credentials,
    })
}

const UNCONFIRMED: &str = "Credential installation unconfirmed. The same install can verify or finish matching private files; differing files are refused.";
const REFUSED: &str =
    "Credential access or private destination refused. Existing files were not replaced.";

/// The one refusal every credential command gives; `unknown` once anything may have been published.
pub(crate) fn refusal(deps: &mut Deps<'_>, unknown: bool) -> u8 {
    if unknown {
        deps.fail_plain(UNCONFIRMED, exit::ERROR)
    } else {
        deps.fail_plain(REFUSED, exit::REFUSED)
    }
}

/// `reverie agent credentials list`
pub(crate) fn list(deps: &mut Deps<'_>) -> u8 {
    let Ok(list) = fetch_granted(deps, None) else {
        return refusal(deps, false);
    };
    if deps.json {
        deps.out_json(&object([
            ("employeeId", Value::String(list.employee_id.clone())),
            ("sessionId", string(&list.session_id)),
            ("credentials", list.metadata(true)),
        ]));
    } else if list.credentials.is_empty() {
        deps.io
            .out("No named GitHub credentials are granted to this expert.");
    } else {
        let lines: Vec<String> = list
            .credentials
            .iter()
            .map(|credential| {
                let repositories = if credential.repositories.is_empty() {
                    String::new()
                } else {
                    format!(" \u{2014} {}", credential.repositories.join(", "))
                };
                format!("{} ({}){repositories}", credential.name, credential.id)
            })
            .collect();
        deps.io.out(&lines.join("\n"));
    }
    exit::OK
}

/// Retrieve one granted credential's bytes, bound by the reply's headers to this caller and grant.
pub(crate) fn granted_material(
    deps: &mut Deps<'_>,
    list: &GrantedList,
    selected: &Granted,
) -> Result<Zeroizing<Vec<u8>>, Refused> {
    let mut request = Request::post(format!(
        "/api/publication/credentials/{}/material",
        crate::transport::encode_component(&selected.id)
    ));
    request.binary = Some(Bounds::new(4096, 10_000));
    request.headers = vec![("Accept", "application/octet-stream".into())];
    let mut result = deps
        .api
        .request(deps.context, &request)
        .map_err(|_| Refused)?;
    let material = result.bytes.take().ok_or(Refused)?;
    let content_type = result
        .header("content-type")
        .and_then(|value| value.split(';').next());
    let bound = result.status == 200
        && (1..=4096).contains(&material.len())
        && material.iter().all(|byte| (0x21..=0x7e).contains(byte))
        && content_type == Some("application/octet-stream")
        && result.header("cache-control") == Some("no-store")
        && result.header("x-reverie-employee-id") == Some(list.employee().as_str())
        && result.header("x-reverie-session-id") == Some(list.session_id.as_str())
        && result.header("x-reverie-credential-id") == Some(selected.id.as_str());
    if bound { Ok(material) } else { Err(Refused) }
}

#[cfg(test)]
pub(crate) mod tests;
