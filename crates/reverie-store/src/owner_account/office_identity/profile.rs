//! Project the primary display name and avatar from the installed company settings.
use super::{RawValue, Value, invalid, js_json};
use crate::{company_file::COMPANY, error::Result, private_fs::Directory};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::path::Path;

#[derive(Default)]
pub struct PrimaryProfile {
    pub name: Option<Vec<u16>>,
    pub avatar: Option<String>,
}

#[derive(Deserialize)]
struct Company {
    #[serde(default)]
    settings: Vec<Settings>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    owner: Option<String>,
    owner_name: Option<Box<RawValue>>,
    owner_avatar: Option<String>,
    time_zone: Option<Box<RawValue>>,
}

fn name(raw: &RawValue) -> Option<Vec<u16>> {
    let Value::String(name) = js_json::parse(raw.get(), 1).ok()? else {
        return None;
    };
    (1..=100).contains(&name.len()).then_some(name)
}

fn avatar(path: &str) -> bool {
    let Some((key, version)) = path
        .strip_prefix("/api/owner-avatar/")
        .and_then(|path| path.split_once("?v="))
    else {
        return false;
    };
    key.len() == 32
        && key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        && (1..=16).contains(&version.len())
        && version.bytes().all(|byte| byte.is_ascii_digit())
}

pub(crate) fn read_company<T: DeserializeOwned>(root: &Path) -> Result<Option<T>> {
    let file = COMPANY.read_from(Directory::open_owner_writable(root)?)?;
    let Some(bytes) = file.existing() else {
        return Ok(None);
    };
    serde_json::from_slice(bytes)
        .map(Some)
        .map_err(|_| invalid())
}

pub fn primary_profile(root: &Path) -> Result<PrimaryProfile> {
    let Some(company) = read_company::<Company>(root)? else {
        return Ok(PrimaryProfile::default());
    };
    let settings = company
        .settings
        .into_iter()
        .find(|entry| entry.owner.is_none());
    Ok(
        settings.map_or_else(PrimaryProfile::default, |entry| PrimaryProfile {
            name: entry.owner_name.as_deref().and_then(name),
            avatar: entry.owner_avatar.filter(|path| avatar(path)),
        }),
    )
}

#[derive(Deserialize)]
struct DirectoryView {
    #[serde(default)]
    employees: Vec<Employee>,
}

