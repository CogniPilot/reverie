//! Edits to the two provider-owned settings documents. Use the existing
//! JavaScript JSON contract so unrelated values survive the port unchanged.
use super::{installed, merge};
use crate::js_json::{self, Object, ParseError, Value};
use serde::Deserialize;

const MAX_DEPTH: usize = 128;
const STATUS_LINE_MARKER: &str = "/api/status-telemetry";

const MANAGED_MARKERS: &[&str] = &[
    "REVERIE_BACKGROUND_REWAKE_V",
    "REVERIE_SUBAGENT_STOP_GUARD_V",
    "REVERIE_RM_SCOPE_V",
    "REVERIE_TURN_SUMMARY_V",
    "REVERIE_MEMORY_BRIEF_V",
];

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    Claude,
    Codex,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Edit {
    InspectClaude,
    Hooks {
        provider: Provider,
        install: bool,
        generated: String,
    },
    StripEnvironment {
        keys: Vec<String>,
    },
    SetEnvironment {
        values: String,
    },
    Model {
        value: String,
    },
    StatusLine {
        command: Option<String>,
    },
}

pub enum DocumentChange {
    Unchanged,
    OptedOut,
    Replace(String),
}

impl Edit {
    pub fn provider(&self) -> Provider {
        match self {
            Self::Hooks { provider, .. } => *provider,
            _ => Provider::Claude,
        }
    }

    pub fn apply(&self, original: Option<&str>) -> Result<DocumentChange, ParseError> {
        if matches!(self, Self::InspectClaude) {
            return Ok(DocumentChange::Unchanged);
        }
        let mut document = original.map(object).transpose()?.unwrap_or_default();
        let change = match self {
            Self::InspectClaude => unreachable!("inspection does not read the document"),
            Self::Hooks {
                provider,
                install,
                generated,
            } => hooks(&mut document, *provider, *install, generated)?,
            Self::StripEnvironment { keys } => strip_environment(&mut document, keys),
            Self::SetEnvironment { values } => set_environment(&mut document, values)?,
            Self::Model { value } => model(&mut document, value)?,
            Self::StatusLine { command } => status_line(&mut document, command.as_deref()),
        };
        Ok(change.unwrap_or_else(|| render(document)))
    }
}

fn object(wire: &str) -> Result<Object, ParseError> {
    match js_json::parse(wire, MAX_DEPTH)? {
        Value::Object(object) => Ok(object),
        _ => Err(ParseError::Syntax),
    }
}

fn render(document: Object) -> DocumentChange {
    let mut wire = String::new();
    js_json::stringify_indented(&Value::Object(document), &mut wire);
    wire.push('\n');
    DocumentChange::Replace(wire)
}

fn hooks(
    document: &mut Object,
    provider: Provider,
    install: bool,
    generated: &str,
) -> Result<Option<DocumentChange>, ParseError> {
    let mut before = String::new();
    let empty = Value::Object(Object::default());
    let current = document
        .get("hooks")
        .filter(|value| !matches!(value, Value::Null));
    js_json::stringify(current.unwrap_or(&empty), &mut before);
    if !install && (matches!(provider, Provider::Codex) || !installed(&before)) {
        return Ok(Some(DocumentChange::OptedOut));
    }
    let prefixes = MANAGED_MARKERS
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    let after = merge(&before, generated, &prefixes)?;
    if before == after {
        return Ok(Some(DocumentChange::Unchanged));
    }
    document.set("hooks", js_json::parse(&after, MAX_DEPTH)?);
    Ok(None)
}

fn strip_environment(document: &mut Object, keys: &[String]) -> Option<DocumentChange> {
    let Some(Value::Object(env)) = document.get_mut("env") else {
        return Some(DocumentChange::Unchanged);
    };
    let mut changed = false;
    for key in keys {
        changed |= env.remove_named(key).is_some();
    }
    (!changed).then_some(DocumentChange::Unchanged)
}

fn set_environment(
    document: &mut Object,
    values: &str,
) -> Result<Option<DocumentChange>, ParseError> {
    let mut env = Object::spread(document.get("env"));
    for (key, value) in object(values)?.into_entries() {
        match value {
            Value::String(value) if value.is_empty() => {
                env.remove(&key);
            }
            Value::String(_) => env.insert(key, value),
            _ => return Err(ParseError::Syntax),
        }
    }
    document.set("env", Value::Object(env));
    Ok(None)
}

fn model(document: &mut Object, wire: &str) -> Result<Option<DocumentChange>, ParseError> {
    match js_json::parse(wire, MAX_DEPTH)? {
        Value::String(model) if !model.is_empty() => document.set("model", Value::String(model)),
        Value::String(_) | Value::Null => {
            document.remove_named("model");
        }
        _ => return Err(ParseError::Syntax),
    }
    Ok(None)
}

fn status_line(document: &mut Object, desired: Option<&str>) -> Option<DocumentChange> {
    let current = document
        .get("statusLine")
        .filter(|value| js_json::truthy(value));
    let owned = current.and_then(managed_status_command);
    match (current, owned, desired) {
        (Some(_), None, _) | (_, None, None) => Some(DocumentChange::Unchanged),
        (_, Some(current), Some(desired)) if current == desired => Some(DocumentChange::Unchanged),
        (_, _, Some(desired)) => {
            let mut config = Object::default();
            config.set("type", text("command"));
            config.set("command", text(desired));
            document.set("statusLine", Value::Object(config));
            None
        }
        (_, _, None) => {
            document.remove_named("statusLine");
            None
        }
    }
}

fn managed_status_command(value: &Value) -> Option<String> {
    let Value::Object(config) = value else {
        return None;
    };
    let Some(Value::String(command)) = config.get("command") else {
        return None;
    };
    let command = String::from_utf16_lossy(command);
    command.contains(STATUS_LINE_MARKER).then_some(command)
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}
