//! Descriptor-anchored publication of the Office Board's existing JSON document.
mod cards;
mod notes;
mod seat;
use crate::{
    chat_database::office_rooms,
    error::{Result, StoreError, StoreFault, finalized, need},
    owner_account::office_identity::primary_board_company,
    private_document::{Document, Snapshot},
    private_fs::{self, Directory},
};
pub use cards::{Change, Writer, structured_decision_writes, write_change};
pub use notes::read_note;
use reverie_contracts::{
    board_issues,
    board_state::{Draft, State, entries::Collection},
    board_view,
};
pub use seat::agent_author;
use std::{
    ffi::OsStr,
    fmt,
    fs::{self, DirBuilder},
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::Duration,
};

// The Board previously read through Node's UTF-8 string boundary. Keep room
// for three UTF-8 bytes per code unit, including existing dense Board files.
const MAX_BYTES: usize = 3 * 0x1fff_ffe8;
const MAX_REVISION: u64 = (1 << 53) - 1;
const WAIT: Duration = Duration::from_millis(750);
const FILE: &str = "board.json";
const DOCUMENT: Document<'static> = Document {
    name: FILE,
    lock: ".board.json.lock",
    temporary: "board.json",
    bound: MAX_BYTES,
    stamp: private_fs::owned_stamp,
};

/// One observation from the current Board writer. The application supplies
/// authorization and audit before this revision can publish a checked draft.
pub struct Revision {
    requested_root: PathBuf,
    actual_root: PathBuf,
    root_identity: [u64; 2],
    previous: Snapshot,
    rev: u64,
}

/// The decoded view is separate from the exact original bytes retained for CAS.
pub struct Opened {
    pub revision: Revision,
    pub view: Option<String>,
}

fn read_state(raw: &[u8]) -> Result<State> {
    let raw = std::str::from_utf8(raw).map_err(|_| StoreError::Refused(StoreFault::PrivateFile))?;
    State::parse(raw).map_err(|_| StoreError::Refused(StoreFault::PrivateFile))
}

/// Read a committed snapshot from the same file as the Board writer.
pub fn read_issues(root: &Path) -> Result<board_issues::Snapshot> {
    Ok(read_existing_issues(root)?.unwrap_or_default())
}

pub(crate) fn read_existing_issues(root: &Path) -> Result<Option<board_issues::Snapshot>> {
    read_board(root)?
        .map(|state| {
            state
                .into_issues()
                .map_err(|_| StoreError::Refused(StoreFault::PrivateFile))
        })
        .transpose()
}

pub(crate) fn agent_assignment(root: &Path, employee: &str) -> Result<String> {
    let employee: Vec<_> = employee.encode_utf16().collect();
    Ok(read_issues(root)?.resume_assignment(&employee))
}

pub fn read_decision(
    root: &Path,
    id: &str,
    owner: bool,
) -> Result<std::result::Result<String, board_issues::BoardError>> {
    let state = read_board(root)?.unwrap_or_else(State::empty);
    Ok(state.exact_decision(id, owner))
}

pub fn read_entries(
    root: &Path,
    collection: Collection,
) -> Result<std::result::Result<String, board_issues::BoardError>> {
    let state = read_board(root)?.unwrap_or_else(State::empty);
    Ok(state.read_entries(collection))
}

/// Project committed decisions and recent chat polls for the shared Office owner.
pub fn read_waiting(
    root: &Path,
    now: f64,
) -> Result<std::result::Result<String, board_issues::BoardError>> {
    let state = read_board(root)?.unwrap_or_else(State::empty);
    let rooms = office_rooms::board_rooms(root, false)
        .map_err(|_| StoreError::Refused(StoreFault::PrivateFile))?;
    Ok(state.waiting(&rooms, now))
}

/// Assemble the primary owner's Board over committed Board, company, and chat state.
pub fn read_view(
    root: &Path,
    known: &board_view::Known,
    now: f64,
    structured: bool,
) -> Result<std::result::Result<String, board_issues::BoardError>> {
    let state = read_board(root)?.unwrap_or_else(State::empty);
    let company = primary_board_company(root)?;
    let rooms = office_rooms::board_rooms(root, true)
        .map_err(|_| StoreError::Refused(StoreFault::PrivateFile))?;
    Ok(state.primary_view(&company, &rooms, known, now, structured))
}

fn read_board(root: &Path) -> Result<Option<State>> {
    let snapshot = DOCUMENT.read_from(Directory::open_owner_writable(root)?)?;
    snapshot.existing().map(read_state).transpose()
}

