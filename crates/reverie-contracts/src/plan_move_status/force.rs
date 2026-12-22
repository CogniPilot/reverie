use super::{MoveIntent, valid_id};
use crate::{
    docker_worker_credential::MAX_SAFE_GENERATION,
    js_json::{self, Object, Value},
};
use reverie_core::chat_message::trim;

const FIELDS: &[&str] = &[
    "id",
    "employeeId",
    "sessionId",
    "sessionGeneration",
    "toAccount",
    "returnToOffice",
    "handoff",
];

/// Input accepted before an authenticated owner or delegated actor can request a force move.
#[derive(Debug)]
pub struct ForceRequest {
    id: String,
    employee_id: String,
    session_id: String,
    generation: Option<f64>,
    to_account: String,
    return_to_office: bool,
    handoff: Vec<u16>,
}

impl ForceRequest {
    pub fn parse(wire: Option<&str>) -> Result<Self, String> {
        let value = wire
            .map(|wire| js_json::parse_unique(wire, 16))
            .transpose()
            .map_err(|_| "Invalid force move request".to_owned())?;
        let Some(Value::Object(body)) = value.as_ref() else {
            return Err(wrong_type("object", value.as_ref()));
        };
        let request = Self {
            id: id(body.get("id"))?,
            employee_id: id(body.get("employeeId"))?,
            session_id: id(body.get("sessionId"))?,
            generation: body.get("sessionGeneration").map(generation).transpose()?,
            to_account: id(body.get("toAccount"))?,
            return_to_office: return_to_office(body.get("returnToOffice"))?,
            handoff: bounded_text(body.get("handoff"), 12_000, trim)?.to_vec(),
        };
        reject_unknown(body)?;
        Ok(request)
    }

    /// Canonical transport of checked fields, including the original trimmed UTF-16 handoff.
    pub fn input_json(&self) -> String {
        let mut wire = String::new();
        js_json::stringify(&Value::Object(self.input()), &mut wire);
        wire
    }

    fn input(&self) -> Object {
        let mut input = Object::default();
        input.set("id", Value::String(self.id.encode_utf16().collect()));
        input.set(
            "employeeId",
            Value::String(self.employee_id.encode_utf16().collect()),
        );
        input.set(
            "sessionId",
            Value::String(self.session_id.encode_utf16().collect()),
        );
        if let Some(value) = self.generation {
            input.set("sessionGeneration", Value::Number(value));
        }
        input.set(
            "toAccount",
            Value::String(self.to_account.encode_utf16().collect()),
        );
        if self.return_to_office {
            input.set("returnToOffice", Value::Bool(true));
        }
        input.set("handoff", Value::String(self.handoff.clone()));
        input
    }

    /// Bind the checked force request to the selected live source and target mode.
    pub fn prepare(&self, source: &str, mode: &str) -> Result<MoveIntent, &'static str> {
        const INVALID: &str = "Invalid plan move preparation";
        if source.len() > 128 * 1024 {
            return Err(INVALID);
        }
        let source = crate::native_thread::parse_object(source).map_err(|_| INVALID)?;
        let Some(Value::String(session)) = source.get("sessionId") else {
            return Err(INVALID);
        };
        let session = String::from_utf16(session).map_err(|_| INVALID)?;
        let generation = match source.get("sessionGeneration") {
            Some(Value::Number(generation)) => Some(*generation),
            None => None,
            _ => return Err(INVALID),
        };
        let boxed =
            source.get("backend") == Some(&Value::String("docker".encode_utf16().collect()));
        if let Some(refusal) = self.source_refusal(boxed, &session, generation) {
            return Err(refusal);
        }
        if !matches!(mode, "claude" | "codex") {
            return Err(INVALID);
        }
        let handoff = self.plain_handoff().ok_or("Use plain handoff text")?;
        let mut input = self.input();
        input.set(
            "fromAccount",
            source.get("account").cloned().ok_or(INVALID)?,
        );
        input.set("targetMode", Value::String(mode.encode_utf16().collect()));
        input.set("forceBusy", Value::Bool(true));
        input.set("handoff", Value::String(handoff));
        if boxed {
            input.remove_named("sessionGeneration");
            if let Some(generation) = generation {
                input.set("sessionGeneration", Value::Number(generation));
            }
        }
        if let Some(model @ Value::String(value)) = source.get("model")
            && !value.is_empty()
        {
            input.set("model", model.clone());
        }
        MoveIntent::new(input).ok_or(INVALID)
    }

    pub fn permits_actor(&self, owner_browser: bool) -> bool {
        !self.return_to_office || owner_browser
    }

    pub fn source_refusal(
        &self,
        boxed: bool,
        session: &str,
        generation: Option<f64>,
    ) -> Option<&'static str> {
        if self.return_to_office && !boxed {
            return Some("Returning with a move requires a boxed employee");
        }
        if session != self.session_id {
            return Some("The expert changed; refresh before forcing a move");
        }
        if boxed && self.generation.is_some() && generation != self.generation {
            return Some("The expert generation changed; refresh before forcing a move");
        }
        None
    }

    /// The executor receives a single composer line with no terminal control characters.
    pub fn plain_handoff(&self) -> Option<Vec<u16>> {
        let mut output = Vec::with_capacity(self.handoff.len());
        let mut line_break = false;
        for &unit in &self.handoff {
            let is_break = matches!(unit, 10 | 13);
            match unit {
                10 | 13 if !line_break => output.push(32),
                10 | 13 => (),
                0..=8 | 11..=12 | 14..=31 | 127 => return None,
                _ => output.push(unit),
            }
            line_break = is_break;
        }
        Some(output)
    }
}

