//! Publish the existing owner account and policy marker under the installed lock.
use crate::error::{Result, StoreError, StoreFault, need};
use crate::private_document::{Document, Snapshot};
use crate::private_fs::{Directory, owned_stamp};
use serde::{Deserialize, Serialize};
use std::{fs::File, io, path::Path, time::Duration};

pub mod audit;
pub mod challenge;
pub mod devices;
pub mod factor;
mod fields;
pub mod login;
pub use login::credential_changes;
pub mod manage_factor;
pub mod office_identity;
pub mod password;
mod recovery;
pub mod retry;
mod service;
pub mod setup;
pub mod status;
mod totp;
pub use service::{ServicePrincipal, verify_service};

pub const MAX_ACCOUNT_BYTES: usize = 1024 * 1024;
const MARKER: &str = "owner-auth.policy";

/// Generation of an installed account. Legacy accounts can predate account IDs.
#[derive(Clone, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Revision {
    account_id: Option<String>,
    epoch: u64,
}

impl Revision {
    pub fn with_epoch(&self, epoch: u64) -> Self {
        Self {
            account_id: self.account_id.clone(),
            epoch,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    Off,
    Log,
    Enforce,
}

impl Policy {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "log" => Some(Self::Log),
            "enforce" => Some(Self::Enforce),
            _ => None,
        }
    }

    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Off => b"off\n",
            Self::Log => b"log\n",
            Self::Enforce => b"enforce\n",
        }
    }
}

fn observed_policy(root: &Path) -> Result<Option<Policy>> {
    let file = Files::new("owner-auth.json", "owner-auth.json.lock");
    let marker = file
        .marker
        .read_from(Directory::open_owner_writable(root)?)?;
    Ok(marker.existing().map(|bytes| {
        std::str::from_utf8(bytes)
            .ok()
            .and_then(|text| Policy::parse(text.trim()))
            .unwrap_or(Policy::Enforce)
    }))
}

pub enum Operation {
    Edit,
    Claim,
    RepairMarker(Policy),
}

#[derive(Deserialize)]
struct AccountPolicy {
    policy: Policy,
}

fn invalid() -> StoreError {
    StoreError::io(io::ErrorKind::InvalidData.into())
}

fn policy(bytes: &[u8]) -> Result<Policy> {
    let account: AccountPolicy = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    Ok(account.policy)
}

struct Files<'a> {
    account: Document<'a>,
    marker: Document<'a>,
}

impl<'a> Files<'a> {
    fn new(name: &'a str, lock: &'a str) -> Self {
        Self {
            account: Document {
                name,
                lock,
                temporary: ".owner-account-",
                bound: MAX_ACCOUNT_BYTES,
                stamp: owned_stamp,
            },
            marker: Document {
                name: MARKER,
                lock,
                temporary: ".owner-policy-",
                bound: 64,
                stamp: owned_stamp,
            },
        }
    }

    fn marker(
        &self,
        dir: &Directory,
        lock: &File,
        policy: Policy,
        attempted: &mut bool,
    ) -> Result<()> {
        let current = self.marker.load(dir)?;
        if current.existing() == Some(policy.bytes()) {
            return Ok(());
        }
        self.marker
            .replace(dir, lock, &current, policy.bytes(), attempted)
    }

    fn commit(
        &self,
        dir: &Directory,
        lock: &File,
        current: &Snapshot,
        next: &[u8],
        claim: bool,
        attempted: &mut bool,
    ) -> Result<()> {
        let policy = policy(next)?;
        if claim {
            need(policy == Policy::Enforce, StoreFault::Changed)?;
            // Close first setup before publishing the first account. Failure between
            // these writes never reopens browser setup.
            self.marker(dir, lock, policy, attempted)?;
        }
        self.account.replace(dir, lock, current, next, attempted)?;
        if !claim {
            self.marker(dir, lock, policy, attempted)?;
        }
        Ok(())
    }

    fn run(
        &self,
        dir: &Directory,
        lock: &File,
        operation: Operation,
        attempted: &mut bool,
        revise: impl FnOnce(Option<&[u8]>) -> Result<Option<Vec<u8>>>,
    ) -> Result<bool> {
        let claim = matches!(operation, Operation::Claim);
        if claim && (dir.stamp(MARKER)?.is_some() || dir.stamp(self.account.name)?.is_some()) {
            return Ok(false);
        }
        let current = self.account.load(dir)?;
        if let Operation::RepairMarker(expected) = operation {
            if current.existing().map(policy).transpose()? != Some(expected) {
                return Ok(false);
            }
            self.marker(dir, lock, expected, attempted)?;
            return Ok(true);
        }
        let Some(next) = revise(current.existing())? else {
            return Ok(false);
        };
        self.commit(dir, lock, &current, &next, claim, attempted)?;
        Ok(true)
    }
}

/// Evaluate the caller's edit while holding the same flock inode used by existing writers.
/// An unanswered edit publishes nothing. Credentials and account bytes never appear in errors.
pub fn transact(
    path: &Path,
    operation: Operation,
    wait: Duration,
    revise: impl FnOnce(Option<&[u8]>) -> Result<Option<Vec<u8>>>,
) -> Result<bool> {
    let (name, root) = account_location(path)?;
    let dir = Directory::open_owner_writable(root)?;
    let lock_name = format!("{name}.lock");
    let files = Files::new(name, &lock_name);
    files.account.transact(dir, wait, |dir, lock, attempted| {
        files.run(dir, lock, operation, attempted, revise)
    })
}

fn account_location(path: &Path) -> Result<(&str, &Path)> {
    need(path.is_absolute(), StoreFault::InvalidPath)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid)?;
    need(name != MARKER, StoreFault::InvalidPath)?;
    Ok((name, path.parent().ok_or_else(invalid)?))
}

pub fn is_unclaimed(path: &Path) -> Result<bool> {
    let (name, root) = account_location(path)?;
    let dir = Directory::open_owner_writable(root)?;
    let result = (|| Ok(dir.stamp(MARKER)?.is_none() && dir.stamp(name)?.is_none()))();
    let result = crate::error::finalized(result, dir.check());
    crate::error::finalized(result, dir.close())
}

fn read_account(path: &Path) -> Result<Snapshot> {
    let (name, root) = account_location(path)?;
    let lock = format!("{name}.lock");
    Files::new(name, &lock)
        .account
        .read_from(Directory::open_owner_writable(root)?)
}
