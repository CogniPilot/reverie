//! One transaction for the Office's whole-file snapshots.
mod fields;
mod publication;
mod records;
pub mod tab_layout;
pub mod usage;

pub use fields::{
    ApplicationFields, ApplicationKey, FieldCheckpoint, FieldEdit, FieldGroup, FieldRollback,
};
#[cfg(test)]
pub(crate) use publication::CheckedBase;
pub use publication::{
    DiskLaunch, LaunchWrite, MainStateImport, MainStatePublication, MainStateTransfer,
    PublicationKind, SaveDecision, SaveRetry, SaveWake, StateOrigin, StoppedRevision, Submission,
};
#[cfg(test)]
use publication::{InitialFile, StateStartup};
pub use records::{
    DetachedRetirement, SavedBootOffer, SavedCodexThreadRepair, SavedDeletion, SavedPaneRestore,
    SavedPin, SavedRebootRows, SessionFragments, SessionRetirement, StaleSession,
    StaleSessionSweep,
};

use crate::error::{Result, StoreError, StoreFault, need};
use crate::private_document::{Document, Edit};
use crate::private_fs::{Directory, Stamp, owned_stamp};
use reverie_contracts::{
    js_json::{self, Object, Value},
    provider_launch::{LaunchHistory, STATE_KEY},
};
use std::{fs::File, path::Path, time::Duration};

pub(crate) const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_DEPTH: usize = 128;

fn wire(value: &Value) -> String {
    let mut result = String::new();
    js_json::stringify(value, &mut result);
    result
}

pub(crate) fn read(root: &Path) -> Result<Option<Vec<u8>>> {
    let main = document("state.json", "state.json.lock", ".state-", MAX_BYTES);
    let snapshot = main.read_from(Directory::open_owner_writable(root)?)?;
    Ok(snapshot.existing().is_some().then_some(snapshot.bytes))
}

pub(crate) fn sessions(root: &Path) -> Result<Option<Object>> {
    Ok(saved_state(root)?.map(|state| state.sessions))
}

/// The saved sessions with the provider-launch history that fences them.
pub(crate) struct SavedState {
    pub(crate) sessions: Object,
    /// An unreadable history holds every session, as it does when one session is read.
    pub(crate) launches: Option<LaunchHistory>,
}

pub(crate) fn saved_state(root: &Path) -> Result<Option<SavedState>> {
    read(root)?.as_deref().map(decode_saved_state).transpose()
}

/// Confirm a matching saved row under the canonical writer lock, including the
/// directory sync that an acknowledged rename must have completed.
pub(crate) fn confirm_sessions(root: &Path, matches: impl FnOnce(&Object) -> bool) -> Result<bool> {
    confirm(root, |bytes| {
        Ok(matches(&decode_saved_state(bytes)?.sessions))
    })
}

/// Reconfirm an exact acknowledged revision after its write outcome was lost.
pub fn confirm_revision(root: &Path, expected: &[u8]) -> Result<bool> {
    confirm(root, |bytes| Ok(bytes == expected))
}

fn confirm(root: &Path, matches: impl FnOnce(&[u8]) -> Result<bool>) -> Result<bool> {
    let main = document("state.json", "state.json.lock", ".state-", MAX_BYTES);
    main.update_from(
        Directory::open_owner_writable(root)?,
        Duration::ZERO,
        |snapshot| {
            let Some(bytes) = snapshot.existing() else {
                return Ok(Edit::Keep(false));
            };
            Ok(if matches(bytes)? {
                Edit::Confirm(true)
            } else {
                Edit::Keep(false)
            })
        },
    )
}

fn decode_saved_state(bytes: &[u8]) -> Result<SavedState> {
    let invalid = || StoreError::Refused(StoreFault::Changed);
    let mut state = publication::decode(bytes).map_err(|_| invalid())?;
    let launches = launch_history(&mut state);
    match state.remove_named("sessions") {
        Some(Value::Object(sessions)) => Ok(SavedState { sessions, launches }),
        _ => Err(invalid()),
    }
}

