//! Project the primary display name and avatar from the installed company settings.
use super::{Document, RawValue, Value, invalid, js_json, owned_stamp};
use crate::{error::Result, private_fs::Directory};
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

fn read_company<T: DeserializeOwned>(root: &Path) -> Result<Option<T>> {
    let file = Document {
        name: "company.json",
        lock: "company.json.lock",
        temporary: ".company-",
        bound: 64 * 1024 * 1024,
        stamp: owned_stamp,
    };
    let file = file.read_from(Directory::open_owner_writable(root)?)?;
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

#[derive(Deserialize)]
struct Employee {
    id: String,
    owner: Option<String>,
    name: Option<Box<RawValue>>,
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
    let timezone = company
        .settings
        .into_iter()
        .find(|setting| setting.owner.is_none())
        .and_then(|setting| setting.time_zone)
        .map_or_else(
            || Ok("UTC".into()),
            |raw| serde_json::from_str(raw.get()).map_err(|_| invalid()),
        )?;
    let roster = employee_names(company.employees)?;
    serde_json::to_string(&IssueContext { timezone, roster }).map_err(|_| invalid())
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
