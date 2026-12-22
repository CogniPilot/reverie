//! Durable plan requests are strict documents. Display text retains its original UTF-16.
use crate::js_json::{Object, Value, parse_unique, stringify};
use std::collections::HashSet;

pub const MAX_BYTES: usize = 1024 * 1024;

const REQUIRED: &[&str] = &[
    "id",
    "employeeId",
    "sessionId",
    "name",
    "fromAccount",
    "toAccount",
    "mode",
    "phase",
    "createdAt",
    "expiresAt",
    "notified",
];
const START_RECEIPT: &[(&str, &str)] = &[
    ("purpose", "docker-plan-move-not-issued-v1"),
    ("code", "CAPACITY"),
    ("action", "begin"),
    ("publication", "not-issued"),
];
const START_BINDING: &[&str] = &["id", "employeeId", "sessionId", "toAccount"];

#[derive(Debug)]
pub struct Invalid;

pub fn records(wire: &str) -> Result<(), Invalid> {
    checked_rows(wire).map(|_| ())
}

pub fn after_restart(wire: &str) -> Result<String, Invalid> {
    let mut rows = checked_rows(wire)?;
    let retired = rows.iter_mut().filter_map(retire_pending).collect();
    let mut outcome = Object::default();
    outcome.set("records", Value::Array(rows));
    outcome.set("retired", Value::Array(retired));
    let mut output = String::new();
    stringify(&Value::Object(outcome), &mut output);
    Ok(output)
}

fn retire_pending(row: &mut Value) -> Option<Value> {
    let Value::Object(row) = row else {
        return None;
    };
    if !named(row.get("phase")?, &["pending", "reauthorize-required"]) {
        return None;
    }
    let mut retired = Object::default();
    retired.set("id", row.get("id")?.clone());
    retired.set("sessionId", row.get("sessionId")?.clone());
    row.remove_named("nonceHash");
    row.set(
        "phase",
        Value::String("reauthorize-required".encode_utf16().collect()),
    );
    row.set("error", Value::String(
        "The server restarted. The owner must reauthorize this request before the expert can approve it."
            .encode_utf16().collect(),
    ));
    Some(Value::Object(retired))
}

fn checked_rows(wire: &str) -> Result<Vec<Value>, Invalid> {
    let Value::Array(rows) = read(wire)? else {
        return Err(Invalid);
    };
    if rows.len() > 100 {
        return Err(Invalid);
    }
    let mut found = HashSet::new();
    for row in &rows {
        let record = validate(row)?;
        if !found.insert(text(record, "id").ok_or(Invalid)?) {
            return Err(Invalid);
        }
    }
    Ok(rows)
}

pub fn record(wire: &str) -> Result<(), Invalid> {
    validate(&read(wire)?).map(|_| ())
}

fn read(wire: &str) -> Result<Value, Invalid> {
    if wire.len() > MAX_BYTES {
        return Err(Invalid);
    }
    parse_unique(wire, 24).map_err(|_| Invalid)
}

fn validate(value: &Value) -> Result<&Object, Invalid> {
    let Value::Object(row) = value else {
        return Err(Invalid);
    };
    let valid = REQUIRED.iter().all(|key| row.get(key).is_some())
        && row
            .entries()
            .iter()
            .all(|(key, value)| String::from_utf16(key).is_ok_and(|key| field(&key, value, row)));
    let refresh = row.get("purpose").is_some();
    let bound = row.get("runtimeDigest").is_some() == refresh
        && (!refresh || row.get("fromAccount") == row.get("toAccount"));
    (valid && bound).then_some(row).ok_or(Invalid)
}

fn field(name: &str, value: &Value, row: &Object) -> bool {
    match name {
        "id" | "requestedBy" | "employeeId" | "sessionId" | "fromAccount" | "toAccount"
        | "newSession" => id(value),
        "owner" | "mode" | "model" | "movePhase" => matches!(value, Value::String(_)),
        "name" => matches!(value, Value::String(text) if text.len() <= 100),
        "error" => matches!(value, Value::String(text) if text.len() <= 4000),
        "targetMode" => named(value, &["codex", "claude"]),
        "purpose" => named(value, &["runtime-refresh"]),
        "runtimeDigest" | "nonceHash" => digest(value),
        "phase" => named(
            value,
            &[
                "pending",
                "reauthorize-required",
                "executing",
                "completed",
                "failed",
                "recovery-required",
                "rejected",
                "cancelled",
                "expired",
            ],
        ),
        "createdAt" | "expiresAt" => matches!(value, Value::Number(at) if at.is_finite()),
        "notified" => matches!(value, Value::Bool(_)),
        "startRefusal" => receipt(value, row),
        _ => false,
    }
}

