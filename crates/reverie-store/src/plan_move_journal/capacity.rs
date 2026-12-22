//! Construct the maximum settled plan journal states in the installed format.
//! A witness accounts for space, and grants no launch or recovery authority.
use super::{
    reservation::{BUDGET, CURSOR, budget},
    status,
};
use crate::plan_move_handoffs::submission_digest;
use reverie_contracts::{
    docker_worker_selection::digest_value,
    js_json::{self, Object, Value},
};
use reverie_core::plan_move::{MAX_JOURNAL_BYTES, settlement_bound};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

macro_rules! obj {
    ($($key:literal => $value:expr),* $(,)?) => {{
        let mut object = Object::default();
        $(object.set($key, $value);)*
        object
    }};
}

macro_rules! value {
    ($($key:literal => $value:expr),* $(,)?) => {
        Value::Object(obj!($($key => $value),*))
    };
}

mod material;
#[cfg(test)]
mod tests;
mod work;

const MAX: f64 = 9_007_199_254_740_991.0;
const INVALID: &str = "Invalid native plan settlement witness";
type Result<T> = std::result::Result<T, &'static str>;

struct Witness<'a> {
    seed: &'a Object,
    epoch: &'a Value,
    source: &'a Object,
    record: &'a Object,
    original: &'a Object,
    target: &'a Object,
}

pub fn maximum_states(seed: &str, epoch: &str) -> Result<String> {
    let seed = decode(seed)?;
    let epoch = text(epoch);
    let states = Witness::new(&seed, &epoch)?.states()?;
    Ok(status::encode(&Value::Array(states.into())))
}

type WitnessKey = [String; 2];
type WitnessCache = VecDeque<(WitnessKey, usize)>;

/// A journal-local cache of maximum cursor sizes. The outer row is measured
/// separately on every admission, even when its cursor seed is unchanged.
#[derive(Clone, Default)]
pub struct SettlementCapacity(Arc<Mutex<WitnessCache>>);

impl SettlementCapacity {
    pub fn budget_wire(&self, record: &str) -> Result<Option<String>> {
        self.budget_record(&decode(record)?)
            .map(|bytes| bytes.map(|bytes| status::encode(&budget(bytes))))
    }

    pub(super) fn budget_record(&self, record: &Object) -> Result<Option<u32>> {
        let Some(value) = record.get(CURSOR) else {
            return if record.get(BUDGET).is_none() {
                Ok(None)
            } else {
                Err("Native capacity requires its Docker journal")
            };
        };
        if !record.get("at").is_some_and(safe_integer)
            || !record.get("recoveredAt").is_none_or(safe_integer)
        {
            return Err("Native plan timestamps require safe integers");
        }
        let cursor = status::object(Some(value)).ok_or(INVALID)?;
        let maximum = self.maximum(cursor)?;
        let bytes = u32::try_from(envelope_size(record) + maximum).map_err(|_| INVALID)?;
        settlement_bound(bytes)
            .map(Some)
            .ok_or("Native capacity bound did not converge")
    }

    fn maximum(&self, cursor: &Object) -> Result<usize> {
        let seed = cursor.get("seed").ok_or(INVALID)?;
        let epoch = cursor.get("epoch").ok_or(INVALID)?;
        let key = [digest_value(seed), digest_value(epoch)];
        if let Some(limit) = self
            .0
            .lock()
            .map_err(|_| INVALID)?
            .iter()
            .find_map(|(cached, limit)| (*cached == key).then_some(*limit))
        {
            return Ok(limit);
        }
        let states = Witness::new(status::object(Some(seed)).ok_or(INVALID)?, epoch)?.states()?;
        let maximum = states
            .iter()
            .map(|state| status::encode(state).len())
            .max()
            .ok_or(INVALID)?;
        let mut known = self.0.lock().map_err(|_| INVALID)?;
        if known.len() >= 100 {
            known.pop_front();
        }
        known.push_back((key, maximum));
        Ok(maximum)
    }
}

fn safe_integer(value: &Value) -> bool {
    matches!(value, Value::Number(number) if number.fract() == 0.0 && number.abs() <= MAX)
}

