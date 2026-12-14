//! Bounded JSON lines exchanged with a transitional Office client.
use serde::de::DeserializeOwned;
use std::io::{BufRead, Read as _};

pub(crate) const MAX_RESPONSE: u64 = 32 * 1024 * 1024;

pub(crate) fn receive<T: DeserializeOwned>(input: &mut impl BufRead, limit: u64) -> Option<T> {
    let mut line = Vec::new();
    let size = input.take(limit).read_until(b'\n', &mut line).ok()?;
    if size == 0 || line.last() != Some(&b'\n') {
        return None;
    }
    serde_json::from_slice(&line).ok()
}
