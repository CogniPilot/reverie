//! When the owner last signed each plan in on the Plans page.
//!
//! The Office that runs the sign-ins records the time a sign-in ended signed in. The console's
//! plan fallback reads it from here, so it needs no copy of the sign-in registry. A token refresh
//! or a credential the Office copied is never recorded: only the Plans page's own sign-in is.
use crate::{
    error::{Result, StoreError, StoreFault},
    private_document::{Document, Edit},
    private_fs::{Directory, private_stamp},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path, time::Duration};

/// More accounts than the catalogue and the account aliases hold together.
const MAX_ACCOUNTS: usize = 256;
const MAX_ID: usize = 128;
const WAIT: Duration = Duration::from_secs(2);

const RECORDED: Document<'static> = Document {
    name: "plan-sign-ins.json",
    lock: "plan-sign-ins.json.lock",
    temporary: ".plan-sign-ins-",
    bound: 64 * 1024,
    stamp: private_stamp,
};

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Recorded {
    version: u8,
    /// Milliseconds since the epoch, by account id.
    signed_in: BTreeMap<String, u64>,
}

impl Recorded {
    fn valid(&self) -> bool {
        self.version == 1
            && self.signed_in.len() <= MAX_ACCOUNTS
            && self.signed_in.keys().all(|id| account_id(id))
    }

    fn parse(bytes: Option<&[u8]>) -> Option<Self> {
        let Some(bytes) = bytes else {
            return Some(Self {
                version: 1,
                signed_in: BTreeMap::new(),
            });
        };
        serde_json::from_slice::<Self>(bytes)
            .ok()
            .filter(Self::valid)
    }

    /// Keep the newest sign-ins when a new account would pass the bound.
    fn make_room(&mut self) {
        while self.signed_in.len() >= MAX_ACCOUNTS {
            let oldest = self
                .signed_in
                .iter()
                .min_by_key(|(_, at)| **at)
                .map(|(id, _)| id.clone());
            match oldest {
                Some(id) => self.signed_in.remove(&id),
                None => return,
            };
        }
    }
}

fn account_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && !id.chars().any(char::is_control)
}

/// Record that the Plans page's sign-in of `account` ended signed in at `at`. An earlier time
/// never replaces a later one. A record the Office cannot read is replaced: it holds nothing but
/// times this Office wrote.
pub fn record(root: &Path, account: &str, at: u64) -> Result<()> {
    if !account_id(account) {
        return Err(StoreError::Refused(StoreFault::StoreBound));
    }
    RECORDED.update_from(Directory::open_owner_writable(root)?, WAIT, |current| {
        let mut recorded = Recorded::parse(current.existing()).unwrap_or_else(|| Recorded {
            version: 1,
            signed_in: BTreeMap::new(),
        });
        if recorded
            .signed_in
            .get(account)
            .is_some_and(|known| *known >= at)
        {
            return Ok(Edit::Keep(()));
        }
        if !recorded.signed_in.contains_key(account) {
            recorded.make_room();
        }
        recorded.signed_in.insert(account.to_owned(), at);
        let bytes = serde_json::to_vec(&recorded)
            .map_err(|_| StoreError::Refused(StoreFault::StoreBound))?;
        Ok(Edit::Replace(bytes, ()))
    })
}

/// When the Plans page last signed `account` in, if it ever did.
pub fn signed_in_at(root: &Path, account: &str) -> Result<Option<u64>> {
    let snapshot = RECORDED.read_from(Directory::open_owner_writable(root)?)?;
    let recorded =
        Recorded::parse(snapshot.existing()).ok_or(StoreError::Refused(StoreFault::PrivateFile))?;
    Ok(recorded.signed_in.get(account).copied())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worker_storage::instruction_temporary_name;
    use std::{
        fs::{self, DirBuilder},
        os::unix::fs::{DirBuilderExt, PermissionsExt},
        path::PathBuf,
    };

    struct Root(PathBuf);

    impl Root {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn root() -> Root {
        let root = std::env::temp_dir().join(instruction_temporary_name().unwrap());
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        Root(root)
    }

    #[test]
    fn the_newest_sign_in_of_each_account_is_kept_for_another_reader() {
        let root = root();
        assert_eq!(
            signed_in_at(root.path(), "anthropic-default").unwrap(),
            None
        );
        record(root.path(), "anthropic-default", 2_000).unwrap();
        record(root.path(), "openai-1", 3_000).unwrap();
        record(root.path(), "anthropic-default", 1_000).unwrap();
        assert_eq!(
            signed_in_at(root.path(), "anthropic-default").unwrap(),
            Some(2_000)
        );
        record(root.path(), "anthropic-default", 4_000).unwrap();
        assert_eq!(
            signed_in_at(root.path(), "anthropic-default").unwrap(),
            Some(4_000)
        );
        assert_eq!(signed_in_at(root.path(), "openai-1").unwrap(), Some(3_000));
        assert_eq!(signed_in_at(root.path(), "unknown").unwrap(), None);
        let mode = fs::metadata(root.path().join("plan-sign-ins.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn an_unreadable_record_is_reported_to_the_reader_and_replaced_by_the_next_sign_in() {
        let root = root();
        let file = root.path().join("plan-sign-ins.json");
        fs::write(&file, b"{\"version\":9}").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(signed_in_at(root.path(), "a").is_err());
        record(root.path(), "a", 5).unwrap();
        assert_eq!(signed_in_at(root.path(), "a").unwrap(), Some(5));
        assert!(record(root.path(), "", 5).is_err());
        assert!(record(root.path(), "a\nb", 5).is_err());
    }

    #[test]
    fn the_oldest_sign_in_makes_room_for_a_new_account() {
        let root = root();
        for index in 0..=MAX_ACCOUNTS {
            record(root.path(), &format!("account-{index}"), 10 + index as u64).unwrap();
        }
        assert_eq!(signed_in_at(root.path(), "account-0").unwrap(), None);
        assert_eq!(signed_in_at(root.path(), "account-1").unwrap(), Some(11));
        let last = format!("account-{MAX_ACCOUNTS}");
        assert_eq!(
            signed_in_at(root.path(), &last).unwrap(),
            Some(10 + MAX_ACCOUNTS as u64)
        );
    }
}
