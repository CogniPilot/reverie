//! `reverie agent office`, `restart-employee` and `model`: explicit operations on one employee.
//! The office owns every permission and startup guard; these confirm what it answered.
use crate::{
    api::{Failed, Method, Request, Response},
    context::canonical_uuid,
    json::{Lookup, Value, compact, display, object, safe_count, string, truthy},
    ui::{Deps, exit},
};

const NOT_AN_ID: &str = "Use a full canonical employee UUID, not a name, session ID or PID.";

/// What to do with the employee's attendance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    In,
    Out,
    Restart { force: bool },
}

fn fail(deps: &mut Deps<'_>, message: &str, code: u8) -> u8 {
    deps.io.err(message);
    code
}

/// A 2xx answer whose envelope says success.
fn accepted(response: &Response) -> bool {
    response.success() && (200..300).contains(&response.status)
}

/// `response.json?.error || fallback`
fn office_error(response: &Response, fallback: &str) -> String {
    let error = response.json.as_ref().field("error");
    if truthy(error) {
        display(error)
    } else {
        fallback.to_owned()
    }
}

/// The employee's one current session binding, or nothing when it cannot be confirmed.
fn binding<'a>(company: &'a Response, id: &str) -> Option<&'a Value> {
    let employees = company
        .data()
        .field("employees")
        .items()
        .unwrap_or_default();
    let mut matches = employees
        .iter()
        .filter(|employee| employee.field("id").is_text(id));
    let (Some(target), None) = (matches.next(), matches.next()) else {
        return None;
    };
    let session = target.field("sessionId").text();
    (session.is_some_and(|session| canonical_uuid(&session))
        && safe_count(target.field("sessionGeneration"))
            .is_some_and(|generation| generation >= 1.0))
    .then_some(target)
}

/// Why the answer does not confirm the operation, if it does not.
fn unconfirmed(
    action: Action,
    id: &str,
    target: &Value,
    data: Option<&Value>,
) -> Option<&'static str> {
    let saved = data.field("employee");
    if !saved.field("id").is_text(id)
        || saved.field("sessionId") != target.field("sessionId")
        || saved.field("sessionGeneration") != target.field("sessionGeneration")
    {
        return Some(
            "Employee operation result does not confirm the selected binding. Do not retry without reading current status.",
        );
    }
    let attendance = |key: &str, expected: bool| saved.field(key) == Some(&Value::Bool(expected));
    match action {
        Action::Restart { .. } => (data.field("sessionId") != target.field("sessionId")
            || !data.field("recovery").is_text("normal-launch-requested"))
        .then_some("Restart result is unconfirmed. It was not retried; inspect current status."),
        Action::In | Action::Out
            if !attendance("onVacation", action == Action::Out)
                || !attendance("desiredRunning", action == Action::In) =>
        {
            Some(
                "Office attendance result is unconfirmed. It was not retried; inspect current status.",
            )
        }
        Action::In => {
            let state = display(data.field("startup").field("state"));
            (!["started", "blocked", "already-running"].contains(&state.as_str())).then_some(
                "Office attendance was saved, but startup status is unconfirmed. It was not retried.",
            )
        }
        Action::Out => None,
    }
}

fn operation(action: Action, id: &str, target: &Value) -> Request {
    let (route, body) = match action {
        Action::Restart { force: true } => (
            "restart",
            object([
                ("forceRestart", Value::Bool(true)),
                (
                    "confirmSessionId",
                    target.field("sessionId").cloned().unwrap_or(Value::Null),
                ),
            ]),
        ),
        Action::Restart { force: false } => ("restart", object([])),
        Action::In | Action::Out => (
            "vacation",
            object([("enabled", Value::Bool(action == Action::Out))]),
        ),
    };
    let mut request = Request::post(format!("/api/company/employees/{id}/{route}"));
    request.body = Some(body);
    request
}

