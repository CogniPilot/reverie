use super::{INVALID, Result, entry, integer, require, text};
use crate::{
    docker_worker_credential::hex32,
    docker_worker_selection::valid_plan_start_ticks,
    js_json::{Object, Value},
};
use reverie_core::plan_move::source::Init;

pub(super) fn required<'a>(row: &'a Object, key: &str) -> Result<&'a Object> {
    entry(row, key)?.ok_or(INVALID)
}

pub(super) fn valid_digest(value: &str) -> bool {
    hex32(value).is_some()
}

pub(super) fn init(row: &Object) -> Result<Init> {
    let pid = integer(row, "pid")
        .filter(|pid| (1..=i32::MAX as u64).contains(pid))
        .ok_or(INVALID)?;
    let start_ticks = text(row, "startTicks");
    require(valid_plan_start_ticks(&start_ticks), INVALID)?;
    Ok(Init {
        pid: pid as u32,
        start_ticks,
    })
}

pub(super) fn init_value(init: Option<&Init>) -> Value {
    let Some(init) = init else { return Value::Null };
    let mut value = Object::default();
    value.set("pid", Value::Number(f64::from(init.pid)));
    value.set("startTicks", string(&init.start_ticks));
    Value::Object(value)
}

pub(super) fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}
