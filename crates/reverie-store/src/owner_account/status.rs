//! Read an account's browser-visible status without copying credential records.
use super::{Policy, Revision, devices, invalid, observed_policy, read_account, recovery};
use crate::error::Result;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::path::Path;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account<'a> {
    account_id: Option<String>,
    epoch: u64,
    policy: Policy,
    #[serde(borrow)]
    totp: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    expected: Revision,
    now_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Details {
    pub two_factor: bool,
    pub recovery_codes_left: usize,
    pub devices: Vec<devices::DeviceView>,
}

fn details(input: &[u8], account: &Account<'_>, now: u64) -> Result<Details> {
    Ok(Details {
        two_factor: account.totp.is_some(),
        recovery_codes_left: recovery::remaining(input)?,
        devices: devices::list(input, now)?,
    })
}

/// Publish metadata only for a still-current account selected by the HTTP service.
pub fn read(path: &Path, request: &Request) -> Result<Option<Details>> {
    let file = read_account(path)?;
    let Some(bytes) = file.existing() else {
        return Ok(None);
    };
    let account: Account<'_> = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if account.account_id != request.expected.account_id || account.epoch != request.expected.epoch
    {
        return Ok(None);
    }
    details(bytes, &account, request.now_ms).map(Some)
}

pub(super) fn observed(input: &[u8], now: u64) -> Result<(Policy, Details)> {
    let account: Account<'_> = serde_json::from_slice(input).map_err(|_| invalid())?;
    Ok((account.policy, details(input, &account, now)?))
}

pub struct PublicStatus {
    pub configured: bool,
    pub unclaimed: bool,
    pub policy: Policy,
}

/// Public flags for an unauthenticated caller. The policy marker survives a missing account.
pub fn primary(root: &Path, pristine_policy: Policy) -> Result<PublicStatus> {
    let path = super::office_identity::account_path(root, "owner");
    let file = read_account(&path)?;
    let (configured, stored_policy) = match file.existing() {
        Some(bytes) => (true, Some(super::policy(bytes).unwrap_or(Policy::Enforce))),
        None => (false, observed_policy(root)?),
    };
    let policy =
        super::office_identity::primary_policy(root, stored_policy.unwrap_or(pristine_policy));
    Ok(PublicStatus {
        configured,
        unclaimed: stored_policy.is_none(),
        policy,
    })
}