#[derive(Debug, PartialEq, Eq)]
pub enum RevisionRefusal {
    Conflict { current: u64, sent: u64 },
    Exhausted,
}

impl fmt::Display for RevisionRefusal {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { current, sent } => {
                write!(
                    out,
                    "The board changed (rev {current}, you sent {sent}); reload and try again"
                )
            }
            Self::Exhausted => out.write_str("The Board revision limit was reached"),
        }
    }
}

fn next_revision(current: u64, expected: Option<u64>) -> std::result::Result<u64, RevisionRefusal> {
    if let Some(sent) = expected
        && sent != current
    {
        return Err(RevisionRefusal::Conflict { current, sent });
    }
    (current < MAX_REVISION)
        .then_some(current + 1)
        .ok_or(RevisionRefusal::Exhausted)
}

impl Revision {
    pub fn load(file: &Path) -> Result<Opened> {
        need(
            file.is_absolute() && file.file_name() == Some(OsStr::new(FILE)),
            StoreFault::InvalidPath,
        )?;
        let root = file
            .parent()
            .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
        let actual_root = prepare_root(root)?;
        let dir = Directory::open_owner_writable(&actual_root)?;
        let result = (|| {
            let previous = DOCUMENT.load(&dir)?;
            let state = previous.existing().map(read_state).transpose()?;
            let rev = state.as_ref().map_or(0, State::rev);
            check_requested_root(root, &actual_root)?;
            Ok(Opened {
                revision: Self {
                    requested_root: root.to_owned(),
                    actual_root,
                    root_identity: dir.identity(),
                    previous,
                    rev,
                },
                view: state.map(State::into_json),
            })
        })();
        let result = finalized(result, dir.check());
        finalized(result, dir.close())
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn next(&self, expected: Option<u64>) -> std::result::Result<u64, RevisionRefusal> {
        next_revision(self.rev, expected)
    }

    /// Whether `board.json` is still the file this revision observed. Every writer replaces
    /// the file, so another stamp means some writer has published since, in this process or
    /// another. A reader that kept this revision's view asks before it uses the view again.
    pub fn current(&self) -> Result<bool> {
        let dir = Directory::open_owner_writable(&self.actual_root)?;
        let result = dir.stamp(FILE).map(|stamp| {
            dir.identity() == self.root_identity
                && stamp.as_ref() == self.previous.stamp()
                && check_requested_root(&self.requested_root, &self.actual_root).is_ok()
        });
        finalized(result, dir.close())
    }

    /// Publish the audited, schema-checked draft only over the observed file.
    /// A post-publication error is uncertain and requires a fresh observation.
    pub fn publish(&self, draft: &Draft) -> Result<Self> {
        let rev = self
            .next(None)
            .map_err(|_| StoreError::Refused(StoreFault::StoreBound))?;
        let bytes = draft.as_str().as_bytes();
        need(bytes.len() <= MAX_BYTES, StoreFault::StoreBound)?;
        need(draft.rev() == rev, StoreFault::Changed)?;
        let dir = Directory::open_owner_writable(&self.actual_root)?;
        DOCUMENT.transact(dir, WAIT, |dir, lock, attempted| {
            need(
                dir.identity() == self.root_identity,
                StoreFault::DirectoryRebound,
            )?;
            check_requested_root(&self.requested_root, &self.actual_root)?;
            let current = DOCUMENT.load(dir)?;
            need(
                current.stamp() == self.previous.stamp() && current.bytes == self.previous.bytes,
                StoreFault::Changed,
            )?;
            let previous = DOCUMENT.publish(dir, lock, &current, bytes, attempted)?;
            check_requested_root(&self.requested_root, &self.actual_root)?;
            Ok(Self {
                requested_root: self.requested_root.clone(),
                actual_root: self.actual_root.clone(),
                root_identity: self.root_identity,
                previous,
                rev,
            })
        })
    }
}

fn prepare_root(path: &Path) -> Result<PathBuf> {
    match fs::canonicalize(path) {
        Ok(root) => Ok(root),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(path)
                .map_err(StoreError::io)?;
            fs::canonicalize(path).map_err(StoreError::io)
        }
        Err(error) => Err(StoreError::io(error)),
    }
}

fn check_requested_root(path: &Path, actual: &Path) -> Result<()> {
    let root =
        fs::canonicalize(path).map_err(|_| StoreError::Refused(StoreFault::DirectoryRebound))?;
    need(root == actual, StoreFault::DirectoryRebound)
}

#[cfg(test)]
mod tests;