#[derive(Deserialize, Default)]
struct IssueDirectory {
    #[serde(default)]
    employees: Vec<Employee>,
    #[serde(default)]
    settings: Vec<Settings>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Employee {
    id: String,
    #[serde(skip_serializing)]
    owner: Option<String>,
    name: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    position: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    on_vacation: Option<Box<RawValue>>,
    #[serde(skip_serializing)]
    permissions: Option<Box<RawValue>>,
}

pub fn employee_plan_grant(root: &Path, id: &str, session: &str) -> Result<bool> {
    let Some(company) = read_company::<DirectoryView>(root)? else {
        return Ok(false);
    };
    let mut matches = company
        .employees
        .iter()
        .filter(|employee| employee.id == id);
    let Some(row) = matches.next() else {
        return Ok(false);
    };
    if matches.next().is_some() || row.owner.is_some() {
        return Ok(false);
    }
    let current = row
        .session_id
        .as_deref()
        .and_then(|value| serde_json::from_str::<String>(value.get()).ok());
    if current.as_deref() != Some(session) {
        return Ok(false);
    }
    let grants = row
        .permissions
        .as_deref()
        .and_then(|value| js_json::parse_unique(value.get(), 16).ok());
    let Some(Value::Object(grants)) = grants else {
        return Ok(false);
    };
    Ok(["managePlans", "moveOwnPlan"]
        .iter()
        .any(|name| grants.get(name) == Some(&Value::Bool(true))))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanEmployee {
    id: String,
    name: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon: Option<Box<RawValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar: Option<Box<RawValue>>,
}

/// Employee display identities used by the Plans allocation view.
pub fn primary_plan_employees(root: &Path) -> Result<Vec<PlanEmployee>> {
    let Some(directory) = read_company::<DirectoryView>(root)? else {
        return Ok(Vec::new());
    };
    Ok(directory
        .employees
        .into_iter()
        .filter(|employee| employee.owner.is_none())
        .map(|employee| PlanEmployee {
            id: employee.id,
            name: plan_text(employee.name),
            session_id: plan_text(employee.session_id),
            icon: plan_text(employee.icon),
            avatar: plan_text(employee.avatar),
        })
        .collect())
}

fn plan_text(value: Option<Box<RawValue>>) -> Option<Box<RawValue>> {
    value.filter(|raw| raw.get().starts_with('"'))
}

/// The single-office company view contains owner-free employee records only.
pub fn primary_employee_exists(root: &Path, id: &str) -> Result<bool> {
    let Some(company) = read_company::<DirectoryView>(root)? else {
        return Ok(false);
    };
    let mut matches = company
        .employees
        .iter()
        .filter(|row| row.owner.is_none() && row.id == id);
    Ok(matches.next().is_some() && matches.next().is_none())
}

/// The session an owner-free employee is currently bound to, when exactly one record has the id.
pub fn primary_employee_session(root: &Path, id: &str) -> Result<Option<String>> {
    let Some(company) = read_company::<DirectoryView>(root)? else {
        return Ok(None);
    };
    let mut matches = company
        .employees
        .iter()
        .filter(|row| row.owner.is_none() && row.id == id);
    let (Some(row), None) = (matches.next(), matches.next()) else {
        return Ok(None);
    };
    Ok(row
        .session_id
        .as_deref()
        .and_then(|value| serde_json::from_str::<String>(value.get()).ok())
        .filter(|session| !session.is_empty()))
}

/// The canonical display identity for the already authenticated session and employee.
pub(crate) fn primary_agent_name(root: &Path, id: &str, session: &str) -> Result<Option<Vec<u16>>> {
    let Some(company) = read_company::<DirectoryView>(root)? else {
        return Ok(None);
    };
    let mut matches = company
        .employees
        .iter()
        .filter(|employee| employee.id == id);
    let Some(row) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() || row.owner.is_some() {
        return Ok(None);
    }
    let current = row
        .session_id
        .as_deref()
        .and_then(|id| serde_json::from_str::<String>(id.get()).ok());
    Ok((current.as_deref() == Some(session))
        .then(|| row.name.as_deref().and_then(name))
        .flatten())
}

/// What the company record says about the employee whose session is `session`.
#[derive(Default)]
pub(crate) struct BoardSeat {
    /// The first owner-free employee bound to the session.
    pub(crate) member: Option<String>,
    /// That employee has one record, and the session one employee.
    pub(crate) single: bool,
    pub(crate) name: Option<Vec<u16>>,
    /// The owner's Board grants on the record: edit issues, manage the Board, decisions.
    pub(crate) grants: [Option<bool>; 3],
}

/// The Board seat of an agent session, from one snapshot of the company file.
pub(crate) fn primary_board_seat(root: &Path, session: &str) -> Result<BoardSeat> {
    let Some(company) = read_company::<DirectoryView>(root)? else {
        return Ok(BoardSeat::default());
    };
    let rows: Vec<_> = company
        .employees
        .iter()
        .filter(|row| row.owner.is_none())
        .collect();
    let bound = |row: &&&Employee| {
        row.session_id
            .as_deref()
            .and_then(|value| serde_json::from_str::<String>(value.get()).ok())
            .is_some_and(|current| current == session)
    };
    let Some(row) = rows.iter().find(bound) else {
        return Ok(BoardSeat::default());
    };
    let single = rows.iter().filter(bound).count() == 1
        && rows.iter().filter(|other| other.id == row.id).count() == 1;
    let grants = row
        .permissions
        .as_deref()
        .and_then(|value| js_json::parse_unique(value.get(), 16).ok());
    let grant = |name: &str| match &grants {
        Some(Value::Object(grants)) => match grants.get(name) {
            Some(Value::Bool(granted)) => Some(*granted),
            _ => None,
        },
        _ => None,
    };
    Ok(BoardSeat {
        member: Some(row.id.clone()),
        single,
        name: rows
            .iter()
            .find(|other| other.id == row.id)
            .and_then(|first| first.name.as_deref())
            .and_then(name),
        grants: [
            grant("editBoardIssues"),
            grant("manageBoard"),
            grant("manageDecisions"),
        ],
    })
}

#[derive(Serialize)]
struct EmployeeName {
    id: String,
    name: Box<RawValue>,
}

/// Project only the IDs and display names used by Board owner filters.
pub fn primary_employee_names(root: &Path) -> Result<String> {
    let Some(company) = read_company::<DirectoryView>(root)? else {
        return Ok("[]".into());
    };
    serde_json::to_string(&employee_names(company.employees)?).map_err(|_| invalid())
}

/// Data used to resolve an employee selector and company-local card dates.
pub fn primary_issue_context(root: &Path) -> Result<String> {
    let company = read_company::<IssueDirectory>(root)?.unwrap_or_default();
    let timezone = company_timezone(primary_settings(&company.settings))?;
    let roster = employee_names(company.employees)?;
    serde_json::to_string(&IssueContext { timezone, roster }).map_err(|_| invalid())
}

/// Project the primary company's public Board display fields from one snapshot.
pub(crate) fn primary_board_company(root: &Path) -> Result<String> {
    let mut company = read_company::<IssueDirectory>(root)?.unwrap_or_default();
    let settings = primary_settings(&company.settings);
    let time_zone = company_timezone(settings)?;
    let name = settings.and_then(|entry| entry.owner_name.as_deref());
    let empty = serde_json::value::to_raw_value("").map_err(|_| invalid())?;
    let owner_name = name
        .filter(|raw| self::name(raw).is_some())
        .unwrap_or(&empty);
    company
        .employees
        .retain(|employee| employee.owner.is_none());
    serde_json::to_string(&BoardCompany {
        time_zone,
        owner_name,
        employees: company.employees,
    })
    .map_err(|_| invalid())
}

fn primary_settings(settings: &[Settings]) -> Option<&Settings> {
    settings.iter().find(|setting| setting.owner.is_none())
}

fn company_timezone(settings: Option<&Settings>) -> Result<String> {
    settings
        .and_then(|setting| setting.time_zone.as_deref())
        .map_or_else(
            || Ok("UTC".into()),
            |raw| serde_json::from_str(raw.get()).map_err(|_| invalid()),
        )
}

pub fn primary_timezone(root: &Path) -> Result<String> {
    let company = read_company::<Company>(root)?;
    company_timezone(
        company
            .as_ref()
            .and_then(|value| primary_settings(&value.settings)),
    )
}

/// The owner's display zone as the browser resolves it: the canonical name of a known zone, else UTC.
pub fn primary_display_zone(root: &Path) -> Result<String> {
    let key = primary_timezone(root)?;
    Ok(match reverie_time_zone::load_intl_zone(&key) {
        Some(zone) => zone.iana_name().map_or(key, str::to_owned),
        None => "UTC".into(),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BoardCompany<'a> {
    time_zone: String,
    owner_name: &'a RawValue,
    employees: Vec<Employee>,
}

#[derive(Serialize)]
struct IssueContext {
    #[serde(rename = "timeZone")]
    timezone: String,
    roster: Vec<EmployeeName>,
}

fn employee_names(employees: Vec<Employee>) -> Result<Vec<EmployeeName>> {
    employees
        .into_iter()
        .filter(|row| row.owner.is_none())
        .map(|row| {
            Ok(EmployeeName {
                id: row.id,
                name: row.name.ok_or_else(invalid)?,
            })
        })
        .collect()
}