fn receipt(value: &Value, row: &Object) -> bool {
    let Value::Object(receipt) = value else {
        return false;
    };
    row.get("phase")
        .is_some_and(|phase| named(phase, &["failed"]))
        && receipt.len() == 11
        && matches!(receipt.get("version"), Some(Value::Number(1.0)))
        && START_RECEIPT.iter().all(|(key, literal)| {
            receipt
                .get(key)
                .is_some_and(|value| named(value, &[*literal]))
        })
        && START_BINDING
            .iter()
            .all(|key| receipt.get(key) == row.get(key))
        && matches!(receipt.get("sessionGeneration"), Some(Value::Number(value))
            if *value > 0.0 && *value <= 9_007_199_254_740_991.0 && value.fract() == 0.0)
        && receipt.get("requestDigest").is_some_and(digest)
}

fn text<'a>(object: &'a Object, key: &str) -> Option<&'a [u16]> {
    match object.get(key)? {
        Value::String(units) => Some(units),
        _ => None,
    }
}

fn id(value: &Value) -> bool {
    matches!(value, Value::String(units) if units.len() <= 100
        && String::from_utf16(units).is_ok_and(|id| crate::office_plan::valid_id(&id)))
}

fn named(value: &Value, choices: &[&str]) -> bool {
    matches!(value, Value::String(units) if choices.iter().any(|name| units.iter().copied().eq(name.encode_utf16())))
}

fn digest(value: &Value) -> bool {
    matches!(value, Value::String(units) if units.len() == 64
        && units.iter().all(|unit| matches!(unit, 48..=57 | 97..=102)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: &str = r#"{"id":"request","employeeId":"employee","sessionId":"source","name":"Escaped \ud800","fromAccount":"first","toAccount":"second","mode":"codex","phase":"pending","createdAt":1,"expiresAt":10,"notified":false}"#;

    #[test]
    fn accepts_existing_utf16_names_but_rejects_duplicates_and_raw_credentials() {
        assert!(records(&format!("[{REQUEST}]")).is_ok());
        assert!(records(&format!("[{REQUEST},{REQUEST}]")).is_err());
        assert!(record(&REQUEST.replace("}", ",\"nonce\":\"private\"}")).is_err());
        assert!(record(&REQUEST.replace("\"request\"", "\"../request\"")).is_err());
    }

    #[test]
    fn refresh_requests_require_the_original_account_and_runtime_digest() {
        let input = REQUEST.replace("\"second\"", "\"first\"");
        let refresh = input.replace(
            "}",
            &format!(
                ",\"purpose\":\"runtime-refresh\",\"runtimeDigest\":\"{}\"}}",
                "a".repeat(64)
            ),
        );
        assert!(record(&refresh).is_ok());
        assert!(
            record(&refresh.replace("\"toAccount\":\"first\"", "\"toAccount\":\"different\""))
                .is_err()
        );
        assert!(record(&input.replace("}", ",\"purpose\":\"runtime-refresh\"}")).is_err());
    }

    #[test]
    fn failed_request_can_retain_only_its_exact_not_issued_receipt() {
        let failed = REQUEST.replace("\"pending\"", "\"failed\"");
        let receipt = serde_json::json!({
            "version": 1, "purpose": "docker-plan-move-not-issued-v1",
            "code": "CAPACITY", "action": "begin", "publication": "not-issued",
            "id": "request", "employeeId": "employee", "sessionId": "source",
            "sessionGeneration": 17, "toAccount": "second", "requestDigest": "f".repeat(64),
        });
        let wire = failed.replace("}", &format!(",\"startRefusal\":{receipt}}}"));
        assert!(record(&wire).is_ok());
        assert!(record(&wire.replace("\"failed\"", "\"pending\"")).is_err());
        assert!(
            record(&wire.replace("\"sessionGeneration\":17", "\"sessionGeneration\":1.5")).is_err()
        );
        assert!(record(&wire.replacen("\"employee\"", "\"someone-else\"", 1)).is_err());
    }

    #[test]
    fn restart_retires_preapproval_nonces_and_keeps_inflight_records() {
        let pending = REQUEST.replace("}", &format!(",\"nonceHash\":\"{}\"}}", "a".repeat(64)));
        let running = REQUEST
            .replace("\"request\"", "\"running\"")
            .replace("\"pending\"", "\"executing\"");
        let wire = after_restart(&format!("[{pending},{running}]")).unwrap();
        assert!(wire.contains(r#""phase":"reauthorize-required""#));
        assert!(wire.contains(r#""phase":"executing""#));
        assert!(!wire.contains("nonceHash"));
        assert!(wire.contains(r#""retired":[{"id":"request","sessionId":"source"}]"#));
        assert!(wire.contains(r#""name":"Escaped \ud800""#));
    }
}
