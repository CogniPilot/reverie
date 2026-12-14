//! Remember and revoke devices in the installed account transaction.
use super::{
    Operation, Revision,
    factor::{Authenticator, Identity},
    fields::{encode, read_fields, set},
    invalid,
    login::Device,
    transact,
};
use crate::{
    error::{Result, StoreError},
    private_fs::random_uuid,
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use sha2::{Digest, Sha256};
use std::{path::Path, time::Duration};
use zeroize::Zeroizing;

pub const MAX_AGE_SECONDS: u64 = 30 * 24 * 60 * 60;
const DEVICE_LIMIT: usize = 50;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    expected: Revision,
    now_ms: u64,
    action: Action,
}

#[derive(Deserialize)]
#[serde(try_from = "Box<RawValue>")]
pub enum Action {
    Remember {
        active: Identity,
        label: Box<RawValue>,
    },
    Revoke {
        id: String,
    },
}

impl TryFrom<Box<RawValue>> for Action {
    type Error = StoreError;

    fn try_from(value: Box<RawValue>) -> Result<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Kind {
            Remember,
            Revoke,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            kind: Kind,
            active: Option<Identity>,
            label: Option<Box<RawValue>>,
            id: Option<String>,
        }
        // Read the wire object directly so the label can keep JavaScript UTF-16
        // code units, including a surrogate at the end of a truncated label.
        let wire: Wire = serde_json::from_str(value.get()).map_err(|_| invalid())?;
        match (wire.kind, wire.active, wire.label, wire.id) {
            (Kind::Remember, Some(active), Some(label), None) => {
                Ok(Self::Remember { active, label })
            }
            (Kind::Revoke, None, None, Some(id)) => Ok(Self::Revoke { id }),
            _ => Err(invalid()),
        }
    }
}

impl Request {
    pub fn new(expected: Revision, now_ms: u64, action: Action) -> Self {
        Self {
            expected,
            now_ms,
            action,
        }
    }
}

#[derive(Serialize)]
#[serde(
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    tag = "outcome"
)]
pub enum Receipt {
    Remembered {
        cookie: String,
        max_age_seconds: u64,
    },
    Revoked,
    Absent,
    Full,
    Changed,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    account_id: Option<String>,
    epoch: u64,
    #[serde(borrow)]
    totp: Option<Authenticator<'a>>,
    #[serde(default, borrow)]
    devices: Vec<&'a RawValue>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedDevice<'a> {
    id: String,
    hash: String,
    label: &'a RawValue,
    created_at: u64,
    last_seen_at: u64,
    expires_at: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    id: String,
    label: Box<RawValue>,
    created_at: u64,
    last_seen_at: u64,
    expires_at: u64,
}

pub(super) fn list(input: &[u8], now: u64) -> Result<Vec<DeviceView>> {
    #[derive(Deserialize)]
    struct Account {
        #[serde(default)]
        devices: Vec<DeviceView>,
    }
    let mut account: Account = serde_json::from_slice(input).map_err(|_| invalid())?;
    account.devices.retain(|device| device.expires_at > now);
    for device in &account.devices {
        validate_label(&device.label)?;
    }
    Ok(account.devices)
}

fn validate_label(label: &RawValue) -> Result<()> {
    use reverie_contracts::js_json::{self, Value};
    let Value::String(label_units) = js_json::parse(label.get(), 1).map_err(|_| invalid())? else {
        return Err(invalid());
    };
    if !(1..=80).contains(&label_units.len()) {
        return Err(invalid());
    }
    Ok(())
}

fn saved(label: &RawValue, now: u64) -> Result<(String, Box<RawValue>)> {
    validate_label(label)?;
    let id = random_uuid()?;
    let mut bytes = Zeroizing::new([0; 32]);
    getrandom::getrandom(bytes.as_mut()).map_err(|_| invalid())?;
    let secret = Zeroizing::new(BASE64_URL_SAFE_NO_PAD.encode(bytes.as_ref()));
    let cookie = format!("{id}.{}", secret.as_str());
    let device = SavedDevice {
        id,
        hash: format!("{:x}", Sha256::digest(secret.as_bytes())),
        label,
        created_at: now,
        last_seen_at: now,
        expires_at: now.saturating_add(MAX_AGE_SECONDS * 1_000),
    };
    Ok((cookie, to_raw_value(&device).map_err(|_| invalid())?))
}

fn retain<'a>(
    current: &[&'a RawValue],
    keep: impl Fn(Device) -> bool,
) -> Result<Vec<&'a RawValue>> {
    current
        .iter()
        .copied()
        .filter_map(|raw| match serde_json::from_str::<Device>(raw.get()) {
            Ok(device) => keep(device).then_some(Ok(raw)),
            Err(_) => Some(Err(invalid())),
        })
        .collect()
}

