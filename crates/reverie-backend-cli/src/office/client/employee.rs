//! Adapted from the read-only employee frontend at 56b3a899. Use the current
//! authenticated directory without creating the prototype's separate store.
use super::{Failure, INVALID};
use clap::Subcommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Subcommand)]
pub(super) enum Action {
    /// List employees, their IDs and requested state.
    List,
    /// Inspect one exact name or full ID. Ambiguous names are refused.
    Show { employee: String },
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Employee {
    id: String,
    name: String,
    session_id: String,
    session_generation: u32,
    on_vacation: bool,
    desired_running: bool,
}

pub(super) fn report(action: &Action, data: &Value) -> Result<(Value, String), Failure> {
    let mut employees = Vec::<Employee>::deserialize(&data["employees"]).map_err(|_| INVALID)?;
    if employees.iter().any(|employee| {
        employee.id.is_empty() || employee.name.is_empty() || employee.session_generation == 0
    }) {
        return Err(INVALID);
    }
    employees.sort_by(|left, right| {
        left.name
            .cmp(&right.name)
            .then_with(|| left.id.cmp(&right.id))
    });
    let (value, rows) = match action {
        Action::List => (json!({"employees":employees}), employees),
        Action::Show { employee } => {
            let selected = select(employees, employee)?;
            (json!({"employee":selected}), vec![selected])
        }
    };
    let mut lines = vec!["NAME    EMPLOYEE ID    REQUESTED STATE".to_string()];
    for person in rows {
        let state = if person.on_vacation {
            "on vacation"
        } else if person.desired_running {
            "run"
        } else {
            "stop"
        };
        lines.push(format!("{:?}    {:?}    {state}", person.name, person.id));
    }
    Ok((value, lines.join("\n")))
}

fn select(employees: Vec<Employee>, selector: &str) -> Result<Employee, Failure> {
    let selected = selector.trim();
    if let Some(employee) = employees.iter().find(|employee| employee.id == selected) {
        return Ok(employee.clone());
    }
    let mut found: Vec<_> = employees
        .into_iter()
        .filter(|employee| employee.name.eq_ignore_ascii_case(selected))
        .collect();
    match found.len() {
        0 => Err((
            "employee_missing",
            "No visible employee matches. Run reverie employees list.",
        )),
        1 => Ok(found.remove(0)),
        _ => Err((
            "employee_ambiguous",
            "Several employees share this name. Use a full ID from reverie employees list.",
        )),
    }
}

#[test]
fn exact_employee_or_ambiguous_name() {
    let employees = ["one", "two"].map(|id| json!({"name":"Casey Lee","id":id,
        "sessionId":"s","sessionGeneration":1,"onVacation":false,"desiredRunning":true,"secret":"hidden"}));
    let data = json!({"employees": employees});
    let show = |name: &str| {
        report(
            &Action::Show {
                employee: name.into(),
            },
            &data,
        )
    };
    assert_eq!(show("casey lee").unwrap_err().0, "employee_ambiguous");
    assert_eq!(show("case").unwrap_err().0, "employee_missing");
    let (row, _) = show("two").unwrap();
    assert_eq!(row["employee"]["id"], "two");
    assert!(row["employee"].get("secret").is_none());
}
