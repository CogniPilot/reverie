//! Read and publish owner-controlled CLI overrides through the shared file boundary.
//!
//! The registry and its entry schema are still the console's TypeScript. Until they move, the
//! console publishes which custom ids of `clis.json` passed its schema in `cli-modes.json`,
//! bound to the digest of the exact `clis.json` it judged. A reader takes that verdict only while
//! the digest still matches the file, so a custom id is never guessed valid or invalid.
use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_document::{Document, Edit},
    private_fs::{Directory, Stamp, owned_stamp, private_stamp, random_name},
};
use reverie_contracts::js_json::{self, Object, Value};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::File, io::ErrorKind, path::Path, time::Duration};

const MAX_REGISTRY: usize = 1024 * 1024;
const MAX_PUBLISHED: usize = 64 * 1024;
/// More custom entries than a hand-kept registry holds.
const MAX_CUSTOM: usize = 256;
const WAIT: Duration = Duration::from_secs(2);

const REGISTRY: Document<'static> = Document {
    name: "clis.json",
    lock: "clis.json.lock",
    temporary: ".clis-",
    bound: MAX_REGISTRY,
    stamp: owner_only_stamp,
};

const PUBLISHED: Document<'static> = Document {
    name: "cli-modes.json",
    lock: "cli-modes.json.lock",
    temporary: ".cli-modes-",
    bound: MAX_PUBLISHED,
    stamp: private_stamp,
};

pub(crate) fn overrides(root: &Path) -> Result<Option<Object>> {
    let snapshot = REGISTRY.read_from(Directory::open_owner_writable(root)?)?;
    let Some(bytes) = snapshot.existing() else {
        return Ok(None);
    };
    entries(bytes).map(Some)
}

fn entries(bytes: &[u8]) -> Result<Object> {
    let invalid = || StoreError::Refused(StoreFault::Changed);
    let wire = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let Value::Object(mut registry) = js_json::parse_unique(wire, 128).map_err(|_| invalid())?
    else {
        return Err(invalid());
    };
    match registry.remove_named("clis") {
        Some(Value::Object(entries)) => Ok(entries),
        _ => Err(invalid()),
    }
}

fn owner_only_stamp(file: &File) -> Result<Stamp> {
    let stamp = owned_stamp(file)?;
    need(stamp.owner_only_file(), StoreFault::PrivateFile)?;
    Ok(stamp)
}

/// The console's view of the original owner-controlled registry document.
pub enum ConsoleOverrides {
    Missing,
    Ready(Vec<u8>),
    Malformed { quarantined: Option<String> },
}

/// Read the same bounded, private bytes that the registry writer may replace.
/// A normal load may quarantine a malformed file. Inspection and editing leave it in place.
pub fn read_console_overrides(root: &Path, quarantine: bool) -> Result<ConsoleOverrides> {
    let directory = match Directory::open_owner_writable(root) {
        Ok(dir) => dir,
        Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
            return Ok(ConsoleOverrides::Missing);
        }
        Err(error) => return Err(error),
    };
    let snapshot = REGISTRY.read_from(directory)?;
    let Some(stamp) = snapshot.stamp() else {
        return Ok(ConsoleOverrides::Missing);
    };
    if entries(&snapshot.bytes).is_ok() {
        return Ok(ConsoleOverrides::Ready(snapshot.bytes));
    }
    let quarantined = quarantine
        .then(|| quarantine_overrides(root, stamp))
        .transpose()?;
    Ok(ConsoleOverrides::Malformed { quarantined })
}

fn quarantine_overrides(root: &Path, before: &Stamp) -> Result<String> {
    let name = random_name("clis.json.invalid-")?;
    REGISTRY.transact(
        Directory::open_owner_writable(root)?,
        Duration::ZERO,
        |dir, lock, attempted| {
            dir.check()?;
            dir.check_lock_named(lock, REGISTRY.lock)?;
            need(
                dir.stamp(REGISTRY.name)?.as_ref() == Some(before),
                StoreFault::Changed,
            )?;
            *attempted = true;
            dir.publish_named(REGISTRY.name, &name, true)?;
            dir.sync()?;
            need(
                dir.stamp(&name)?
                    .is_some_and(|saved| saved.same_inode(before)),
                StoreFault::Changed,
            )?;
            Ok(name)
        },
    )
}

