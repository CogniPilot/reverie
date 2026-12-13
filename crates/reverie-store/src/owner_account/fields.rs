//! Edit known account fields while retaining the raw JSON values of other fields.
use super::invalid;
use crate::error::Result;
use indexmap::IndexMap;
use serde::Serialize;
use serde_json::value::{RawValue, to_raw_value};

pub(super) type Fields = IndexMap<String, Box<RawValue>>;

pub(super) fn set(fields: &mut Fields, name: &str, value: &impl Serialize) -> Result<()> {
    fields.insert(name.to_owned(), to_raw_value(value).map_err(|_| invalid())?);
    Ok(())
}

pub(super) fn read_fields(input: &[u8]) -> Result<Fields> {
    serde_json::from_slice(input).map_err(|_| invalid())
}

pub(super) fn encode(fields: &Fields) -> Result<Vec<u8>> {
    serde_json::to_vec(fields).map_err(|_| invalid())
}
