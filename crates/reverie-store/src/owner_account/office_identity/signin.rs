//! Account selection for the installed human sign-in workflows.
use super::{Account, account_path, read_people, read_person};
use crate::{
    error::{Result, StoreFault, need},
    owner_account::{
        Revision,
        factor::{Authenticator, Identity},
        fields, invalid, read_account,
    },
};
use serde::Deserialize;
use serde_json::value::{RawValue, to_raw_value};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub struct Candidate {
    pub scope: String,
    pub path: PathBuf,
    pub revision: Revision,
    pub must_change: bool,
    pub authenticator: Option<Identity>,
    pub(super) username: String,
    session: Box<RawValue>,
}

#[derive(Deserialize)]
struct FactorSnapshot<'a> {
    #[serde(borrow)]
    totp: Option<Authenticator<'a>>,
}

impl Candidate {
    /// The existing session service expects this exact, narrow account projection.
    pub fn session(&self) -> &RawValue {
        &self.session
    }

    pub fn unchanged(&self, current: &Self) -> bool {
        self.scope == current.scope && self.session.get() == current.session.get()
    }
}

pub(super) fn candidate(root: &Path, scope: String) -> Result<Option<Candidate>> {
    need(
        scope == "owner" || super::roster::scope_valid(&scope),
        StoreFault::InvalidPath,
    )?;
    let path = account_path(root, &scope);
    let account = read_account(&path)?;
    let Some(bytes) = account.existing() else {
        return Ok(None);
    };
    let parsed: Account = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let factor: FactorSnapshot<'_> = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    need(
        parsed.version == 1
            && (1..=32).contains(&parsed.username.len())
            && parsed
                .account_id
                .as_deref()
                .is_none_or(|id| Uuid::parse_str(id).is_ok()),
        StoreFault::StoreBound,
    )?;
    let mut session = fields::read_fields(bytes)?;
    session.retain(|field, _| {
        matches!(
            field.as_str(),
            "version"
                | "username"
                | "epoch"
                | "passwordChangedAt"
                | "password"
                | "accountId"
                | "mustChange"
        )
    });
    // Fields edited by the factor and retry stores must not change the generation.
    session.sort_keys();
    Ok(Some(Candidate {
        scope,
        path,
        revision: Revision {
            account_id: parsed.account_id,
            epoch: parsed.epoch,
        },
        username: parsed.username,
        must_change: parsed.must_change,
        authenticator: factor.totp.map(Identity::observe),
        session: to_raw_value(&session).map_err(|_| invalid())?,
    }))
}

/// Recheck roster membership immediately before issuing a browser credential.
pub fn current(root: &Path, scope: String) -> Result<Option<Candidate>> {
    if scope != "owner" && read_person(root, &scope)?.is_none() {
        return Ok(None);
    }
    candidate(root, scope)
}

/// Reserve the usernames of all installed human accounts, including disabled people.
pub fn username_available(root: &Path, scope: &str, username: &str) -> Result<bool> {
    let primary = candidate(root, "owner".to_owned())?;
    if scope != "owner" && primary.is_some_and(|account| account.username == username) {
        return Ok(false);
    }
    for person in read_people(root)? {
        if person.id != scope
            && candidate(root, person.id)?.is_some_and(|account| account.username == username)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Unknown names still verify against the primary credential and share its retry budget.
pub fn select(root: &Path, username: &str) -> Result<Option<Candidate>> {
    let primary = candidate(root, "owner".to_owned())?;
    if primary
        .as_ref()
        .is_some_and(|account| account.username == username)
    {
        return Ok(primary);
    }
    let mut selected = None;
    for person in read_people(root)?
        .into_iter()
        .filter(|person| !person.disabled)
    {
        if let Some(account) =
            candidate(root, person.id)?.filter(|account| account.username == username)
        {
            need(selected.is_none(), StoreFault::Changed)?;
            selected = Some(account);
        }
    }
    Ok(selected.or(primary))
}
