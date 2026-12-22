//! The installed plan fallback snapshot, including remembered billing observations.
use crate::js_json::{self, Object, Value};

pub const FILE_NAME: &str = "plan-fallback.json";
pub const MAX_BYTES: usize = 1024 * 1024;
const PURPOSE: &str = "plan-fallback-v1";

#[derive(Debug)]
pub struct InvalidState;

pub struct State(Object);

impl Default for State {
    fn default() -> Self {
        let mut fields = Object::default();
        for &(name, _) in REQUIRED {
            fields.set(name, Value::Object(Object::default()));
        }
        Self(fields)
    }
}

impl State {
    pub fn decode_document(bytes: &[u8]) -> Result<Self, InvalidState> {
        let mut value = parse(std::str::from_utf8(bytes).map_err(|_| InvalidState)?)?;
        if value.remove_named("version") != Some(Value::Number(1.0))
            || value.remove_named("purpose") != Some(string(PURPOSE))
        {
            return Err(InvalidState);
        }
        Self::validate(value)
    }

    pub fn decode_state(wire: &str) -> Result<Self, InvalidState> {
        Self::validate(parse(wire)?)
    }

    fn validate(value: Object) -> Result<Self, InvalidState> {
        fields(&value, REQUIRED, OPTIONAL)
            .then_some(Self(value))
            .ok_or(InvalidState)
    }

    pub fn state_json(&self) -> String {
        encode(&Value::Object(self.0.clone()))
    }

    pub fn into_document(self) -> Result<Vec<u8>, InvalidState> {
        let mut document = Object::default();
        document.set("version", Value::Number(1.0));
        document.set("purpose", string(PURPOSE));
        for (key, value) in self.0.into_entries() {
            document.insert(key, value);
        }
        let encoded = encode(&Value::Object(document)).into_bytes();
        (encoded.len() <= MAX_BYTES)
            .then_some(encoded)
            .ok_or(InvalidState)
    }

    pub fn extra_usage_at(&self, account: &[u16]) -> Option<f64> {
        let Value::Object(times) = self.0.get("extraUsage")? else {
            return None;
        };
        let Value::Number(at) = times.get_units(account)? else {
            return None;
        };
        Some(*at)
    }

    pub fn set_extra_usage_at(&mut self, account: Vec<u16>, at: f64) -> Result<(), InvalidState> {
        let value = Value::Number(at);
        if !map_key(&account) || !time(&value) {
            return Err(InvalidState);
        }
        let Some(Value::Object(times)) = self.0.get_mut("extraUsage") else {
            return Err(InvalidState);
        };
        times.insert(account, value);
        Ok(())
    }
}

fn parse(wire: &str) -> Result<Object, InvalidState> {
    if wire.len() > MAX_BYTES {
        return Err(InvalidState);
    }
    match js_json::parse(wire, 12).map_err(|_| InvalidState)? {
        Value::Object(value) => Ok(value),
        _ => Err(InvalidState),
    }
}

fn string(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}

fn encode(value: &Value) -> String {
    let mut output = String::new();
    js_json::stringify(value, &mut output);
    output
}

type Rule = (&'static str, fn(&Value) -> bool);

const REQUIRED: &[Rule] = &[
    ("placements", |value| map(value, placement)),
    ("marks", |value| map(value, mark)),
    ("failed", |value| map(value, |attempts| map(attempts, time))),
    ("lastMoveAt", |value| map(value, time)),
    ("notices", |value| map(value, notice)),
    ("extraUsage", |value| map(value, time)),
];

const OPTIONAL: &[Rule] = &[("inFlight", flight), ("ownMoves", |value| map(value, time))];

fn fields(object: &Object, required: &[Rule], optional: &[Rule]) -> bool {
    let present_optional = optional
        .iter()
        .filter(|(key, _)| object.get(key).is_some())
        .count();
    object.len() == required.len() + present_optional
        && required
            .iter()
            .all(|(key, validate)| object.get(key).is_some_and(validate))
        && optional
            .iter()
            .all(|(key, validate)| object.get(key).is_none_or(validate))
}

fn object(value: &Value, required: &[Rule], optional: &[Rule]) -> bool {
    matches!(value, Value::Object(value) if fields(value, required, optional))
}

fn map(value: &Value, element: impl Fn(&Value) -> bool) -> bool {
    matches!(value, Value::Object(object) if object.entries().iter().all(|(key, value)| {
        map_key(key) && element(value)
    }))
}

fn map_key(key: &[u16]) -> bool {
    (1..=100).contains(&key.len()) && !"__proto__".encode_utf16().eq(key.iter().copied())
}

fn number(value: &Value, max: f64) -> bool {
    matches!(value, Value::Number(number) if (0.0..=max).contains(number) && number.fract() == 0.0)
}

fn time(value: &Value) -> bool {
    number(value, 9_007_199_254_740_991.0)
}

fn text(value: &Value, min: usize, max: usize) -> bool {
    matches!(value, Value::String(text) if (min..=max).contains(&text.len()))
}

fn id(value: &Value) -> bool {
    text(value, 1, 100)
}

fn reason(value: &Value) -> bool {
    text(value, 0, 300)
}

fn choice(value: &Value, allowed: &[&str]) -> bool {
    matches!(value, Value::String(text) if allowed.iter().any(|word| word.encode_utf16().eq(text.iter().copied())))
}

fn placement(value: &Value) -> bool {
    object(
        value,
        &[
            ("originalAccountId", id),
            ("originalLabel", id),
            ("movedTo", id),
            ("movedToLabel", id),
            ("movedAt", time),
        ],
        &[
            ("cause", |value| choice(value, &["limit", "rebalance"])),
            ("movedFrom", id),
        ],
    )
}

fn flight(value: &Value) -> bool {
    object(
        value,
        &[
            ("moveId", id),
            ("employeeId", id),
            ("kind", |value| {
                choice(value, &["away", "limit", "rebalance", "back", "choice"])
            }),
            ("actor", id),
            ("fromAccount", id),
            ("fromLabel", id),
            ("toAccount", id),
            ("toLabel", id),
            ("originalAccountId", id),
            ("originalLabel", id),
            ("reason", reason),
            ("at", time),
        ],
        &[("owner", |value| text(value, 0, 200))],
    )
}

fn mark(value: &Value) -> bool {
    object(
        value,
        &[
            ("kind", |value| choice(value, &["signed-out", "refused"])),
            ("reason", reason),
            ("since", time),
            ("lastAt", time),
            ("strikes", |value| number(value, 100.0)),
        ],
        &[("clearedAt", time)],
    )
}

fn notice(value: &Value) -> bool {
    object(value, &[("since", time), ("at", time)], &[])
}
