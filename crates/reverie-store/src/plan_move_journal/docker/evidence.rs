//! Private journal observations used for denial, completion and recovery history.
use super::{INVALID, Result, as_object, encode, is_text, object, parse, require, text, units};
use reverie_contracts::js_json::{Object, Value};

/// Report only the exact containers owned by this move's private cursor.
pub fn containers(cursor: &str) -> Result<String> {
    let cursor = parse(cursor)?;
    owned_containers(as_object(&cursor)?).map(|value| encode(&Value::Object(value)))
}

pub(in crate::plan_move_journal) fn owned_containers(cursor: &Object) -> Result<Object> {
    let source = object(cursor, "seed")
        .and_then(|seed| object(seed, "source"))
        .and_then(|source| object(source, "binding"))
        .ok_or(INVALID)?;
    let work = object(cursor, "work");
    let mut result = Object::default();
    result.set("source", container(source)?.ok_or(INVALID)?);
    if let Some(destination) = work.and_then(|work| object(work, "destination")) {
        result.set("target", container(destination)?.ok_or(INVALID)?);
    }
    if let Some(reader) = object(cursor, "sourceReader")
        && let Some(container) = container(reader)?
    {
        result.set("sourceHolder", container);
    }
    result.set("helpers", Value::Array(helpers(work)?));
    Ok(result)
}

fn helpers(work: Option<&Object>) -> Result<Vec<Value>> {
    let tasks = match work.and_then(|work| work.get("tasks")) {
        Some(Value::Array(tasks)) => tasks.as_slice(),
        None => &[],
        _ => return Err(INVALID),
    };
    let mut helpers = Vec::new();
    for task in tasks {
        let task = as_object(task)?;
        let Some(role) = ["storage-holder", "leaf-helper", "identity-helper"]
            .into_iter()
            .find(|role| is_text(task, "role", role))
        else {
            continue;
        };
        if let Some(container) = container(task)? {
            let mut helper = Object::default();
            helper.set("role", text(role));
            helper.set("containerId", container);
            helpers.push(Value::Object(helper));
        }
    }
    require(helpers.len() <= 8, INVALID)?;
    Ok(helpers)
}

fn container(value: &Object) -> Result<Option<Value>> {
    let Some(id) = value.get("containerId") else {
        return Ok(None);
    };
    let id = units(Some(id), 64, 64)?;
    require(
        id.iter().copied().all(|unit| {
            (u16::from(b'0')..=u16::from(b'9')).contains(&unit)
                || (u16::from(b'a')..=u16::from(b'f')).contains(&unit)
        }),
        INVALID,
    )?;
    Ok(Some(Value::String(id.to_vec())))
}

pub(in crate::plan_move_journal) fn has_completed_target(cursor: &Object) -> bool {
    object(cursor, "sourceStop").is_some_and(|value| is_text(value, "phase", "closed"))
        && object(cursor, "work").is_some_and(|value| is_text(value, "phase", "ready"))
        && object(cursor, "paidDispatch").is_some()
        && object(cursor, "companyPublication")
            .is_some_and(|value| is_text(value, "phase", "published"))
        && object(cursor, "handoff").is_some_and(|value| is_text(value, "phase", "submitted"))
}

/// Pure comparison against the source closure, after an actor checks the OS.
pub fn restored_compatible(cursor: &str, observed: &str) -> bool {
    let (Ok(cursor), Ok(observed)) = (parse(cursor), parse(observed)) else {
        return false;
    };
    let (Ok(cursor), Ok(observed)) = (as_object(&cursor), as_object(&observed)) else {
        return false;
    };
    restored_source(cursor, observed)
}

pub(super) fn restored_source(cursor: &Object, observed: &Object) -> bool {
    let Some(stop) = object(cursor, "sourceStop").filter(|stop| is_text(stop, "phase", "closed"))
    else {
        return false;
    };
    let Some(before) = object(stop, "sourceInit").and_then(init) else {
        return false;
    };
    init(observed).is_some_and(|observed| observed != before)
        && [
            "sourceReader",
            "material",
            "work",
            "paidDispatch",
            "companyPublication",
            "handoff",
        ]
        .into_iter()
        .all(|field| cursor.get(field).is_none())
}

fn init(value: &Object) -> Option<(f64, &[u16])> {
    let Value::Number(pid) = value.get("pid")? else {
        return None;
    };
    if pid.fract() != 0.0 || !(1.0..=f64::from(i32::MAX)).contains(pid) {
        return None;
    }
    let ticks = units(value.get("startTicks"), 1, 20).ok()?;
    (ticks[0] != u16::from(b'0')
        && ticks
            .iter()
            .all(|unit| (u16::from(b'0')..=u16::from(b'9')).contains(unit)))
    .then_some((*pid, ticks))
}