fn envelope_size(record: &Object) -> usize {
    let mut envelope = Object::default();
    let replaced = [CURSOR, BUDGET, "restoredSource", "dockerAbandonment"];
    for (key, value) in record.entries() {
        if !replaced
            .iter()
            .any(|field| key.iter().copied().eq(field.encode_utf16()))
        {
            envelope.insert(key.clone(), value.clone());
        }
    }
    // Serialize the row once with a placeholder for the already measured cursor.
    envelope.set(CURSOR, Value::Null);
    envelope.set(BUDGET, budget(1));
    let fields = obj!(
        "name" => zeroes(100), "fromAccount" => zeroes(100),
        "phase" => text("recovery-required"), "at" => number(MAX),
        "error" => zeroes(4000), "errorCode" => text(&format!("DOCKER_{}_A", "A".repeat(96 - 9))),
        "sourceStopRequested" => Value::Bool(true), "sourceCleanupVerified" => Value::Bool(true),
        "recoveryAction" => text("adopt-existing"), "recoveredAt" => number(MAX),
    );
    for (key, value) in fields.entries() {
        envelope.insert(key.clone(), value.clone());
    }
    status::encode(&Value::Object(envelope)).len() - "null".len()
}

impl<'a> Witness<'a> {
    fn new(seed: &'a Object, epoch: &'a Value) -> Result<Self> {
        let source = child(seed, "source")?;
        let record = child(source, "record")?;
        Ok(Self {
            seed,
            epoch,
            source,
            record,
            original: child(record, "destination")?,
            target: child(seed, "target")?,
        })
    }

    fn states(&self) -> Result<[Value; 2]> {
        let material = material::Material::new(self.target)?;
        let work = work::maximum(self, &material)?;
        let observation = child(self.source, "observation")?;
        let source_init = match observation.get("kind") {
            Some(kind) if *kind == text("running") => field(observation, "init")?,
            Some(kind) if *kind == text("stopped") => Value::Null,
            _ => return Err(INVALID),
        };
        let reader = value!(
            "version" => number(1.0), "purpose" => text("docker-plan-source-reader-v1"),
            "name" => text(&format!("reverie-boxed-{}", "z".repeat(100))),
            "imageId" => field(child(self.target, "workerImage")?, "imageId")?,
            "configurationDigest" => hex(), "phase" => text("closed"), "containerId" => hex(),
            "init" => value!("pid" => number(MAX), "startTicks" => decimal()),
            "terminalStateDigest" => hex(),
        );
        let state = obj!(
            "version" => number(1.0), "purpose" => text("docker-plan-replacement-v1"),
            "epoch" => self.epoch.clone(), "seed" => Value::Object(self.seed.clone()),
            "sourceStop" => value!(
                "phase" => text("closed"), "epoch" => self.epoch.clone(),
                "sourceContainerId" => field(self.original, "containerId")?,
                "sourceConfigurationDigest" => field(self.original, "configurationDigest")?,
                "sourceInit" => source_init, "terminalStateDigest" => hex(),
            ),
            "sourceReader" => reader, "work" => Value::Object(work.clone()),
            "material" => value!("context" => material.context, "authDigest" => hex()),
        );
        let published = self.published(&state, work)?;
        Ok([Value::Object(state), Value::Object(published)])
    }

    fn published(&self, state: &Object, work: Object) -> Result<Object> {
        let mut record = state.clone();
        let handoff = status::text(self.seed, "handoff", 1, 12000).map_err(|_| INVALID)?;
        record.set("paidDispatch", value!(
            "phase" => text("issued"), "epoch" => self.epoch.clone(),
            "operationId" => field(self.target, "operationId")?, "sessionId" => field(self.target, "sessionId")?,
            "containerId" => field(child(&work, "destination")?, "containerId")?, "recipeDigest" => hex(),
        ));
        record.set("work", Value::Object(work::published(work)?));
        record.set(
            "companyPublication",
            value!("phase" => text("published"), "digest" => hex()),
        );
        record.set(
            "handoff",
            value!("phase" => text("submitted"), "digest" => text(&submission_digest(handoff))),
        );
        Ok(record)
    }
}

fn decode(wire: &str) -> Result<Object> {
    if wire.len() > MAX_JOURNAL_BYTES as usize {
        return Err(INVALID);
    }
    match js_json::parse_unique(wire, 128).map_err(|_| INVALID)? {
        Value::Object(value) => Ok(value),
        _ => Err(INVALID),
    }
}

fn child<'a>(parent: &'a Object, key: &str) -> Result<&'a Object> {
    status::object(parent.get(key)).ok_or(INVALID)
}

fn field(parent: &Object, key: &str) -> Result<Value> {
    parent.get(key).cloned().ok_or(INVALID)
}

fn text(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn zeroes(len: usize) -> Value {
    Value::String(vec![0; len])
}

fn number(value: f64) -> Value {
    Value::Number(value)
}

fn hex() -> Value {
    text(&"f".repeat(64))
}

fn decimal() -> Value {
    text(&"9".repeat(20))
}
