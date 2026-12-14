//! Change the password, factor replay step and browser epoch in one account commit.
use super::{Account, parse};
use crate::{
    error::Result,
    owner_account::{
        Operation, Revision,
        factor::Step,
        fields::{Fields, encode, read_fields, set},
        invalid, manage_factor, password, read_account, retry, setup, transact,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Input {
    current: Option<Box<RawValue>>,
    next: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "supplied")]
    username: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "supplied")]
    code: Option<Box<RawValue>>,
}

fn supplied<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> std::result::Result<Option<Box<RawValue>>, D::Error> {
    Box::<RawValue>::deserialize(de).map(Some)
}

impl Input {
    pub fn requested_username(&self) -> Option<String> {
        setup::username(self.username.as_deref())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    pub expected: Revision,
    pub input: Input,
    pub now_ms: u64,
    pub restricted: bool,
    pub device_cookie: Option<String>,
    pub bucket: String,
}

#[derive(Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Receipt {
    Updated { epoch: u64, kept_device: bool },
    Changed,
    WrongPassword,
    InvalidUsername,
    SamePassword,
    Weak { reason: setup::PasswordProblem },
    NeedsFactor,
    BadCode,
    ReusedCode,
}

pub(in crate::owner_account) fn prefix(
    raw: Option<&RawValue>,
    maximum: usize,
) -> Zeroizing<Vec<u16>> {
    let mut value = Zeroizing::new(setup::units(raw).unwrap_or_default());
    // Clear the discarded portion before shortening the zeroized buffer.
    use zeroize::Zeroize as _;
    if let Some(tail) = value.get_mut(maximum..) {
        tail.zeroize();
        value.truncate(maximum);
    }
    value
}

fn factor(
    account: &Account<'_>,
    request: &Request,
    now: u64,
) -> Result<std::result::Result<Option<u64>, Receipt>> {
    let Some(active) = &account.totp else {
        return Ok(Ok(None));
    };
    if request.restricted && account.must_change {
        return Ok(Ok(None));
    }
    let code = prefix(request.input.code.as_deref(), 16);
    if code.is_empty() {
        return Ok(Err(Receipt::NeedsFactor));
    }
    let code = Zeroizing::new(String::from_utf16_lossy(&code));
    Ok(match active.step(code.trim(), now)? {
        Step::Accepted(step) => Ok(Some(step)),
        Step::BadCode => Err(Receipt::BadCode),
        Step::ReusedCode => Err(Receipt::ReusedCode),
    })
}

struct Replacement {
    name: String,
    hash: Value,
    verified_at: u64,
}

fn prepare(
    account: &Account<'_>,
    request: &Request,
    started: Instant,
) -> Result<std::result::Result<Replacement, Receipt>> {
    let current = prefix(request.input.current.as_deref(), 1024);
    let current_text = Zeroizing::new(String::from_utf16_lossy(&current));
    if !password::verify_installed(current_text.as_bytes(), account.password) {
        return Ok(Err(Receipt::WrongPassword));
    }
    let name = if request.input.username.is_some() {
        let Some(name) = request.input.requested_username() else {
            return Ok(Err(Receipt::InvalidUsername));
        };
        name
    } else {
        account.username.clone()
    };
    let next = prefix(request.input.next.as_deref(), 2048);
    if *next == *current {
        return Ok(Err(Receipt::SamePassword));
    }
    if let Some(reason) = setup::password_policy::check_password(&next, &name) {
        return Ok(Err(Receipt::Weak { reason }));
    }
    let verified_at = elapsed(request.now_ms, started);
    if let Err(refusal) = factor(account, request, verified_at)? {
        return Ok(Err(refusal));
    }
    let text = Zeroizing::new(String::from_utf16_lossy(&next));
    let hash =
        password::derive_installed(text.as_bytes(), password::OWNER_COST).ok_or_else(invalid)?;
    Ok(Ok(Replacement {
        name,
        hash,
        verified_at,
    }))
}

pub(in crate::owner_account) fn elapsed(now: u64, started: Instant) -> u64 {
    now.saturating_add(u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX))
}

