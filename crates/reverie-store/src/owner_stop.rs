//! Durable input holds for owner stops with an unsettled outcome.

use crate::error::{Result, StoreError, StoreFault, finalized, need};
use crate::private_document::{Document, Edit};
use crate::private_fs::{self, Directory};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerStop {
    fence: String,
    not_after: i64,
}

impl OwnerStop {
    pub fn new(fence: String, not_after: f64) -> Option<Self> {
        Some(Self {
            fence: valid_fence(&fence).then_some(fence)?,
            not_after: deadline(not_after)?,
        })
    }

    pub fn fence(&self) -> &str {
        &self.fence
    }

    pub fn not_after(&self) -> i64 {
        self.not_after
    }
}

fn deadline(value: f64) -> Option<i64> {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    (value.fract() == 0.0 && value.abs() <= MAX_SAFE_INTEGER).then_some(value as i64)
}

pub fn valid_fence(fence: &str) -> bool {
    fence.len() == 32
        && fence
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn valid_session(session: &str) -> bool {
    (1..=128).contains(&session.len())
        && session
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn decode(bytes: &[u8]) -> Option<OwnerStop> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct StoredStop {
        fence: String,
        not_after: f64,
    }
    let stop: StoredStop = serde_json::from_slice(bytes).ok()?;
    OwnerStop::new(stop.fence, stop.not_after)
}

fn document(leaf: &str) -> Document<'_> {
    Document {
        name: leaf,
        lock: ".owner-stops.lock",
        temporary: ".owner-stop-",
        bound: 4096,
        stamp: private_fs::private_stamp,
    }
}

#[derive(Debug)]
pub struct OwnerStopJournal {
    path: PathBuf,
    // Keep input held if an unlink happened but its directory sync was unconfirmed.
    uncertain_removals: HashMap<String, String>,
}

impl OwnerStopJournal {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            uncertain_removals: HashMap::new(),
        }
    }

    fn open(&self) -> Result<Option<Directory>> {
        match Directory::open(&self.path) {
            Ok(dir) => Ok(Some(dir)),
            Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn prepare_directory(&self) -> Result<Directory> {
        let parent = self
            .path
            .parent()
            .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
        let leaf = self
            .path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
        let parent = Directory::open_owner_writable(parent)?;
        let prepared = parent.prepare_named_child(leaf, true).and_then(|path| {
            parent.sync()?;
            Ok(path)
        });
        Directory::open(&finalized(prepared, parent.close())?)
    }

    /// Missing records admit input. A custody or inspection failure holds it.
    pub fn pending(&self, session: &str) -> bool {
        self.uncertain_removals.contains_key(session)
            || self.inspect_pending(session).unwrap_or(true)
    }

    /// Read one exact fence before asking the broker to settle it. Corrupt or
    /// inaccessible records must not be treated as a completed stop.
    pub fn settlement_current(&self, session: &str, fence: &str) -> Result<bool> {
        need(
            valid_session(session) && valid_fence(fence),
            StoreFault::InvalidPath,
        )?;
        let uncertain = self
            .uncertain_removals
            .get(session)
            .is_some_and(|original| original == fence);
        let Some(dir) = self.open()? else {
            return Ok(uncertain);
        };
        let snapshot = document(&format!("{session}.json")).read_from(dir)?;
        match snapshot.existing() {
            None => Ok(uncertain),
            Some(bytes) => decode(bytes)
                .map(|stop| stop.fence() == fence)
                .ok_or(StoreError::Refused(StoreFault::Changed)),
        }
    }

    fn inspect_pending(&self, session: &str) -> Result<bool> {
        need(valid_session(session), StoreFault::InvalidPath)?;
        let Some(dir) = self.open()? else {
            return Ok(false);
        };
        let pending = dir.stamp(&format!("{session}.json")).and_then(|stamp| {
            if stamp.is_some() {
                Ok(true)
            } else {
                dir.check().map(|()| false)
            }
        });
        finalized(pending, dir.close())
    }

    /// A present unreadable record has no valid fence and stays held.
    pub fn records(&self) -> Result<BTreeMap<String, Option<OwnerStop>>> {
        let mut records: BTreeMap<_, _> = self
            .uncertain_removals
            .keys()
            .map(|session| (session.clone(), None))
            .collect();
        if let Some(dir) = self.open()? {
            let read = read_records(&dir, &mut records).and_then(|()| dir.check());
            finalized(read, dir.close())?;
        }
        Ok(records)
    }

    /// Publish before requesting the stop. A different or ambiguous hold survives.
    pub fn record(&self, session: &str, stop: &OwnerStop) -> Result<()> {
        need(
            valid_session(session) && valid_fence(stop.fence()),
            StoreFault::InvalidPath,
        )?;
        need(
            !self.uncertain_removals.contains_key(session),
            StoreFault::Changed,
        )?;
        let dir = self.prepare_directory()?;
        document(&format!("{session}.json")).update_from(dir, Duration::ZERO, |before| match before
            .existing()
        {
            None => {
                let bytes = serde_json::to_vec(stop)
                    .map_err(|_| StoreError::Refused(StoreFault::Changed))?;
                Ok(Edit::Replace(bytes, ()))
            }
            Some(bytes) if decode(bytes).as_ref() == Some(stop) => Ok(Edit::Confirm(())),
            Some(_) => Err(StoreError::Refused(StoreFault::Changed)),
        })
    }

    /// Called only after the effect owner has confirmed that this stop settled.
    pub fn clear(&mut self, session: &str, fence: &str) -> Result<bool> {
        if !valid_session(session) || !valid_fence(fence) {
            return Ok(false);
        }
        let Some(dir) = self.open()? else {
            return Ok(false);
        };
        let unconfirmed = self
            .uncertain_removals
            .get(session)
            .is_some_and(|value| value == fence);
        let result =
            document(&format!("{session}.json")).update_from(dir, Duration::ZERO, |before| {
                match before.existing() {
                    Some(bytes) if decode(bytes).is_some_and(|record| record.fence() == fence) => {
                        Ok(Edit::Remove(true))
                    }
                    None if unconfirmed => Ok(Edit::Confirm(true)),
                    _ => Ok(Edit::Keep(false)),
                }
            });
        if matches!(&result, Ok(true)) {
            self.uncertain_removals.remove(session);
        } else if result.as_ref().is_err_and(|error| error.is_uncertain()) {
            self.uncertain_removals
                .insert(session.to_owned(), fence.to_owned());
        }
        result
    }
}

fn read_records(dir: &Directory, records: &mut BTreeMap<String, Option<OwnerStop>>) -> Result<()> {
    for leaf in dir.names()? {
        let Some((leaf, session)) = session_leaf(&leaf) else {
            continue;
        };
        match document(leaf).load(dir) {
            Ok(snapshot) => {
                if let Some(bytes) = snapshot.existing() {
                    records.insert(session.to_owned(), decode(bytes));
                }
            }
            Err(_) => {
                records.insert(session.to_owned(), None);
            }
        }
    }
    Ok(())
}

fn session_leaf(leaf: &[u8]) -> Option<(&str, &str)> {
    let leaf = std::str::from_utf8(leaf).ok()?;
    let session = leaf.strip_suffix(".json")?;
    valid_session(session).then_some((leaf, session))
}