/// Commit the console's validated edit only while the exact original bytes are present.
/// A missing original is distinct from an existing empty file.
pub fn replace_overrides(root: &Path, expected: Option<&[u8]>, bytes: Vec<u8>) -> Result<bool> {
    need(bytes.len() <= MAX_REGISTRY, StoreFault::StoreBound)?;
    entries(&bytes)?;
    REGISTRY.update_from(Directory::open_owner_writable(root)?, WAIT, |current| {
        Ok(if current.existing() == expected {
            Edit::Replace(bytes, true)
        } else {
            Edit::Keep(false)
        })
    })
}

/// What the console's registry made of one exact `clis.json`.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Published {
    version: u8,
    /// SHA-256 of the judged file's bytes, or none when there was no file.
    registry: Option<String>,
    /// The ids outside the shipped catalogue that passed the console's entry schema.
    custom: Vec<String>,
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The console's `cliId`: `^[a-z][a-z0-9-]{0,23}$`.
fn cli_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && value.len() <= 24
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

impl Published {
    fn valid(&self) -> bool {
        self.version == 1
            && self.registry.as_deref().is_none_or(digest)
            && self.custom.len() <= MAX_CUSTOM
            && self.custom.iter().all(|id| cli_id(id))
    }
}

fn verdict_bytes(registry: Option<&[u8]>, custom: &[String]) -> Result<Vec<u8>> {
    let published = Published {
        version: 1,
        registry: registry.map(registry_digest),
        custom: custom.to_vec(),
    };
    need(published.valid(), StoreFault::StoreBound)?;
    if let Some(raw) = registry {
        let registered = entries(raw)?;
        need(
            custom
                .iter()
                .all(|id| matches!(registered.get(id), Some(Value::Object(_)))),
            StoreFault::Changed,
        )?;
    } else {
        need(custom.is_empty(), StoreFault::Changed)?;
    }
    serde_json::to_vec(&published).map_err(|_| StoreError::Refused(StoreFault::StoreBound))
}

/// Record the console's schema verdict for the exact private registry it inspected.
pub fn publish_modes(root: &Path, expected: Option<&[u8]>, custom: &[String]) -> Result<()> {
    PUBLISHED.transact(
        Directory::open_owner_writable(root)?,
        WAIT,
        |dir, lock, attempted| {
            let registry = REGISTRY.load(dir)?;
            need(registry.existing() == expected, StoreFault::Changed)?;
            let bytes = verdict_bytes(registry.existing(), custom)?;
            let current = PUBLISHED.load(dir)?;
            if current.existing() == Some(bytes.as_slice()) {
                return Ok(());
            }
            PUBLISHED
                .publish_checked(dir, lock, &current, &bytes, attempted, || {
                    need(
                        dir.stamp(REGISTRY.name)?.as_ref() == registry.stamp(),
                        StoreFault::Changed,
                    )
                })
                .map(|_| ())
        },
    )
}

fn registry_digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// The custom ids the console accepted, while the same private registry is still current.
pub(crate) fn qualified(root: &Path) -> Option<Vec<String>> {
    let judged = PUBLISHED
        .read_from(Directory::open_owner_writable(root).ok()?)
        .ok()?;
    let published: Published = serde_json::from_slice(judged.existing()?).ok()?;
    if !published.valid() {
        return None;
    }
    let current = REGISTRY
        .read_from(Directory::open_owner_writable(root).ok()?)
        .ok()?;
    let now = current.existing().map(registry_digest);
    (now == published.registry).then_some(published.custom)
}
