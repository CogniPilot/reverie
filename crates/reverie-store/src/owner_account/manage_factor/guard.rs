//! Recheck any password and browser proof immediately before an authenticator edit.
use super::{Action, Outcome, Request, Snapshot, next};
use crate::{
    error::Result,
    owner_account::{
        Operation,
        credential_changes::{elapsed, prefix},
        fields::encode,
        invalid, password, read_account, retry, transact,
    },
};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::{
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
struct Credential<'a> {
    #[serde(borrow)]
    password: &'a RawValue,
}

enum PasswordProof {
    NotRequired,
    Verified(Box<RawValue>),
    Refused(Outcome),
}

fn credential(input: &[u8]) -> Result<&RawValue> {
    let observed: Credential<'_> = serde_json::from_slice(input).map_err(|_| invalid())?;
    Ok(observed.password)
}

fn password_proof(path: &Path, request: &Request) -> Result<PasswordProof> {
    if !matches!(&request.action, Action::Disable { .. }) {
        return Ok(PasswordProof::NotRequired);
    }
    let previous = read_account(path)?;
    let Some(bytes) = previous.existing() else {
        return Ok(PasswordProof::Refused(Outcome::Changed));
    };
    let observed: Snapshot<'_> = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if !observed.matches(&request.expected) {
        return Ok(PasswordProof::Refused(Outcome::Changed));
    }
    let current = credential(bytes)?;
    let units = prefix(request.password.as_deref(), 1024);
    let text = Zeroizing::new(String::from_utf16_lossy(&units));
    if !password::verify_installed(text.as_bytes(), current) {
        return Ok(PasswordProof::Refused(Outcome::WrongPassword));
    }
    Ok(PasswordProof::Verified(current.to_owned()))
}

pub(super) fn apply(
    path: &Path,
    wait: Duration,
    mut request: Request,
    bucket: Option<&str>,
    permitted: impl FnOnce() -> bool,
) -> Result<Outcome> {
    let started = Instant::now();
    let proof = password_proof(path, &request)?;
    if let PasswordProof::Refused(outcome) = proof {
        return Ok(outcome);
    }
    let mut outcome = Outcome::Changed;
    transact(path, Operation::Edit, wait, |current| {
        if let PasswordProof::Verified(password) = proof {
            let Some(current) = current else {
                return Ok(None);
            };
            if credential(current)?.get() != password.get() {
                return Ok(None);
            }
            request.now_ms = elapsed(request.now_ms, started);
        }
        let (receipt, fields) = next(current, &request)?;
        let Some(mut fields) = fields else {
            outcome = receipt;
            return Ok(None);
        };
        if let Some(bucket) = bucket {
            retry::clear_bucket(&mut fields, bucket)?;
        }
        if !permitted() {
            return Ok(None);
        }
        outcome = receipt;
        Ok(Some(encode(&fields)?))
    })?;
    Ok(outcome)
}