/// `reverie agent office <employee-id> --in|--out` and `reverie agent restart-employee`
pub(crate) fn office(deps: &mut Deps<'_>, id: &str, action: Action) -> u8 {
    if !canonical_uuid(id) {
        return fail(deps, NOT_AN_ID, exit::REFUSED);
    }
    let Ok(company) = deps
        .api
        .request(deps.context, &Request::get("/api/company"))
    else {
        return fail(
            deps,
            "Current company bindings could not be read. Nothing was requested.",
            exit::ERROR,
        );
    };
    if !accepted(&company) {
        let message = office_error(&company, "Current company bindings could not be read.");
        let code = if matches!(company.status, 401 | 403) {
            exit::REFUSED
        } else {
            exit::ERROR
        };
        return fail(deps, &message, code);
    }
    let Some(target) = binding(&company, id) else {
        return fail(
            deps,
            "A unique current employee/session/generation binding could not be confirmed. Nothing was requested.",
            exit::REFUSED,
        );
    };
    let Ok(response) = deps
        .api
        .request(deps.context, &operation(action, id, target))
    else {
        return fail(
            deps,
            "Employee operation outcome is unconfirmed. It was not retried; read current status before another action.",
            exit::ERROR,
        );
    };
    if !accepted(&response) {
        let message = office_error(&response, "Employee operation was refused or unconfirmed.");
        let code = if matches!(response.status, 401 | 403 | 409) {
            exit::REFUSED
        } else {
            exit::ERROR
        };
        return fail(deps, &message, code);
    }
    let data = response.data();
    if let Some(reason) = unconfirmed(action, id, target, data) {
        return fail(deps, reason, exit::ERROR);
    }
    let state = data.field("startup").field("state");
    let line = match action {
        _ if deps.json => data.map_or_else(|| "undefined".to_owned(), compact),
        Action::Restart { .. } => format!(
            "Normal restart requested for employee {id}; native readiness is not proved by this reply."
        ),
        Action::Out => format!("Employee {id} is out of office."),
        Action::In => format!(
            "Employee {id} is in office; startup {}. Check native status before assigning work.",
            display(state)
        ),
    };
    deps.io.out(&line);
    if action == Action::In && state.is_text("blocked") {
        exit::REFUSED
    } else {
        exit::OK
    }
}

const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

/// `^[a-zA-Z0-9][a-zA-Z0-9._\-[\]]*$`, at most a hundred UTF-16 units.
fn valid_model(model: &str) -> bool {
    let bytes = model.as_bytes();
    model.encode_utf16().count() <= 100
        && bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-[]".contains(byte))
}

/// `Date.prototype.toISOString` of milliseconds since the epoch.
fn iso_time(millis: f64) -> Option<String> {
    if !millis.is_finite() || millis.abs() > 8.64e15 {
        return None;
    }
    let millis = millis.trunc() as i64;
    let (days, of_day) = (millis.div_euclid(86_400_000), millis.rem_euclid(86_400_000));
    // Days to a civil date, in the proleptic Gregorian calendar.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let year = match year {
        0..=9999 => format!("{year:04}"),
        _ if year < 0 => format!("-{:06}", -year),
        _ => format!("+{year:06}"),
    };
    Some(format!(
        "{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        of_day / 3_600_000,
        of_day / 60_000 % 60,
        of_day / 1000 % 60,
        of_day % 1000
    ))
}

/// `value ?? fallback`, as a template literal writes it.
fn or(value: Option<&Value>, fallback: &str) -> String {
    match value {
        None | Some(Value::Null) => fallback.to_owned(),
        value => display(value),
    }
}