fn wrong_type(expected: &str, value: Option<&Value>) -> String {
    let received = match value {
        None => "undefined",
        Some(Value::Null) => "null",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::String(_)) => "string",
        Some(Value::Number(_)) => "number",
        Some(Value::Array(_)) => "array",
        Some(Value::Object(_)) => "object",
    };
    format!("Invalid input: expected {expected}, received {received}")
}

fn bounded_text(
    value: Option<&Value>,
    max: usize,
    normalize: impl FnOnce(&[u16]) -> &[u16],
) -> Result<&[u16], String> {
    let Some(Value::String(text)) = value else {
        return Err(wrong_type("string", value));
    };
    let text = normalize(text);
    match text.len() {
        0 => Err("Too small: expected string to have >=1 characters".into()),
        len if len > max => Err(format!(
            "Too big: expected string to have <={max} characters"
        )),
        _ => Ok(text),
    }
}

fn id(value: Option<&Value>) -> Result<String, String> {
    let units = bounded_text(value, 100, |text| text)?;
    let identifier = String::from_utf16_lossy(units);
    if !valid_id(&identifier) {
        return Err("Invalid string: must match pattern /^[a-zA-Z0-9_-]+$/".into());
    }
    Ok(identifier)
}

fn generation(value: &Value) -> Result<f64, String> {
    let Value::Number(number) = value else {
        return Err(wrong_type("number", Some(value)));
    };
    if number.fract() != 0.0 {
        return Err("Invalid input: expected int, received number".into());
    }
    if number.abs() > MAX_SAFE_GENERATION as f64 {
        return Err(format!(
            "Too big: expected int to be <={MAX_SAFE_GENERATION}"
        ));
    }
    if *number <= 0.0 {
        return Err("Too small: expected number to be >0".into());
    }
    Ok(*number)
}

fn return_to_office(value: Option<&Value>) -> Result<bool, String> {
    match value {
        None => Ok(false),
        Some(Value::Bool(true)) => Ok(true),
        _ => Err("Invalid input: expected true".into()),
    }
}

fn reject_unknown(body: &Object) -> Result<(), String> {
    let unexpected = body
        .entries()
        .iter()
        .filter(|(key, _)| {
            !FIELDS
                .iter()
                .any(|field| key.iter().copied().eq(field.encode_utf16()))
        })
        .map(|(key, _)| {
            let mut quoted = String::new();
            js_json::quote(&mut quoted, key);
            quoted
        })
        .collect::<Vec<_>>();
    match unexpected.as_slice() {
        [] => Ok(()),
        [key] => Err(format!("Unrecognized key: {key}")),
        _ => Err(format!("Unrecognized keys: {}", unexpected.join(", "))),
    }
}

#[cfg(test)]
mod tests;
