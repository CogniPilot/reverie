//! Approved move identity and the original durable reservation format.
use crate::{
    docker_worker_credential::uuid,
    docker_worker_selection::digest_value,
    js_json::{self, Object, Value},
};
use reverie_core::plan_move::MAX_JOURNAL_BYTES;

mod admission;
mod preparation;
pub use admission::PreparedSource;

const INPUT_LIMIT: usize = 128 * 1024;
const IDENTITY: [(&str, &str); 6] = [
    ("id", "id"),
    ("employeeId", "employeeId"),
    ("sessionId", "oldSession"),
    ("fromAccount", "fromAccount"),
    ("toAccount", "toAccount"),
    ("purpose", "purpose"),
];
const RESOURCE: [&str; 5] = [
    "operationId",
    "reservationId",
    "profileVersion",
    "profileDigest",
    "previewDigest",
];
const SOURCE: [&str; 4] = ["record", "binding", "providerSourceDigest", "observation"];
const TARGET: [&str; 9] = [
    "sessionId",
    "operationId",
    "credentialId",
    "accountId",
    "provider",
    "model",
    "accountSnapshotDigest",
    "templateDigest",
    "workerImage",
];

pub struct MoveIntent {
    input: Object,
    digest: String,
}

impl MoveIntent {
    pub fn parse(wire: &str) -> Option<Self> {
        Self::new(decode(wire, INPUT_LIMIT)?)
    }

    pub(super) fn new(input: Object) -> Option<Self> {
        for (field, _) in &IDENTITY[..5] {
            if !matches!(input.get(field), Some(Value::String(_))) {
                return None;
            }
        }
        let digest = request_digest(&input)?;
        Some(Self { input, digest })
    }

