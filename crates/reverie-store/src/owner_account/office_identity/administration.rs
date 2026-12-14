//! Provision and reset invited accounts using the installed credential and roster files.
use super::{account_path, roster, signin};
use crate::error::{Result, StoreFault, finalized, need};
use crate::owner_account::{
    Operation, Policy, Revision, credential_changes, fields, invalid, password, setup, status,
    transact,
};
use crate::private_fs::{Directory, random_uuid};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use std::{path::Path, time::Duration};
use zeroize::Zeroizing;

const ONE_TIME_TTL_MS: u64 = 30 * 60 * 1_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invite {
    username: Box<RawValue>,
    pub profile: roster::Invitation,
}

impl Invite {
    pub fn new(username: Box<RawValue>, profile: roster::Invitation) -> Self {
        Self { username, profile }
    }
}

pub enum Invitation {
    Created {
        id: String,
        username: String,
        person: roster::PublicPerson,
        one_time_password: String,
    },
    UsernameTaken,
    InvalidUsername,
    PolicyRequired,
    Roster(roster::Receipt),
}

pub fn invite(
    root: &Path,
    wait: Duration,
    input: Invite,
    now: u64,
    authorized: impl FnOnce() -> bool,
) -> Result<Invitation> {
    let Some(username) = setup::username(Some(&input.username)) else {
        return Ok(Invitation::InvalidUsername);
    };
    let id = random_uuid()?;
    let Some(person) = input.profile.public(&id, &username) else {
        return Ok(Invitation::Roster(roster::Receipt::Invalid));
    };
    let secret = OneTime::new(now)?;
    let prepared = secret.account_bytes(&username)?;
    let mut refusal = None;
    let result = roster::write(
        root,
        wait,
        roster::Change::Invite {
            scope: id.clone(),
            input: input.profile,
        },
        |scopes| {
            if status::primary(root, Policy::Off)?.policy != Policy::Enforce {
                refusal = Some(Invitation::PolicyRequired);
                return Ok(false);
            }
            if username_taken(root, scopes, &username)? {
                refusal = Some(Invitation::UsernameTaken);
                return Ok(false);
            }
            if !authorized() {
                return Ok(false);
            }
            provision(root, &id, wait, prepared)?;
            Ok(true)
        },
    )?;
    match result {
        roster::Receipt::Saved => Ok(Invitation::Created {
            id,
            username,
            person,
            one_time_password: secret.token.to_string(),
        }),
        receipt => Ok(refusal.unwrap_or(Invitation::Roster(receipt))),
    }
}

fn username_taken(root: &Path, scopes: &[&str], username: &str) -> Result<bool> {
    for scope in std::iter::once("owner").chain(scopes.iter().copied()) {
        if signin::candidate(root, scope.to_owned())?
            .is_some_and(|person| person.username == username)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn provision(root: &Path, scope: &str, wait: Duration, account: Vec<u8>) -> Result<()> {
    let root_dir = Directory::open_owner_writable(root)?;
    let people_path = finalized(
        root_dir.prepare_named_child("people", true),
        root_dir.sync(),
    );
    let people_path = finalized(people_path, root_dir.close())?;
    let people = Directory::open_owner_writable(&people_path)?;
    let prepared = (|| {
        people.prepare_named_child(scope, false)?;
        people.sync()?;
        let account_path = account_path(root, scope);
        let claimed = transact(&account_path, Operation::Claim, wait, |_| Ok(Some(account)))?;
        need(claimed, StoreFault::Changed)?;
        people.check()
    })();
    finalized(prepared, people.close())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountGeneration {
    account_id: Option<String>,
    epoch: u64,
}

pub enum Reset {
    Changed,
    Missing,
    Updated { one_time_password: String },
}

pub fn reset(
    root: &Path,
    wait: Duration,
    scope: &str,
    now: u64,
    authorized: impl FnOnce() -> bool,
) -> Result<Reset> {
    if !roster::contains(root, scope)? {
        return Ok(Reset::Missing);
    }
    let Some(account) = signin::candidate(root, scope.to_owned())? else {
        return Ok(Reset::Missing);
    };
    let secret = OneTime::new(now)?;
    let changed = transact(&account.path, Operation::Edit, wait, |bytes| {
        let Some(bytes) = bytes else {
            return Ok(None);
        };
        let generation: AccountGeneration = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let observed = Revision {
            account_id: generation.account_id,
            epoch: generation.epoch,
        };
        if observed != account.revision || !authorized() {
            return Ok(None);
        }
        let mut fields = fields::read_fields(bytes)?;
        fields::set(&mut fields, "password", &secret.hash)?;
        fields::set(&mut fields, "mustChange", &true)?;
        fields::set(&mut fields, "oneTimeExpiresAt", &secret.expires_at)?;
        fields::set(&mut fields, "passwordChangedAt", &now)?;
        fields::set(&mut fields, "throttles", &json!({}))?;
        fields::set(
            &mut fields,
            "epoch",
            &generation.epoch.checked_add(1).ok_or_else(invalid)?,
        )?;
        fields::encode(&fields).map(Some)
    })?;
    if changed {
        Ok(Reset::Updated {
            one_time_password: secret.token.to_string(),
        })
    } else {
        Ok(Reset::Changed)
    }
}

pub fn revoke_access(root: &Path, wait: Duration, scope: &str) -> Result<bool> {
    need(roster::scope_valid(scope), StoreFault::InvalidPath)?;
    let Some(account) = signin::candidate(root, scope.to_owned())? else {
        return Ok(false);
    };
    credential_changes::sign_out_everywhere(&account.path, wait, &account.revision)
}

struct OneTime {
    token: Zeroizing<String>,
    hash: serde_json::Value,
    now: u64,
    expires_at: u64,
}

impl OneTime {
    fn new(now: u64) -> Result<Self> {
        let mut bytes = Zeroizing::new([0_u8; 16]);
        getrandom::getrandom(bytes.as_mut()).map_err(|_| invalid())?;
        let token = Zeroizing::new(BASE64_URL_SAFE_NO_PAD.encode(bytes.as_ref()));
        let hash = password::derive_installed(token.as_bytes(), password::OWNER_COST)
            .ok_or_else(invalid)?;
        let expires_at = now.checked_add(ONE_TIME_TTL_MS).ok_or_else(invalid)?;
        Ok(Self {
            token,
            hash,
            now,
            expires_at,
        })
    }

    fn account_bytes(&self, username: &str) -> Result<Vec<u8>> {
        let account_id = random_uuid()?;
        serde_json::to_vec(&json!({
            "version":1, "accountId":account_id, "username":username, "password":self.hash,
            "mustChange":true, "oneTimeExpiresAt":self.expires_at, "passwordChangedAt":self.now,
            "recovery":[], "devices":[], "services":[], "keepers":[], "throttles":{}, "epoch":1,
            "policy":Policy::Enforce,
        }))
        .map_err(|_| invalid())
    }
}
