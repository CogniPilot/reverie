//! Off-thread transport for the checked CLI registry writer.
use napi::{
    Env, Error, Result, Task,
    bindgen_prelude::{AsyncTask, Buffer},
};
use napi_derive::napi;
use reverie_store::cli_registry;
use std::path::PathBuf;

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
