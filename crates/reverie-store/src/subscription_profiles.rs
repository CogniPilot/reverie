//! Single writer for the console's named subscription profile catalogue.
use crate::StoreError;
use crate::private_document::{Document, Edit};
use crate::private_fs::owned_stamp;
use reverie_contracts::subscription_profiles_v1::{self as v1, Profile};
use std::{path::Path, time::Duration};

const DOCUMENT: Document<'static> = Document {
    name: v1::FILE_NAME,
    lock: "subscription-profiles.lock",
    temporary: ".subscription-profiles-",
    bound: v1::MAX_FILE_BYTES,
    stamp: owned_stamp,
};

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
