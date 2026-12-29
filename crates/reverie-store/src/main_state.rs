//! One transaction for the Office's whole-file snapshots.
mod publication;
mod records;
pub mod tab_layout;
pub mod usage;

pub use publication::{MainStatePublication, SaveDecision, SaveRetry, SaveWake};
pub use records::{
    DetachedRetirement, SavedBootOffer, SavedCodexThreadRepair, SavedDeletion, SavedPaneRestore,
    SessionFragments, SessionRetirement, StaleSession, StaleSessionSweep,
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
    let wire = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let Value::Object(mut state) = js_json::parse_unique(wire, 128).map_err(|_| invalid())? else {
        return Err(invalid());
    };
    let launches = match state.remove_named(STATE_KEY) {
        None => Some(LaunchHistory::default()),
        Some(history) => {
            let mut text = String::new();
            js_json::stringify(&history, &mut text);
            LaunchHistory::from_json(Some(&text)).ok()
        }
    };
    match state.remove_named("sessions") {
        Some(Value::Object(sessions)) => Ok(SavedState { sessions, launches }),
        _ => Err(invalid()),
    }
}

/// A regular save retains the previous disk snapshot. An acknowledged
/// change commits only the main document and preserves earlier recovery data.
pub enum SaveKind {
    Regular,
    Acknowledged,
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
    let invalid = || StoreError::Refused(StoreFault::InvalidPath);
    let root = path.parent().ok_or_else(invalid)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(invalid)?;
    // The installed writer already supports larger snapshots. Bound the
    // additional read by the bytes the caller has already brought to the write.
    let bound = MAX_BYTES
        .max(bytes.len())
        .max(expected.map_or(0, <[u8]>::len));
    let lock = format!("{name}.lock");
    let main = document(name, &lock, ".state-", bound);
    main.transact(
        Directory::open_owner_writable(root)?,
        Duration::ZERO,
        |directory, guard, attempted| {
            let before = main.load(directory)?;
            need(before.existing() == expected, StoreFault::Changed)?;
            if let SaveKind::Regular = kind
                && let Some(previous) = before.existing()
            {
                save_backup(directory, guard, &main, previous);
            }
            main.publish_checked(directory, guard, &before, bytes, attempted, || {
                need(current(), StoreFault::Changed)
            })
            .map(|_| ())
        },
    )
}

fn save_backup(directory: &Directory, guard: &File, main: &Document<'_>, previous: &[u8]) {
    let name = format!("{}.bak", main.name);
    let document = document(&name, main.lock, ".state-backup-", main.bound);
    // Backup is best effort. Its independent outcome never grants or fences
    // the main write, whose revision and lock are checked again below.
    let mut attempted = false;
    let _ = document
        .load(directory)
        .and_then(|before| document.replace(directory, guard, &before, previous, &mut attempted));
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
