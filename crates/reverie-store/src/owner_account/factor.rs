//! Verify a second factor and commit its use under the owner account flock.
use super::{Operation, invalid, recovery, totp, transact};
use crate::error::Result;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{borrow::Cow, path::Path, time::Duration};
use zeroize::Zeroize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Attempt {
    pub account_id: Option<String>,
    pub epoch: u64,
    pub enabled_at: f64,
    pub secret: String,
    pub code: String,
    pub now_ms: u64,
}

impl Drop for Attempt {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.code.zeroize();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Accepted,
    BadCode,
    ReusedCode,
    Changed,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Factor {
    Totp,
    Recovery,
}

#[derive(Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Identity {
    secret: String,
    enabled_at: f64,
}

impl Identity {
    pub(super) fn observe(current: Authenticator<'_>) -> Self {
        Self {
            secret: current.secret.into_owned(),
            enabled_at: current.enabled_at,
        }
    }

    pub(super) fn matches(&self, current: &Authenticator<'_>) -> bool {
        self.secret == current.secret && self.enabled_at == current.enabled_at
    }
}

impl Drop for Identity {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account<'a> {
    account_id: Option<String>,
    epoch: u64,
    #[serde(borrow)]
    totp: Option<Authenticator<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Authenticator<'a> {
    pub(super) enabled_at: f64,
    #[serde(borrow)]
    pub(super) secret: Cow<'a, str>,
    #[serde(borrow)]
    last_step: Option<&'a RawValue>,
}

/// Replace one borrowed JSON token, preserving the surrounding account bytes.
pub(super) fn replace_token(input: &[u8], old: &RawValue, replacement: &str) -> Result<Vec<u8>> {
    let token = old.get();
    let start = token
        .as_ptr()
        .addr()
        .checked_sub(input.as_ptr().addr())
        .ok_or_else(invalid)?;
    let end = start.checked_add(token.len()).ok_or_else(invalid)?;
    let prefix = input.get(..start).ok_or_else(invalid)?;
    let suffix = input.get(end..).ok_or_else(invalid)?;
    Ok([prefix, replacement.as_bytes(), suffix].concat())
}

impl Authenticator<'_> {
    pub(super) fn step(&self, code: &str, now_ms: u64) -> Result<Step> {
        let Some(step) = totp::match_step(&self.secret, code, now_ms) else {
            return Ok(Step::BadCode);
        };
        let old_step = self.last_step.ok_or_else(invalid)?;
        let last: i64 = serde_json::from_str(old_step.get()).map_err(|_| invalid())?;
        if i128::from(step) <= i128::from(last) {
            return Ok(Step::ReusedCode);
        }
        Ok(Step::Accepted(step))
    }
}

pub(super) enum Step {
    Accepted(u64),
    BadCode,
    ReusedCode,
}

fn advance_totp(
    input: &[u8],
    authenticator: Authenticator<'_>,
    attempt: &Attempt,
) -> Result<(Outcome, Option<Vec<u8>>)> {
    match authenticator.step(&attempt.code, attempt.now_ms)? {
        Step::BadCode => Ok((Outcome::BadCode, None)),
        Step::ReusedCode => Ok((Outcome::ReusedCode, None)),
        Step::Accepted(step) => {
            let old_step = authenticator.last_step.ok_or_else(invalid)?;
            Ok((
                Outcome::Accepted,
                Some(replace_token(input, old_step, &step.to_string())?),
            ))
        }
    }
}

fn next(
    input: Option<&[u8]>,
    factor: Factor,
    attempt: &Attempt,
) -> Result<(Outcome, Option<Vec<u8>>)> {
    let Some(input) = input else {
        return Ok((Outcome::Changed, None));
    };
    let account: Account<'_> = serde_json::from_slice(input).map_err(|_| invalid())?;
    let Some(totp) = account.totp.filter(|active| {
        active.secret == attempt.secret && active.enabled_at == attempt.enabled_at
    }) else {
        return Ok((Outcome::Changed, None));
    };
    if account.account_id != attempt.account_id || account.epoch != attempt.epoch {
        return Ok((Outcome::Changed, None));
    }
    match factor {
        Factor::Totp => advance_totp(input, totp, attempt),
        Factor::Recovery => {
            let updated = recovery::advance(input, &attempt.code, attempt.now_ms)?;
            let outcome = if updated.is_some() {
                Outcome::Accepted
            } else {
                Outcome::BadCode
            };
            Ok((outcome, updated))
        }
    }
}

/// An accepted response means the currently selected factor was used and durably recorded.
pub fn consume(path: &Path, wait: Duration, factor: Factor, attempt: &Attempt) -> Result<Outcome> {
    consume_if(path, wait, factor, attempt, || true)
}

pub(super) fn consume_if(
    path: &Path,
    wait: Duration,
    factor: Factor,
    attempt: &Attempt,
    guard: impl FnOnce() -> bool,
) -> Result<Outcome> {
    let mut outcome = Outcome::Changed;
    transact(path, Operation::Edit, wait, |account| {
        let (observed, updated) = next(account, factor, attempt)?;
        if updated.is_some() && !guard() {
            return Ok(None);
        }
        outcome = observed;
        Ok(updated)
    })?;
    Ok(outcome)
}
