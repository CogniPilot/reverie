//! Single writer for the console's named subscription profile catalogue.
use crate::private_document::{Document, Edit};
use crate::private_fs::owned_stamp;
use crate::{
    StoreError, audit_line,
    error::{Result, StoreFault, finalized},
    private_fs::Directory,
};
use reverie_contracts::{
    js_json::quote,
    subscription_profiles_v1::{self as v1, JsString, Profile},
};
use std::{path::Path, time::Duration};

const DOCUMENT: Document<'static> = Document {
    name: v1::FILE_NAME,
    lock: "subscription-profiles.lock",
    temporary: ".subscription-profiles-",
    bound: v1::MAX_FILE_BYTES,
    stamp: owned_stamp,
};

/// Record a confirmed label change in the shared owner audit log.
pub fn audit_rename(
    root: &Path,
    now: u64,
    administrator: &str,
    profile: &Profile,
    from: &JsString,
) -> Result<()> {
    let mut line = format!(r#"{{"ts":{now},"admin":"#);
    quote(&mut line, &administrator.encode_utf16().collect::<Vec<_>>());
    line.push_str(r#","action":"profile_rename","target":"#);
    quote(&mut line, profile.id.units());
    line.push_str(r#","detail":{"from":"#);
    quote(&mut line, from.units());
    line.push_str(r#","to":"#);
    quote(&mut line, profile.label.units());
    line.push_str("}}\n");
    if line.len() > 4096 {
        return Err(StoreError::Refused(StoreFault::StoreBound));
    }
    let directory = Directory::open_owner_writable(root)?;
    let written = audit_line::append(&directory, "admin-audit.jsonl", line.as_bytes());
    finalized(finalized(written, directory.check()), directory.close())
}

pub enum Update<T> {
    Keep(T),
    Write(Vec<Profile>, T),
}

#[derive(Debug)]
pub enum UpdateError {
    InvalidFile,
    Store(StoreError),
}

/// Observe and mutate under the same lock. Missing first-use data is distinct
/// from an explicitly empty catalogue. No provider login is opened here.
pub fn update<T>(
    root: &Path,
    apply: impl FnOnce(Option<Vec<Profile>>) -> Update<T>,
) -> std::result::Result<T, UpdateError> {
    DOCUMENT
        .update(root, Duration::from_secs(2), |current| {
            let profiles = current
                .existing()
                .map(|raw| v1::parse_file(raw, v1::Platform::Posix))
                .transpose();
            let Ok(profiles) = profiles else {
                return Ok(Edit::Keep(Err(UpdateError::InvalidFile)));
            };
            Ok(match apply(profiles) {
                Update::Keep(value) => Edit::Keep(Ok(value)),
                Update::Write(profiles, value) => match v1::encode_file(&profiles) {
                    Ok(bytes) => Edit::Replace(bytes, Ok(value)),
                    Err(_) => Edit::Keep(Err(UpdateError::InvalidFile)),
                },
            })
        })
        .map_err(UpdateError::Store)?
}