fn launch_history(state: &mut Object) -> Option<LaunchHistory> {
    match state.remove_named(STATE_KEY) {
        None => Some(LaunchHistory::default()),
        Some(history) => LaunchHistory::from_json(Some(&wire(&history))).ok(),
    }
}

fn location(path: &Path) -> Result<(&Path, &str)> {
    let invalid = || StoreError::Refused(StoreFault::InvalidPath);
    let root = path.parent().ok_or_else(invalid)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid)?;
    Ok((root, name))
}

/// A regular save retains the previous disk snapshot. An acknowledged
/// change commits only the main document and preserves earlier recovery data.
pub enum SaveKind {
    Regular,
    Acknowledged,
    /// The fallback is the source of these records. Its exact revision must
    /// survive the first publication and cannot be rotated out by the damaged file.
    Recovered(std::sync::Arc<[u8]>),
}

/// The bytes are the originally observed disk revision, independent of the
/// newer in-memory document being serialized.
pub fn publish(
    path: &Path,
    expected: Option<&[u8]>,
    bytes: &[u8],
    kind: SaveKind,
    current: impl FnOnce() -> bool,
) -> Result<()> {
    let (root, name) = location(path)?;
    // The installed writer already supports larger snapshots. Bound the
    // additional read by the bytes the caller has already brought to the write.
    let bound = MAX_BYTES
        .max(bytes.len())
        .max(expected.map_or(0, <[u8]>::len))
        .max(match &kind {
            SaveKind::Recovered(backup) => backup.len(),
            _ => 0,
        });
    let lock = format!("{name}.lock");
    let main = document(name, &lock, ".state-", bound);
    main.transact(
        Directory::open_owner_writable(root)?,
        Duration::ZERO,
        |directory, guard, attempted| {
            let before = main.load(directory)?;
            need(before.existing() == expected, StoreFault::Changed)?;
            let recovery = prepare_backup(directory, guard, &main, before.existing(), &kind)?;
            main.publish_checked(directory, guard, &before, bytes, attempted, || {
                need(current(), StoreFault::Changed)?;
                // The caller can run arbitrary code before the final rename.
                // Recheck the verified backup alongside the primary file.
                if let Some((name, stamp)) = recovery {
                    need(directory.stamp(&name)? == Some(stamp), StoreFault::Changed)?;
                }
                Ok(())
            })
            .map(|_| ())
        },
    )
}

fn prepare_backup(
    directory: &Directory,
    guard: &File,
    main: &Document<'_>,
    previous: Option<&[u8]>,
    kind: &SaveKind,
) -> Result<Option<(String, Stamp)>> {
    let name = format!("{}.bak", main.name);
    let document = document(&name, main.lock, ".state-backup-", main.bound);
    if let SaveKind::Recovered(backup) = kind {
        let snapshot = document.load(directory)?;
        need(
            snapshot.existing() == Some(backup.as_ref()),
            StoreFault::Changed,
        )?;
        let stamp = snapshot
            .stamp()
            .cloned()
            .ok_or(StoreError::Refused(StoreFault::Changed))?;
        return Ok(Some((name, stamp)));
    }
    let (SaveKind::Regular, Some(previous)) = (kind, previous) else {
        return Ok(None);
    };
    // Rotation of an independently valid prior main document is best effort.
    let mut attempted = false;
    let _ = document
        .load(directory)
        .and_then(|before| document.replace(directory, guard, &before, previous, &mut attempted));
    Ok(None)
}

fn document<'a>(
    name: &'a str,
    lock: &'a str,
    temporary: &'static str,
    bound: usize,
) -> Document<'a> {
    Document {
        name,
        lock,
        temporary,
        bound,
        stamp: state_stamp,
    }
}

fn state_stamp(file: &File) -> Result<Stamp> {
    let stamp = owned_stamp(file)?;
    // Observed legacy snapshots can have owner-written 0644 files. All
    // temporary files and replacements use the native store's private mode.
    need(stamp.allows_owner_append(), StoreFault::PrivateFile)?;
    Ok(stamp)
}
