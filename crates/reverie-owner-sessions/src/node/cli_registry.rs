//! Console transport for the checked CLI registry store.
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Buffer},
};
use napi_derive::napi;
use reverie_store::cli_registry;
use std::path::PathBuf;

#[napi(object, object_from_js = false)]
pub struct OfficeCliRegistryRead {
    pub kind: &'static str,
    pub raw: Option<Buffer>,
    pub quarantined: Option<String>,
}

#[napi]
pub fn office_read_cli_registry(root: String, quarantine: bool) -> Result<OfficeCliRegistryRead> {
    let state = cli_registry::read_console_overrides(&PathBuf::from(root), quarantine)
        .map_err(|error| Error::from_reason(error.to_string()))?;
    let (kind, raw, quarantined) = match state {
        cli_registry::ConsoleOverrides::Missing => ("missing", None, None),
        cli_registry::ConsoleOverrides::Ready(bytes) => ("ready", Some(bytes.into()), None),
        cli_registry::ConsoleOverrides::Malformed { quarantined } => {
            ("malformed", None, quarantined)
        }
    };
    Ok(OfficeCliRegistryRead {
        kind,
        raw,
        quarantined,
    })
}

#[napi]
pub fn office_publish_cli_modes(
    root: String,
    expected: Option<Buffer>,
    custom: Vec<String>,
) -> Result<()> {
    cli_registry::publish_modes(&PathBuf::from(root), expected.as_deref(), &custom)
        .map_err(|error| Error::from_reason(error.to_string()))
}

#[napi]
pub fn office_replace_cli_registry(
    root: String,
    expected: Option<Buffer>,
    next: String,
) -> AsyncTask<ReplaceCliRegistry> {
    AsyncTask::new(ReplaceCliRegistry {
        root: root.into(),
        expected: expected.map(|bytes| bytes.to_vec()),
        next: next.into_bytes(),
    })
}

pub struct ReplaceCliRegistry {
    root: PathBuf,
    expected: Option<Vec<u8>>,
    next: Vec<u8>,
}

impl Task for ReplaceCliRegistry {
    type Output = bool;
    type JsValue = bool;

    fn compute(&mut self) -> Result<Self::Output> {
        cli_registry::replace_overrides(
            &self.root,
            self.expected.as_deref(),
            std::mem::take(&mut self.next),
        )
        .map_err(|error| Error::from_reason(error.to_string()))
    }

    fn resolve(&mut self, _env: Env, replaced: Self::Output) -> Result<Self::JsValue> {
        Ok(replaced)
    }
}