    pub fn input_json(&self) -> String {
        wire(&Value::Object(self.input.clone()))
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub fn matches_record(&self, wire: &str, owner: Option<&[u16]>) -> bool {
        decode(wire, MAX_JOURNAL_BYTES as usize).is_some_and(|row| {
            row.get("owner") == owner.map(|name| Value::String(name.to_vec())).as_ref()
                && self.same_request(&row)
        })
    }

    pub fn waiting(&self, owner: Option<&[u16]>, name: &[u16], at: f64) -> Option<String> {
        if !at.is_finite() || at < 0.0 {
            return None;
        }
        let mut row = Object::default();
        if let Some(owner) = owner {
            row.set("owner", Value::String(owner.to_vec()));
        }
        for (field, name) in IDENTITY {
            if let Some(value) = self.input.get(field) {
                row.set(name, value.clone());
            }
        }
        row.set("name", Value::String(name.to_vec()));
        row.set("phase", text("waiting"));
        row.set("at", Value::Number(at));
        row.set("requestDigest", text(&self.digest));
        for field in ["runtimeDigest", "resourceIntent", "resourceOwnerScope"] {
            if let Some(value) = self.input.get(field) {
                row.set(field, value.clone());
            }
        }
        Some(wire(&Value::Object(row)))
    }

    fn seal_seed(&self, source: &Object, target: &Object) -> Option<String> {
        let mut target = project(target, &TARGET);
        let record = object(source.get("record"))?;
        let binding = object(source.get("binding"))?;
        let generation = binding.get("sessionGeneration")?;
        let Value::Number(generation_number) = generation else {
            return None;
        };
        if !same(record, "employeeId", &self.input, "employeeId")
            || !same(binding, "sessionId", &self.input, "sessionId")
            || self
                .input
                .get("sessionGeneration")
                .is_some_and(|expected| expected != generation)
            || !same(&target, "accountId", &self.input, "toAccount")
        {
            return None;
        }
        target.set("sessionGeneration", Value::Number(generation_number + 1.0));
        target.set("runtimeNamespace", text("session-v1"));
        let mut account = Object::default();
        account.set("kind", text("canonical"));
        target.set("accountSource", Value::Object(account));
        let mut seed = project(&self.input, &["forceBusy", "returnToOffice", "handoff"]);
        seed.set("version", Value::Number(1.0));
        seed.set("purpose", text("docker-plan-replacement-seed-v1"));
        seed.set("moveId", self.input.get("id")?.clone());
        seed.set("source", Value::Object(project(source, &SOURCE)));
        seed.set("target", Value::Object(target));
        seed.set("requestDigest", text(&self.digest));
        let wire = wire(&Value::Object(seed));
        super::valid_seed_scope(&wire).then_some(wire)
    }

    /// A fresh cursor can carry only the exact request and the actor's selected
    /// source and target. The caller owns authority, capacity and the journal lock.
    pub fn reservation(&self, row: &str, seed: &str, epoch: &str) -> Option<String> {
        if !super::valid_seed_scope(seed) {
            return None;
        }
        let mut row = decode(row, MAX_JOURNAL_BYTES as usize)?;
        let seed = decode(seed, MAX_JOURNAL_BYTES as usize)?;
        self.check_reservation(&row, &seed, epoch)?;
        let session = object(seed.get("target"))?.get("sessionId")?.clone();
        let mut cursor = Object::default();
        cursor.set("version", Value::Number(1.0));
        cursor.set("purpose", text("docker-plan-replacement-v1"));
        cursor.set("epoch", text(epoch));
        cursor.set("seed", Value::Object(seed));
        row.set("newSession", session);
        row.set("dockerReplacement", Value::Object(cursor));
        Some(wire(&Value::Object(row)))
    }

    fn check_reservation(&self, row: &Object, seed: &Object, epoch: &str) -> Option<()> {
        let source = object(seed.get("source"))?;
        let record = object(source.get("record"))?;
        let binding = object(source.get("binding"))?;
        let target = object(seed.get("target"))?;
        if !uuid(epoch)
            || !self.same_request(row)
            || row.get("phase") != Some(&text("waiting"))
            || row.get("newSession").is_some()
            || row.get("dockerReplacement").is_some()
            || seed.get("version") != Some(&Value::Number(1.0))
            || seed.get("purpose") != Some(&text("docker-plan-replacement-seed-v1"))
            || !self.matches_seed(seed)
            || !same(record, "employeeId", row, "employeeId")
            || !same(record, "owner", row, "owner")
            || !same(binding, "sessionId", row, "oldSession")
            || self
                .input
                .get("sessionGeneration")
                .is_some_and(|value| binding.get("sessionGeneration") != Some(value))
            || !same(target, "accountId", row, "toAccount")
        {
            return None;
        }
        Some(())
    }

    fn same_request(&self, row: &Object) -> bool {
        IDENTITY
            .iter()
            .all(|(field, name)| same(&self.input, field, row, name))
            && row.get("requestDigest") == Some(&text(&self.digest))
    }

    fn matches_seed(&self, seed: &Object) -> bool {
        same(&self.input, "id", seed, "moveId")
            && seed.get("requestDigest") == Some(&text(&self.digest))
            && ["forceBusy", "returnToOffice", "handoff"]
                .iter()
                .all(|field| same(&self.input, field, seed, field))
    }
}

fn request_digest(input: &Object) -> Option<String> {
    let Some(force @ Value::Bool(_)) = input.get("forceBusy") else {
        return None;
    };
    let mut tuple = vec![force.clone()];
    if input.get("returnToOffice") == Some(&Value::Bool(true)) {
        tuple.push(text("return-to-office"));
    }
    tuple.push(string(input.get("handoff"))?.clone());
    for field in ["model", "targetMode"] {
        tuple.push(match input.get(field) {
            None | Some(Value::Null) => text(""),
            value => string(value)?.clone(),
        });
    }
    if let Some(generation) = input.get("sessionGeneration") {
        tuple.extend([text("session-generation"), generation.clone()]);
    }
    if let Some(purpose) = input.get("purpose").filter(|value| js_json::truthy(value)) {
        tuple.extend([
            string(Some(purpose))?.clone(),
            input.get("runtimeDigest").cloned().unwrap_or(Value::Null),
        ]);
    }
    if let Some(resource) = input.get("resourceIntent") {
        add_resource(
            &mut tuple,
            object(Some(resource))?,
            input.get("resourceOwnerScope"),
        )?;
    }
    Some(digest_value(&Value::Array(tuple)))
}

fn add_resource(tuple: &mut Vec<Value>, resource: &Object, owner: Option<&Value>) -> Option<()> {
    tuple.push(text("resources-v1"));
    for field in RESOURCE {
        tuple.push(string(resource.get(field))?.clone());
    }
    if let Some(owner) = owner {
        tuple.push(string(Some(owner))?.clone());
    }
    Some(())
}

fn same(left: &Object, key: &str, right: &Object, field: &str) -> bool {
    left.get(key) == right.get(field)
}

fn project(source: &Object, fields: &[&str]) -> Object {
    let mut selected = Object::default();
    for &field in fields {
        if let Some(value) = source.get(field) {
            selected.set(field, value.clone());
        }
    }
    selected
}

fn decode(wire: &str, limit: usize) -> Option<Object> {
    if wire.len() > limit {
        return None;
    }
    match js_json::parse_unique(wire, 128).ok()? {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

fn string(value: Option<&Value>) -> Option<&Value> {
    value.filter(|value| matches!(value, Value::String(_)))
}

fn object(value: Option<&Value>) -> Option<&Object> {
    value.and_then(crate::native_thread::object)
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn wire(value: &Value) -> String {
    let mut output = String::new();
    js_json::stringify(value, &mut output);
    output
}

#[cfg(test)]
mod tests;
