use super::{CHANGED, Result};
use reverie_contracts::{
    docker_worker_selection::digest_value,
    js_json::{self, Object, Value},
};

pub(super) fn decode(wire: &str) -> Option<Object> {
    if wire.len() > 1024 * 1024 {
        return None;
    }
    match js_json::parse_unique(wire, 48).ok()? {
        Value::Object(state) => Some(state),
        _ => None,
    }
}

pub(super) fn is_running(state: &Object) -> bool {
    state.get("Running") == Some(&Value::Bool(true))
}

pub(super) fn status(state: &Object, expected: &str) -> bool {
    matches!(state.get("Status"), Some(Value::String(units)) if units.iter().copied().eq(expected.encode_utf16()))
}

pub(super) fn inactive(state: &Object, expected: &str) -> bool {
    status(state, expected)
        && state.get("Pid") == Some(&Value::Number(0.0))
        && ["Running", "Paused", "Restarting", "Dead"]
            .iter()
            .all(|key| state.get(key) == Some(&Value::Bool(false)))
}

pub(super) fn running_pid(state: &Object) -> Option<u32> {
    if !is_running(state)
        || !status(state, "running")
        || ["Paused", "Restarting", "Dead"]
            .iter()
            .any(|key| state.get(key) != Some(&Value::Bool(false)))
    {
        return None;
    }
    match state.get("Pid") {
        Some(Value::Number(pid))
            if (1.0..=f64::from(i32::MAX)).contains(pid) && pid.fract() == 0.0 =>
        {
            Some(*pid as u32)
        }
        _ => None,
    }
}

pub(super) fn require_exited<E>(state: &Object) -> Result<(), E> {
    inactive(state, "exited")
        .then_some(())
        .ok_or_else(|| "DOCKER_PLAN_SOURCE_HOLDER_NOT_EXITED".into())
}

pub(super) fn unchanged<E>(first: &Object, last: &Object) -> Result<(), E> {
    same_state(first, last)
        .then_some(())
        .ok_or_else(|| CHANGED.into())
}

pub(super) fn same_state(first: &Object, last: &Object) -> bool {
    let digest = |state: &Object| digest_value(&Value::Object(state.clone()));
    first == last || digest(first) == digest(last)
}
