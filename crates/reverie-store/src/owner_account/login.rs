//! Decide owner password sign-in against the installed account.
use super::{
    Operation, Revision,
    factor::Authenticator,
    fields::{encode, read_fields, set},
    invalid, read_account, retry, transact,
};
use crate::error::Result;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    time::{Duration, Instant},
};
use subtle::ConstantTimeEq;

pub mod credential_changes;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeviceLookup {
    expected: Revision,
    cookie: String,
    now_ms: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    expected: Revision,
    username: String,
    cookie: Option<String>,
    bucket: String,
    now_ms: u64,
}

impl DeviceLookup {
    pub fn new(expected: Revision, cookie: String, now_ms: u64) -> Self {
        Self {
            expected,
            cookie,
            now_ms,
        }
    }
}

impl Request {
    pub fn new(
        expected: Revision,
        username: String,
        cookie: Option<String>,
        bucket: String,
        now_ms: u64,
    ) -> Self {
        Self {
            expected,
            username,
            cookie,
            bucket,
            now_ms,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account<'a> {
    account_id: Option<String>,
    epoch: u64,
    username: String,
    must_change: bool,
    password_changed_at: u64,
    one_time_expires_at: Option<u64>,
    #[serde(borrow)]
    password: &'a RawValue,
    #[serde(borrow)]
    totp: Option<Authenticator<'a>>,
    #[serde(borrow)]
    throttles: Option<&'a RawValue>,
    #[serde(default, borrow)]
    devices: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Device {
    pub(super) id: String,
    hash: String,
    pub(super) expires_at: u64,
}

impl Account<'_> {
    fn matches(&self, expected: &Revision) -> bool {
        self.account_id == expected.account_id && self.epoch == expected.epoch
    }

    fn same_credential(&self, previous: &Self) -> bool {
        self.account_id == previous.account_id
            && self.epoch == previous.epoch
            && self.username == previous.username
            && self.password_changed_at == previous.password_changed_at
            && self.password.get() == previous.password.get()
            && self.must_change == previous.must_change
            && self.one_time_expires_at == previous.one_time_expires_at
            && match (&self.totp, &previous.totp) {
                (None, None) => true,
                (Some(current), Some(previous)) => {
                    current.secret == previous.secret && current.enabled_at == previous.enabled_at
                }
                _ => false,
            }
    }

    fn device(&self, cookie: &str, now: u64) -> Result<Option<DeviceMatch>> {
        let Some((id, remainder)) = cookie.split_once('.') else {
            return Ok(None);
        };
        let secret = remainder.split('.').next().unwrap_or_default();
        let hash = format!("{:x}", Sha256::digest(secret.as_bytes()));
        for (index, raw) in self.devices.iter().enumerate() {
            let entry: Device = serde_json::from_str(raw.get()).map_err(|_| invalid())?;
            if entry.id == id {
                let valid = entry.expires_at > now
                    && bool::from(entry.hash.as_bytes().ct_eq(hash.as_bytes()));
                return Ok(valid.then_some(DeviceMatch {
                    id: entry.id,
                    index,
                }));
            }
        }
        Ok(None)
    }
}

struct DeviceMatch {
    id: String,
    index: usize,
}

#[derive(Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Receipt {
    Deferred {
        retry_after_seconds: u64,
        locked: bool,
    },
    Changed,
    Invalid,
    Expired,
    SecondFactor,
    Verified {
        restricted: bool,
        remembered: bool,
    },
}

fn parse(input: &[u8]) -> Result<Account<'_>> {
    serde_json::from_slice(input).map_err(|_| invalid())
}

pub fn lookup_device(path: &Path, request: &DeviceLookup) -> Result<Option<String>> {
    let snapshot = read_account(path)?;
    let Some(input) = snapshot.existing() else {
        return Ok(None);
    };
    let account = parse(input)?;
    if !account.matches(&request.expected) {
        return Ok(None);
    }
    Ok(account
        .device(&request.cookie, request.now_ms)?
        .map(|device| device.id))
}

fn touch_device(input: &[u8], account: &Account<'_>, index: usize, now: u64) -> Result<Vec<u8>> {
    let mut fields = read_fields(input)?;
    let mut devices = account.devices.clone();
    let mut selected = read_fields(devices.get(index).ok_or_else(invalid)?.get().as_bytes())?;
    set(&mut selected, "lastSeenAt", &now)?;
    let changed = serde_json::value::to_raw_value(&selected).map_err(|_| invalid())?;
    devices[index] = &changed;
    set(&mut fields, "devices", &devices)?;
    encode(&fields)
}

fn decide(
    input: &[u8],
    account: &Account<'_>,
    request: &Request,
    now: u64,
) -> Result<(Receipt, Option<Vec<u8>>)> {
    if account.must_change
        && account
            .one_time_expires_at
            .is_some_and(|until| until != 0 && now > until)
    {
        return Ok((Receipt::Expired, None));
    }
    let device = if let Some(expected) = request.bucket.strip_prefix("dev:") {
        let Some(device) = account
            .device(request.cookie.as_deref().unwrap_or_default(), now)?
            .filter(|device| device.id == expected)
        else {
            return Ok((Receipt::Changed, None));
        };
        Some(device)
    } else {
        None
    };
    if account.totp.is_some() && device.is_none() {
        return Ok((Receipt::SecondFactor, None));
    }
    let updated = device
        .as_ref()
        .map(|device| touch_device(input, account, device.index, now))
        .transpose()?;
    Ok((
        Receipt::Verified {
            restricted: account.must_change,
            remembered: device.is_some(),
        },
        updated,
    ))
}

fn finish(
    path: &Path,
    wait: Duration,
    previous: &Account<'_>,
    request: &Request,
    started: Instant,
) -> Result<Receipt> {
    let mut receipt = Receipt::Changed;
    transact(path, Operation::Edit, wait, |input| {
        let Some(input) = input else {
            return Ok(None);
        };
        let current = parse(input)?;
        if !current.same_credential(previous) {
            return Ok(None);
        }
        let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let (result, updated) = decide(
            input,
            &current,
            request,
            request.now_ms.saturating_add(elapsed),
        )?;
        receipt = result;
        Ok(updated)
    })?;
    Ok(receipt)
}

/// Use the installed password record for every candidate username, then recheck the account
/// and remembered device before approving a second-factor challenge or finished password step.
pub fn authenticate(
    path: &Path,
    wait: Duration,
    request: &Request,
    verify: impl FnOnce(&RawValue) -> bool,
) -> Result<Receipt> {
    if request.bucket.len() > 512
        || !(request.bucket.starts_with("src:") || request.bucket.starts_with("dev:"))
    {
        return Err(invalid());
    }
    let started = Instant::now();
    let snapshot = read_account(path)?;
    let Some(input) = snapshot.existing() else {
        return Ok(Receipt::Changed);
    };
    let account = parse(input)?;
    if !account.matches(&request.expected) {
        return Ok(Receipt::Changed);
    }
    if let Some((retry_after_seconds, locked)) =
        retry::delay(account.throttles, &request.bucket, request.now_ms)?
    {
        return Ok(Receipt::Deferred {
            retry_after_seconds,
            locked,
        });
    }
    let name = bool::from(
        account
            .username
            .as_bytes()
            .ct_eq(request.username.as_bytes()),
    );
    let password = verify(account.password);
    if !(name & password) {
        return Ok(Receipt::Invalid);
    }
    finish(path, wait, &account, request, started)
}
