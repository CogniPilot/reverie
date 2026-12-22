//! Monotonic updates to schema-checked plan move cursors. Journal data can
//! refuse a transition. Permission to issue an effect comes from the live actor.
mod company;
mod dispatch;
mod ephemeral;
mod evidence;
mod identity;
mod original_stop;
mod preparation;
mod provision;
mod reader;
mod tasks;
mod work_phase;

use crate::js_json::{self, Object, Value};
pub use company::{company_target_projection, require_company_target};
pub use dispatch::{DispatchPreparation, IssuedDispatch};
pub use identity::IdentityInstallation;
pub use original_stop::OriginalStop;
pub use preparation::{ImagePreparation, ImageQualification};
pub use provision::{Provisioning, TargetObservation};
pub use reader::{ReaderJournal, ReaderState};
pub use work_phase::WorkPhase;

type Result<T> = std::result::Result<T, &'static str>;

const INVALID: &str = "Invalid Docker plan move cursor";

pub struct CursorPublication {
    pub before: String,
    pub after: String,
}

/// Build a compare-and-swap edit against the unchanged cursor.
pub fn checkpoint(cursor: &mut Object, key: &str, receipt: Object) -> CursorPublication {
    let before = cursor_wire(cursor);
    cursor.set(key, Value::Object(receipt));
    CursorPublication {
        before,
        after: cursor_wire(cursor),
    }
}

fn cursor_wire(cursor: &Object) -> String {
    let mut wire = String::new();
    js_json::stringify_object(cursor, &mut wire, false);
    wire
}

pub fn validate(before: &str, after: &str) -> Result<()> {
    let before = object(before)?;
    let after = object(after)?;
    validate_objects(&before, &after)
}

/// Compare two already decoded cursor objects using the journal's edit rules.
pub fn validate_objects(before: &Object, after: &Object) -> Result<()> {
    require(
        before.get("epoch").is_some()
            && before.get("seed").is_some()
            && fields_equal(before, after, &["epoch", "seed"]),
        "Docker plan actor or immutable seed changed",
    )?;
    material(before, after)?;
    source_stop(entry(before, "sourceStop")?, entry(after, "sourceStop")?)?;
    source_reader(
        entry(before, "sourceReader")?,
        entry(after, "sourceReader")?,
    )?;
    publications(before, after)?;
    work(before, after)
}

pub fn task_allowed(before: Option<&str>, after: &str) -> bool {
    let (Ok(before), Ok(after)) = (before.map(object).transpose(), object(after)) else {
        return false;
    };
    tasks::allowed(before.as_ref(), &after)
}

pub fn ephemeral_allowed(before: Option<&str>, after: &str) -> bool {
    let (Ok(before), Ok(after)) = (before.map(object).transpose(), object(after)) else {
        return false;
    };
    ephemeral::allowed(before.as_ref(), &after)
}

fn object(wire: &str) -> Result<Object> {
    require(wire.len() <= 8 * 1024 * 1024, INVALID)?;
    match js_json::parse_unique(wire, 128) {
        Ok(Value::Object(object)) => Ok(object),
        _ => Err(INVALID),
    }
}

fn material(before: &Object, after: &Object) -> Result<()> {
    let prior_material = before.get("material");
    let next_material = after.get("material");
    let prior_work = before.get("work").is_some();
    require(
        prior_material.is_none() || same(prior_material, next_material),
        "Resolved Docker plan material changed",
    )?;
    require(
        !(prior_work && prior_material.is_none() && next_material.is_some()),
        "Historical Docker work cannot acquire replacement material",
    )?;
    require(
        prior_work || after.get("work").is_none() || next_material.is_some(),
        "New Docker work requires its resolved material",
    )
}

fn source_stop(before: Option<&Object>, after: Option<&Object>) -> Result<()> {
    let Some(before) = before else { return Ok(()) };
    if phase(before) == "closed" {
        return require(
            after.is_some_and(|after| same_object(before, after, &[])),
            "Docker plan source closure regressed",
        );
    }
    let after = after.ok_or("Docker plan source closure disappeared")?;
    require(
        same_object(before, after, &["phase", "terminalStateDigest"]),
        "Docker plan source closure changed",
    )
}

fn source_reader(before: Option<&Object>, after: Option<&Object>) -> Result<()> {
    let Some(before) = before else {
        return require(
            after.is_none_or(|after| phase(after) == "create-issued"),
            "Source reader requires its original create intent",
        );
    };
    let error = "Source reader immutable scope changed";
    let after = after.ok_or(error)?;
    require(
        fields_equal(before, after, &["name", "imageId", "configurationDigest"])
            && kept(before, after, "containerId")
            && kept(before, after, "init"),
        error,
    )?;
    let old = phase(before);
    let new = phase(after);
    let advances = matches!(
        (old.as_str(), new.as_str()),
        ("create-issued", "created" | "closed")
            | ("created", "start-issued" | "running" | "closed")
            | ("start-issued", "running" | "closed")
            | ("running", "close-issued" | "closed")
            | ("close-issued", "closed")
    );
    require(
        advances || same_object(before, after, &[]),
        "Source reader cursor changed",
    )
}

fn publications(before: &Object, after: &Object) -> Result<()> {
    let handoff = entry(before, "handoff")?;
    let submitted = entry(after, "handoff")?;
    require(
        handoff.is_some() || submitted.is_none_or(|row| phase(row) != "submitted"),
        "Docker plan handoff requires its original input intent",
    )?;
    require(
        kept(before, after, "paidDispatch"),
        "Docker plan publication changed",
    )?;
    receipt(
        entry(before, "companyPublication")?,
        entry(after, "companyPublication")?,
        "published",
    )?;
    receipt(handoff, submitted, "submitted")
}

