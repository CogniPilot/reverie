//! First owner claim using the installed lock, account and policy marker.
pub(super) mod password_policy;
use password_policy::check_password;
pub use password_policy::{PasswordProblem, PolicyRequest};

use super::{
    Operation, Revision, invalid, is_unclaimed, office_identity::account_path, password, transact,
};
use crate::{error::Result, private_fs::random_uuid};
use reverie_contracts::js_json::{self, Value};
use reverie_core::chat_message::trim;
use serde::{Deserialize, Serialize};
use serde_json::{self, json, value::RawValue};
use std::{path::Path, time::Duration};
use zeroize::Zeroizing;

#[derive(Deserialize)]
pub struct Input {
    username: Option<Box<RawValue>>,
    password: Option<Box<RawValue>>,
    confirmation: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    pub input: Input,
    pub now_ms: u64,
}

#[derive(Serialize)]
#[serde(
    rename_all = "snake_case",
    tag = "outcome",
    rename_all_fields = "camelCase"
)]
pub enum Receipt {
    Claimed { account_id: String },
    AlreadyClaimed,
    InvalidUsername,
    PasswordMismatch,
    Weak { reason: PasswordProblem },
}

pub fn primary_is_unclaimed(root: &Path) -> Result<bool> {
    is_unclaimed(&account_path(root, "owner"))
}

pub(super) fn units(raw: Option<&RawValue>) -> Option<Vec<u16>> {
    let Value::String(value) = js_json::parse(raw?.get(), 1).ok()? else {
        return None;
    };
    Some(value)
}

pub(super) fn username(raw: Option<&RawValue>) -> Option<String> {
    let value = units(raw)?;
    let name = String::from_utf16(trim(&value)).ok()?.to_lowercase();
    let valid = (2..=32).contains(&name.len())
        && name.as_bytes()[0].is_ascii_alphanumeric()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    valid.then_some(name)
}

pub fn revision(account_id: String) -> Revision {
    Revision {
        account_id: Some(account_id),
        epoch: 1,
    }
}

pub fn claim(path: &Path, wait: Duration, request: &Request) -> Result<Receipt> {
    claim_if(path, wait, request, || true)
}

fn claim_if(
    path: &Path,
    wait: Duration,
    request: &Request,
    guard: impl FnOnce() -> bool,
) -> Result<Receipt> {
    if !is_unclaimed(path)? {
        return Ok(Receipt::AlreadyClaimed);
    }
    let Some(name) = username(request.input.username.as_deref()) else {
        return Ok(Receipt::InvalidUsername);
    };
    let Some(password) = units(request.input.password.as_deref()).map(Zeroizing::new) else {
        return Ok(Receipt::PasswordMismatch);
    };
    let repeated = units(request.input.confirmation.as_deref()).map(Zeroizing::new);
    if repeated
        .as_deref()
        .is_none_or(|repeated| repeated != &*password)
    {
        return Ok(Receipt::PasswordMismatch);
    }
    if let Some(reason) = check_password(&password, &name) {
        return Ok(Receipt::Weak { reason });
    }
    let text = Zeroizing::new(String::from_utf16_lossy(&password));
    let hash =
        password::derive_installed(text.as_bytes(), password::OWNER_COST).ok_or_else(invalid)?;
    let account_id = random_uuid()?;
    let record = json!({
        "version":1, "accountId":account_id, "username":name, "password":hash,
        "passwordChangedAt":request.now_ms, "epoch":1, "mustChange":false, "policy":"enforce",
        "recovery":[], "devices":[], "services":[], "throttles":{}, "keepers":[], "admins":[],
    });
    let bytes = serde_json::to_vec(&record).map_err(|_| invalid())?;
    if transact(path, Operation::Claim, wait, |_| {
        Ok(guard().then_some(bytes))
    })? {
        Ok(Receipt::Claimed { account_id })
    } else {
        Ok(Receipt::AlreadyClaimed)
    }
}

pub fn claim_primary(
    root: &Path,
    wait: Duration,
    request: &Request,
    guard: impl FnOnce() -> bool,
) -> Result<Receipt> {
    claim_if(&account_path(root, "owner"), wait, request, guard)
}