fn update(input: &[u8], devices: &[&RawValue]) -> Result<Option<Vec<u8>>> {
    let mut fields = read_fields(input)?;
    set(&mut fields, "devices", &devices)?;
    Ok(Some(encode(&fields)?))
}

fn remember(
    input: &[u8],
    account: Snapshot<'_>,
    active: &Identity,
    label: &RawValue,
    now: u64,
) -> Result<(Receipt, Option<Vec<u8>>)> {
    if !account
        .totp
        .as_ref()
        .is_some_and(|current| active.matches(current))
    {
        return Ok((Receipt::Changed, None));
    }
    let mut devices = retain(&account.devices, |device| device.expires_at > now)?;
    if devices.len() >= DEVICE_LIMIT {
        return Ok((Receipt::Full, None));
    }
    let (cookie, device) = saved(label, now)?;
    devices.push(&device);
    Ok((
        Receipt::Remembered {
            cookie,
            max_age_seconds: MAX_AGE_SECONDS,
        },
        update(input, &devices)?,
    ))
}

fn edit(input: &[u8], request: &Request) -> Result<(Receipt, Option<Vec<u8>>)> {
    let account: Snapshot<'_> = serde_json::from_slice(input).map_err(|_| invalid())?;
    if account.account_id != request.expected.account_id || account.epoch != request.expected.epoch
    {
        return Ok((Receipt::Changed, None));
    }
    match &request.action {
        Action::Remember { active, label } => {
            remember(input, account, active, label, request.now_ms)
        }
        Action::Revoke { id } => {
            let devices = retain(&account.devices, |device| device.id != *id)?;
            if devices.len() == account.devices.len() {
                return Ok((Receipt::Absent, None));
            }
            Ok((Receipt::Revoked, update(input, &devices)?))
        }
    }
}

/// Apply one operation under the account flock, preserving unknown device and account fields.
pub fn dispatch(path: &Path, wait: Duration, request: &Request) -> Result<Receipt> {
    dispatch_if(path, wait, request, || true)
}

pub fn dispatch_if(
    path: &Path,
    wait: Duration,
    request: &Request,
    authorized: impl FnOnce() -> bool,
) -> Result<Receipt> {
    let mut receipt = Receipt::Changed;
    transact(path, Operation::Edit, wait, |input| {
        let Some(input) = input else {
            return Ok(None);
        };
        let (decision, updated) = edit(input, request)?;
        if updated.is_some() && !authorized() {
            return Ok(None);
        }
        receipt = decision;
        Ok(updated)
    })?;
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_authenticator_and_account_revision_do_not_issue_a_device() {
        let account = br#"{"epoch":9,"totp":{"secret":"current","enabledAt":7},"devices":[]}"#;
        for (epoch, secret, enabled_at) in
            [(8, "current", 7), (9, "previous", 7), (9, "current", 6)]
        {
            let request: Request = serde_json::from_str(
                &serde_json::json!({
                    "expected": { "epoch": epoch },
                    "nowMs": 10,
                    "action": {
                        "kind": "remember", "label": "Test laptop",
                        "active": { "secret": secret, "enabledAt": enabled_at }
                    }
                })
                .to_string(),
            )
            .unwrap();
            let (receipt, update) = edit(account, &request).unwrap();
            assert!(matches!(receipt, Receipt::Changed));
            assert!(update.is_none());
        }
    }

    #[test]
    fn private_wire_keeps_the_label_code_units_and_unknown_fields() {
        let request: Request = serde_json::from_str(
            r#"{"expected":{"epoch":9},"nowMs":10,"action":{
                "kind":"remember","active":{"secret":"current","enabledAt":7},"label":"Laptop\udfff"
            }}"#,
        )
        .unwrap();
        let account = br#"{"epoch":9,"totp":{"secret":"current","enabledAt":7},"devices":[],"future":"\ud800"}"#;
        let (receipt, updated) = edit(account, &request).unwrap();
        assert!(matches!(receipt, Receipt::Remembered { .. }));
        let updated = String::from_utf8(updated.unwrap()).unwrap();
        assert!(updated.contains(r#""label":"Laptop\udfff""#));
        assert!(updated.contains(r#""future":"\ud800""#));
    }
}