fn receipt(before: Option<&Object>, after: Option<&Object>, completed: &str) -> Result<()> {
    let Some(before) = before else { return Ok(()) };
    require(
        after.is_some_and(|after| {
            (phase(before) == "issued"
                && phase(after) == completed
                && fields_equal(before, after, &["digest"]))
                || same_object(before, after, &[])
        }),
        "Docker plan publication changed",
    )
}

fn work(before: &Object, after: &Object) -> Result<()> {
    let Some(prior) = entry(before, "work")? else {
        return Ok(());
    };
    let next = entry(after, "work")?.ok_or("Docker plan native work disappeared")?;
    let old = entry(prior, "ephemeralRestoration")?;
    let new = entry(next, "ephemeralRestoration")?;
    require(
        same(
            prior.get("ephemeralRestoration"),
            next.get("ephemeralRestoration"),
        ) || (before.get("paidDispatch").is_none()
            && new.is_some_and(|new| ephemeral::allowed(old, new))),
        "Docker plan ephemeral task changed",
    )?;
    require(
        same_object(
            prior,
            next,
            &[
                "phase",
                "tasks",
                "pool",
                "destination",
                "ephemeralRestoration",
            ],
        ) && WorkPhase::read(prior)? <= WorkPhase::read(next)?
            && kept(prior, next, "pool")
            && kept(prior, next, "destination"),
        "Docker plan native work changed",
    )?;
    tasks::validate(prior, next)
}

fn require(value: bool, error: &'static str) -> Result<()> {
    value.then_some(()).ok_or(error)
}

fn entry<'a>(row: &'a Object, key: &str) -> Result<Option<&'a Object>> {
    match row.get(key) {
        Some(Value::Object(value)) => Ok(Some(value)),
        None => Ok(None),
        _ => Err(INVALID),
    }
}

fn items<'a>(row: &'a Object, key: &str) -> Result<&'a [Value]> {
    match row.get(key) {
        Some(Value::Array(values)) => Ok(values),
        None => Ok(&[]),
        _ => Err(INVALID),
    }
}

fn text(row: &Object, key: &str) -> String {
    match row.get(key) {
        Some(Value::String(units)) => String::from_utf16_lossy(units),
        _ => String::new(),
    }
}

fn phase(row: &Object) -> String {
    text(row, "phase")
}

fn integer(row: &Object, key: &str) -> Option<u64> {
    match row.get(key) {
        Some(Value::Number(value))
            if (0.0..=9_007_199_254_740_991.0).contains(value) && value.fract() == 0.0 =>
        {
            Some(*value as u64)
        }
        _ => None,
    }
}

fn fields_equal(left: &Object, right: &Object, keys: &[&str]) -> bool {
    keys.iter().all(|key| same(left.get(key), right.get(key)))
}

fn kept(left: &Object, right: &Object, key: &str) -> bool {
    left.get(key)
        .is_none_or(|value| same(Some(value), right.get(key)))
}

fn same(left: Option<&Value>, right: Option<&Value>) -> bool {
    match (left, right) {
        (Some(Value::Object(left)), Some(Value::Object(right))) => same_object(left, right, &[]),
        (Some(Value::Array(left)), Some(Value::Array(right))) => same_array(left, right),
        _ => left == right,
    }
}

fn same_array(left: &[Value], right: &[Value]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| same(Some(left), Some(right)))
}

fn same_object(left: &Object, right: &Object, skip: &[&str]) -> bool {
    let skip: Vec<Vec<u16>> = skip
        .iter()
        .map(|key| key.encode_utf16().collect())
        .collect();
    unskipped(left, &skip) == unskipped(right, &skip) && matching_entries(left, right, &skip)
}

fn unskipped(row: &Object, skip: &[Vec<u16>]) -> usize {
    row.len()
        - skip
            .iter()
            .filter(|key| row.get_units(key).is_some())
            .count()
}

fn matching_entries(left: &Object, right: &Object, skip: &[Vec<u16>]) -> bool {
    left.entries()
        .iter()
        .all(|(key, value)| skip.contains(key) || same(Some(value), right.get_units(key)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immutable_seed_comparison_preserves_javascript_strings_without_key_order() {
        let before = r#"{"epoch":"original","seed":{"context":[{"note":"\ud800","x":7}]}}"#;
        let same_seed = r#"{"epoch":"original","seed":{"context":[{"x":7,"note":"\ud800"}]}}"#;
        let changed = same_seed.replace(r"\ud800", r"\ud801");
        assert_eq!(validate(before, same_seed), Ok(()));
        assert_eq!(
            validate(before, &changed),
            Err("Docker plan actor or immutable seed changed")
        );
    }

    #[test]
    fn handoff_can_only_complete_the_saved_intent() {
        let seed = r#"{"epoch":"original","seed":{},"handoff":{"phase":"issued","digest":"one"}}"#;
        let submitted = seed.replace("issued", "submitted");
        let other = submitted.replace("one", "two");
        assert_eq!(validate(seed, &submitted), Ok(()));
        assert_eq!(
            validate(seed, &other),
            Err("Docker plan publication changed")
        );
        assert_eq!(
            validate(&submitted, seed),
            Err("Docker plan publication changed")
        );
        assert_eq!(
            validate(r#"{"epoch":"original","seed":{}}"#, &submitted),
            Err("Docker plan handoff requires its original input intent")
        );
    }
}
