//! Record consent to a phone wake when the native source is posted.
use super::{AgentRoom, Delivery, Receipt};
use crate::{
    owner_account::office_identity::read_company,
    phone_modes::{Mode, PhoneModes},
};
use reverie_contracts::js_json::{self, Value};
use reverie_core::chat_delivery::{self, AlertMode};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{collections::HashMap, path::Path};

#[derive(Deserialize)]
struct Company {
    #[serde(default)]
    employees: Vec<Employee>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Employee {
    id: String,
    owner: Option<String>,
    session_id: Option<String>,
    name: Option<Box<RawValue>>,
}

pub(super) fn enabled(
    root: &Path,
    room: &AgentRoom,
    message: &Delivery<'_>,
    receipts: &[Receipt],
    at: f64,
) -> Vec<Value> {
    if receipts.is_empty() {
        return Vec::new();
    }
    let Some(company) = read_company::<Company>(root).ok().flatten() else {
        return Vec::new();
    };
    let mut phones = PhoneModes::new(Some(root.to_owned()));
    if phones.reload(at).is_err() {
        return Vec::new();
    }
    let mut roster = HashMap::new();
    for employee in company.employees.iter().filter(|row| row.owner.is_none()) {
        if let Some(session) = &employee.session_id
            && roster.insert(session.as_str(), employee).is_some()
        {
            return Vec::new();
        }
    }
    receipts
        .iter()
        .filter_map(|receipt| {
            let session = receipt.session_id.as_str();
            let employee = roster.get(session)?;
            let mode: AlertMode = phones.status(&employee.id, at, Mode::Vibrate).mode().into();
            let name = display_name(employee, session);
            let unique = mode != AlertMode::Ring && room.unique_session_name(session, &name);
            let decision =
                chat_delivery::phone_decision(mode, Some(message), session, &name, unique);
            (decision.allows && (!receipt.passive || decision.forces_wake))
                .then(|| Value::String(session.encode_utf16().collect()))
        })
        .collect()
}

fn display_name(employee: &Employee, session: &str) -> Vec<u16> {
    if let Some(raw) = &employee.name
        && let Ok(Value::String(units)) = js_json::parse(raw.get(), 1)
        && !units.is_empty()
    {
        return units;
    }
    session.encode_utf16().take(8).collect()
}
