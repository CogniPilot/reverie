//! Preserve the selected target account and both owned descriptors for a plan
//! move. The live move actor supplies authorization before any private use.
mod identity;

use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    private_fs::{self, CloseRole, Directory},
};
use identity::CredentialStamp;
pub use identity::RootIdentity;
use reverie_contracts::{docker_worker_selection::digest, plan_move_status::AccountSelection};
use serde::Serialize;
use serde_json::{json, value::RawValue};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    sync::atomic::{AtomicBool, Ordering},
};
use zeroize::Zeroizing;

const MAX_CREDENTIAL_BYTES: u64 = 128 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Descriptor {
    id: String,
    provider: &'static str,
    selection_digest: String,
    auth_digest: String,
    canonical_snapshot_digest: String,
}

impl Descriptor {
    pub fn snapshot_digest(&self) -> &str {
        &self.canonical_snapshot_digest
    }
}

pub struct Snapshot {
    selection: AccountSelection,
    held: Option<Held>,
    revoked: AtomicBool,
}

struct Held {
    files: Files,
    data: Observed,
}

struct Files {
    root: Directory,
    auth: File,
}

impl Snapshot {
    pub fn capture(selection: AccountSelection) -> Result<Self> {
        check_path(&selection)?;
        let files = Files::open(&selection)?;
        let data = match Held::inspect(&files, &selection) {
            Ok(data) => data,
            Err(error) => return finalized(Err(error), files.close()),
        };
        let snapshot = Self {
            selection,
            held: Some(Held { files, data }),
            revoked: AtomicBool::new(false),
        };
        match snapshot.require() {
            Ok(()) => Ok(snapshot),
            Err(error) => {
                let mut snapshot = snapshot;
                finalized(Err(error), snapshot.close())
            }
        }
    }

    pub fn available(&self) -> bool {
        self.held.is_some() && !self.revoked.load(Ordering::Acquire)
    }

    pub fn revoke(&self) {
        self.revoked.store(true, Ordering::Release);
    }

    pub fn require(&self) -> Result<()> {
        self.checked().map(|_| ())
    }

    pub fn matches_selection(&self, selection: &AccountSelection) -> bool {
        self.selection.digest() == selection.digest()
    }

    pub fn root_identity(&self) -> Result<&RootIdentity> {
        Ok(&self.checked()?.data.root_stamp)
    }

    pub fn descriptor(&self) -> Result<&Descriptor> {
        Ok(&self.checked()?.data.descriptor)
    }

    pub fn reservation_account(&self) -> Result<(&AccountSelection, &str)> {
        Ok((&self.selection, self.descriptor()?.snapshot_digest()))
    }

    pub fn auth_text(&self) -> Result<&str> {
        std::str::from_utf8(&self.checked()?.data.bytes).map_err(|_| invalid())
    }

    pub fn close(&mut self) -> Result<()> {
        let held = self.held.take().ok_or_else(invalid)?;
        held.files.close()
    }

    fn checked(&self) -> Result<&Held> {
        let held = self
            .held
            .as_ref()
            .filter(|_| self.available())
            .ok_or_else(invalid)?;
        if let Err(error) = held.check(&self.selection) {
            self.revoke();
            return Err(error);
        }
        need(self.available(), StoreFault::Changed)?;
        Ok(held)
    }
}

fn invalid() -> StoreError {
    StoreError::Refused(StoreFault::PrivateFile)
}

fn check_path(selection: &AccountSelection) -> Result<()> {
    let named = fs::canonicalize(selection.config_dir()).map_err(StoreError::io)?;
    need(
        named.as_os_str() == selection.real_dir().as_os_str(),
        StoreFault::DirectoryRebound,
    )
}

impl Files {
    fn open(selection: &AccountSelection) -> Result<Self> {
        let root = Directory::open_plan_account(selection.real_dir())?;
        match root.read_file(selection.provider().credential_file()) {
            Ok(Some(auth)) => Ok(Self { root, auth }),
            Ok(None) => finalized(Err(invalid()), root.close()),
            Err(error) => finalized(Err(error), root.close()),
        }
    }

    fn close(self) -> Result<()> {
        let Self { root, auth } = self;
        let closed_auth = private_fs::close(auth, CloseRole::Data, root.path());
        finalized(closed_auth, root.close())
    }
}

impl Held {
    fn inspect(files: &Files, selection: &AccountSelection) -> Result<Observed> {
        let root_stamp = RootIdentity::read(&files.root.metadata()?)?;
        let auth_stamp = CredentialStamp::from_file(&files.auth)?;
        let bytes = read_credential(&files.auth, auth_stamp.size())?;
        need(
            CredentialStamp::from_file(&files.auth)? == auth_stamp,
            StoreFault::FileRebound,
        )?;
        let descriptor = descriptor(selection, &root_stamp, &auth_stamp, &bytes)?;
        Ok(Observed {
            root_stamp,
            auth_stamp,
            bytes,
            descriptor,
        })
    }

    fn check(&self, selection: &AccountSelection) -> Result<()> {
        check_path(selection)?;
        let named_root = fs::symlink_metadata(selection.real_dir()).map_err(StoreError::io)?;
        need(
            RootIdentity::read(&self.files.root.metadata()?)? == self.data.root_stamp
                && RootIdentity::read(&named_root)? == self.data.root_stamp,
            StoreFault::DirectoryRebound,
        )?;
        let named_auth = self
            .files
            .root
            .named_stat(selection.provider().credential_file())?;
        need(
            CredentialStamp::from_file(&self.files.auth)? == self.data.auth_stamp
                && named_auth.as_ref().map(CredentialStamp::from_stat).as_ref()
                    == Some(&self.data.auth_stamp),
            StoreFault::FileRebound,
        )
    }
}

struct Observed {
    root_stamp: RootIdentity,
    auth_stamp: CredentialStamp,
    bytes: Zeroizing<Vec<u8>>,
    descriptor: Descriptor,
}

fn read_credential(mut file: &File, size: u64) -> Result<Zeroizing<Vec<u8>>> {
    need(
        (2..=MAX_CREDENTIAL_BYTES).contains(&size),
        StoreFault::StoreBound,
    )?;
    let mut bytes = Zeroizing::new(vec![0; size as usize]);
    file.read_exact(&mut bytes).map_err(StoreError::io)?;
    let mut tail = Zeroizing::new([0]);
    need(
        file.read(&mut *tail).map_err(StoreError::io)? == 0,
        StoreFault::Changed,
    )?;
    let parsed = serde_json::from_slice::<&RawValue>(&bytes).map_err(|_| invalid())?;
    need(parsed.get().starts_with('{'), StoreFault::PrivateFile)?;
    Ok(bytes)
}

fn descriptor(
    selection: &AccountSelection,
    root: &RootIdentity,
    auth: &CredentialStamp,
    bytes: &[u8],
) -> Result<Descriptor> {
    let auth_digest = format!("{:x}", Sha256::digest(bytes));
    let binding = json!({
        "selectionDigest": selection.digest(),
        "authDigest": auth_digest,
        "root": root.stamp(),
        "auth": auth.stamp(),
    });
    let canonical_snapshot_digest = digest(&binding.to_string()).map_err(|_| invalid())?;
    Ok(Descriptor {
        id: selection.id().to_owned(),
        provider: selection.provider().as_str(),
        selection_digest: selection.digest().to_owned(),
        auth_digest,
        canonical_snapshot_digest,
    })
}

#[cfg(test)]
mod tests;