fn next_epoch(fields: &mut Fields, epoch: u64) -> Result<u64> {
    let next = epoch
        .checked_add(1)
        .filter(|&value| value <= 9_007_199_254_740_991)
        .ok_or_else(invalid)?;
    set(fields, "epoch", &next)?;
    Ok(next)
}

fn commit(
    input: &[u8],
    account: &Account<'_>,
    request: &Request,
    replacement: &Replacement,
    now: u64,
) -> Result<(Receipt, Option<Vec<u8>>)> {
    let step = match factor(account, request, replacement.verified_at)? {
        Ok(step) => step,
        Err(refusal) => return Ok((refusal, None)),
    };
    let mut fields = read_fields(input)?;
    let epoch = next_epoch(&mut fields, account.epoch)?;
    let device = account.device(request.device_cookie.as_deref().unwrap_or_default(), now)?;
    let retained: Vec<_> = device
        .as_ref()
        .and_then(|device| account.devices.get(device.index))
        .into_iter()
        .copied()
        .collect();
    set(&mut fields, "username", &replacement.name)?;
    set(&mut fields, "password", &replacement.hash)?;
    set(&mut fields, "mustChange", &false)?;
    set(&mut fields, "passwordChangedAt", &now)?;
    set(&mut fields, "devices", &retained)?;
    fields.shift_remove("oneTimeExpiresAt");
    if let Some(step) = step {
        manage_factor::set_step(&mut fields, step)?;
    }
    retry::clear_bucket(&mut fields, &request.bucket)?;
    Ok((
        Receipt::Updated {
            epoch,
            kept_device: device.is_some(),
        },
        Some(encode(&fields)?),
    ))
}

pub fn change_password(path: &Path, wait: Duration, request: &Request) -> Result<Receipt> {
    change_password_if(path, wait, request, || true)
}

/// Recheck a local browser's session immediately before the account commit.
pub fn change_password_if(
    path: &Path,
    wait: Duration,
    request: &Request,
    authorized: impl FnOnce() -> bool,
) -> Result<Receipt> {
    if request.bucket.len() != 20
        || !request
            .bucket
            .strip_prefix("ses:")
            .is_some_and(|key| key.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(invalid());
    }
    let started = Instant::now();
    let file = read_account(path)?;
    let Some(bytes) = file.existing() else {
        return Ok(Receipt::Changed);
    };
    let before = parse(bytes)?;
    if !before.matches(&request.expected) {
        return Ok(Receipt::Changed);
    }
    let replacement = match prepare(&before, request, started)? {
        Ok(replacement) => replacement,
        Err(refusal) => return Ok(refusal),
    };
    let mut receipt = Receipt::Changed;
    transact(path, Operation::Edit, wait, |input| {
        let Some(bytes) = input else {
            return Ok(None);
        };
        let current = parse(bytes)?;
        if !current.same_credential(&before) || !authorized() {
            return Ok(None);
        }
        let (result, output) = commit(
            bytes,
            &current,
            request,
            &replacement,
            elapsed(request.now_ms, started),
        )?;
        receipt = result;
        Ok(output)
    })?;
    Ok(receipt)
}

pub fn sign_out_everywhere(path: &Path, wait: Duration, expected: &Revision) -> Result<bool> {
    sign_out_everywhere_if(path, wait, expected, || true)
}

pub fn sign_out_everywhere_if(
    path: &Path,
    wait: Duration,
    expected: &Revision,
    authorized: impl FnOnce() -> bool,
) -> Result<bool> {
    transact(path, Operation::Edit, wait, |input| {
        let Some(bytes) = input else {
            return Ok(None);
        };
        let account = parse(bytes)?;
        if !account.matches(expected) || !authorized() {
            return Ok(None);
        }
        let mut fields = read_fields(bytes)?;
        next_epoch(&mut fields, account.epoch)?;
        set(&mut fields, "devices", &[] as &[&RawValue; 0])?;
        Ok(Some(encode(&fields)?))
    })
}