/// One line a person can read.
fn describe(status: Option<&Value>) -> Result<String, Failed> {
    let name = match status.field("name") {
        None | Some(Value::Null) => or(status.field("employeeId"), "Employee"),
        name => display(name),
    };
    if status.field("supported") == Some(&Value::Bool(false)) {
        return Ok(format!(
            "{name}: this employee's CLI does not take a model this way."
        ));
    }
    let mut parts = vec![format!(
        "{name}: running {}",
        or(status.field("live"), "an unreported model")
    )];
    let preferred = status.field("preferred");
    if truthy(preferred.field("model")) {
        let effort = preferred.field("effort");
        let effort = if truthy(effort) {
            format!(" (effort {})", display(effort))
        } else {
            String::new()
        };
        parts.push(format!(
            "chosen {}{effort} by {}",
            display(preferred.field("model")),
            or(preferred.field("by"), "unknown")
        ));
    }
    let fallback = status.field("fallback");
    if truthy(fallback.field("to")) {
        let at = fallback.field("restoreAt");
        let after = match at {
            at if !truthy(at) => "the reset".to_owned(),
            Some(Value::Number(millis)) => iso_time(*millis).ok_or("Invalid time value")?,
            _ => return Err("Invalid time value".into()),
        };
        parts.push(format!(
            "on {} after the {} limit, back to {} after {after}",
            display(fallback.field("to")),
            or(fallback.field("family"), "model"),
            or(fallback.field("restore"), "nothing named")
        ));
    }
    if truthy(status.field("target")) && truthy(status.field("state")) {
        let reason = status.field("reason");
        let reason = if truthy(reason) {
            format!(": {}", display(reason))
        } else {
            String::new()
        };
        parts.push(format!("{}{reason}", display(status.field("state"))));
    }
    Ok(parts.join("; ") + ".")
}

/// `reverie agent model <employee-id> [model] [--effort <level>]`
pub(crate) fn model(
    deps: &mut Deps<'_>,
    id: &str,
    model: Option<&str>,
    effort: Option<&str>,
) -> Result<u8, Failed> {
    if !canonical_uuid(id) {
        return Ok(fail(deps, NOT_AN_ID, exit::REFUSED));
    }
    if model.is_some_and(|model| !valid_model(model)) {
        return Ok(fail(
            deps,
            "Give a Claude model id such as claude-opus-5-5 (letters, digits, . _ - [ ] only).",
            exit::REFUSED,
        ));
    }
    if effort.is_some_and(|effort| model.is_none() || !EFFORTS.contains(&effort)) {
        let message = format!("--effort needs a model and one of {}.", EFFORTS.join(", "));
        return Ok(fail(deps, &message, exit::REFUSED));
    }
    let path = format!("/api/company/employees/{id}/model");
    let request = match model {
        None => Request::get(path),
        Some(model) => {
            let mut fields = vec![("model", string(model))];
            fields.extend(
                effort
                    .filter(|effort| !effort.is_empty())
                    .map(|effort| ("effort", string(effort))),
            );
            let mut request = Request::new(Method::Put, path);
            request.body = Some(object(fields));
            request
        }
    };
    let Ok(response) = deps.api.request(deps.context, &request) else {
        let message = if model.is_none() {
            "The model could not be read."
        } else {
            "The outcome is unconfirmed. It was not retried; read the model before choosing again."
        };
        return Ok(fail(deps, message, exit::ERROR));
    };
    if !accepted(&response) {
        let message = office_error(&response, "Refused.");
        let refused = matches!(response.status, 400 | 401 | 403 | 404 | 409);
        return Ok(fail(
            deps,
            &message,
            if refused { exit::REFUSED } else { exit::ERROR },
        ));
    }
    let status = response.data();
    let line = if deps.json {
        status.map_or_else(|| "undefined".to_owned(), compact)
    } else {
        describe(status)?
    };
    deps.io.out(&line);
    match status {
        None | Some(Value::Null) => {
            Err("Cannot read properties of undefined (reading 'state')".into())
        }
        status if status.field("state").is_text("failed") => Ok(exit::ERROR),
        _ => Ok(exit::OK),
    }
}

#[cfg(test)]
mod tests;
