//! The installed Office's private provider-hook credential.
use crate::error::{Result, StoreError, StoreFault};
use crate::private_document::{Document, Edit};
use crate::private_fs::{Directory, private_stamp};
use std::path::Path;
use std::time::Duration;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const FILE: Document<'static> = Document {
    name: "hook-secret",
    lock: ".hook-secret.lock",
    temporary: "hook-secret",
    bound: 4096,
    stamp: private_stamp,
};
const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);

pub struct HookSecret(Zeroizing<String>);

impl HookSecret {
    /// Read the installed credential without creating or repairing instance data.
    pub fn read(root: &Path) -> Result<Option<Self>> {
        let snapshot = FILE.read_from(Directory::open_owner_writable(root)?)?;
        snapshot.existing().map(Self::decode).transpose()
    }

    /// Keep the existing file name and create a private secret on first use.
    pub fn load_or_create(root: &Path) -> Result<Self> {
        let dir = Directory::open_owner_writable(root)?;
        FILE.update_from(dir, Duration::from_millis(250), |snapshot| {
            let existing = snapshot.existing().unwrap_or_default();
            let trimmed = std::str::from_utf8(existing).map_err(|_| INVALID)?.trim();
            if !trimmed.is_empty() {
                return Self::decode(existing).map(Edit::Keep);
            }
            let mut random = Zeroizing::new([0_u8; 32]);
            getrandom::getrandom(random.as_mut()).map_err(|_| INVALID)?;
            let low = u128::from_be_bytes(random[..16].try_into().expect("fixed half"));
            let high = u128::from_be_bytes(random[16..].try_into().expect("fixed half"));
            let secret = Zeroizing::new(format!("{low:032x}{high:032x}"));
            Ok(Edit::Replace(secret.as_bytes().to_vec(), Self(secret)))
        })
    }

    /// Decode bytes whose file custody has already been verified by the caller.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let text = std::str::from_utf8(bytes).map_err(|_| INVALID)?.trim();
        if text.is_empty()
            || text.len() > FILE.bound
            || !text.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(INVALID);
        }
        Ok(Self(Zeroizing::new(text.to_owned())))
    }

    pub fn value(&self) -> &str {
        &self.0
    }

    pub fn matches(&self, presented: &[u8]) -> bool {
        bool::from(self.0.as_bytes().ct_eq(presented))
    }
}
