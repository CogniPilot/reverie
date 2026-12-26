//! Bound reads of the settings already published by the Office.
use crate::{
    error::{Result, StoreError, StoreFault},
    private_document::Document,
    private_fs::{Directory, owned_stamp},
};
use reverie_contracts::js_json::{self, Object, Value};
use std::path::Path;

const SETTINGS: Document<'static> = Document {
    name: "settings.json",
    lock: "settings.json.lock",
    temporary: ".settings-",
    bound: 16 * 1024 * 1024,
    stamp: owned_stamp,
};
const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);

pub(crate) fn read(root: &Path) -> Result<Option<Object>> {
    let snapshot = SETTINGS.read_from(Directory::open_owner_writable(root)?)?;
    let Some(bytes) = snapshot.existing() else {
        return Ok(None);
    };
    let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
    match js_json::parse(text, 128).map_err(|_| INVALID)? {
        Value::Object(settings) => Ok(Some(settings)),
        _ => Err(INVALID),
    }
}

pub struct TerminalLimits {
    pub history_lines: u32,
    pub buffer_units: u32,
}

impl TerminalLimits {
    pub fn read(root: &Path) -> Result<Self> {
        let settings = read(root)?.unwrap_or_default();
        let max_default = std::env::var("REVERIE_MAX_TERMINAL_BUFFER")
            .ok()
            .and_then(|raw| raw.parse::<u32>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(32 * 1024 * 1024);
        Ok(Self {
            history_lines: bounded(&settings, "tmuxHistoryLimit", 100_000, 1000, 1_000_000),
            buffer_units: bounded(
                &settings,
                "terminalBufferMaxBytes",
                max_default,
                1 << 20,
                128 << 20,
            ),
        })
    }
}

fn bounded(settings: &Object, field: &str, default: u32, min: u32, max: u32) -> u32 {
    match settings.get(field) {
        Some(Value::Number(value)) if value.is_finite() => {
            value.trunc().clamp(f64::from(min), f64::from(max)) as u32
        }
        _ => default.clamp(min, max),
    }
}
