//! Resource move dispatch receipts. Neither history nor an unused operation ID grants authority.
use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_document::{Document, Edit, Snapshot},
    private_fs::{Directory, private_stamp},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::{DirBuilder, File},
    io::ErrorKind,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    time::Duration,
};

const ACTIVE_LIMIT: usize = 100;
const SETTLED_LIMIT: usize = 4096;
const WAIT: Duration = Duration::from_secs(2);
const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);

pub struct Ledger {
    root: PathBuf,
    active: String,
    settled: String,
    lock: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Preparing,
    Dispatching,
    NotStarted,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged)]
enum Owner {
    Named(String),
    Primary(()),
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Entry {
    operation_id: String,
    employee_id: String,
    owner: Owner,
    phase: Phase,
}

impl Ledger {
    pub fn new(journal: &Path) -> Result<Self> {
        let journal = std::path::absolute(journal).map_err(StoreError::io)?;
        let file = journal
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(INVALID)?;
        let active = format!("{file}.resource-attempts.json");
        let settled = format!("{file}.resource-settled.json");
        Ok(Self {
            lock: format!("{active}.lock"),
            root: journal.parent().ok_or(INVALID)?.to_owned(),
            active,
            settled,
        })
    }

    pub fn active(&self, owner: Option<&str>) -> Result<Vec<Entry>> {
        let document = self.active_document();
        Ok(self
            .read(&document, ACTIVE_LIMIT, false)?
            .into_iter()
            .filter(|row| row.owner.matches(owner))
            .collect())
    }

    pub fn settled(&self, id: &str, owner: Option<&str>) -> Result<Option<Entry>> {
        let document = self.settled_document();
        Ok(self
            .read(&document, SETTLED_LIMIT, true)?
            .into_iter()
            .find(|row| row.operation_id == id && row.owner.matches(owner)))
    }

    pub fn start(
        &self,
        id: String,
        employee: String,
        owner: Option<String>,
        completed: &[String],
    ) -> Result<()> {
        let next = Entry {
            operation_id: id,
            employee_id: employee,
            owner: owner.map_or(Owner::Primary(()), Owner::Named),
            phase: Phase::Preparing,
        };
        need(next.valid(), StoreFault::PrivateFile)?;
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&self.root)
            .map_err(StoreError::io)?;
        self.active_document().transact(
            Directory::open_owner_writable(&self.root)?,
            WAIT,
            |dir, lock, attempted| self.start_locked(dir, lock, attempted, next, completed),
        )
    }

    pub fn dispatch(&self, id: &str, owner: Option<&str>, phase: Phase) -> Result<()> {
        need(phase != Phase::Preparing, StoreFault::Changed)?;
        self.active_document().update_from(
            Directory::open_owner_writable(&self.root)?,
            WAIT,
            |snapshot| {
                let mut rows = decode(snapshot, ACTIVE_LIMIT, false)?;
                let row = rows
                    .iter_mut()
                    .find(|row| {
                        row.operation_id == id
                            && row.owner.matches(owner)
                            && row.phase == Phase::Preparing
                    })
                    .ok_or(StoreError::Refused(StoreFault::Changed))?;
                row.phase = phase;
                Ok(Edit::Replace(encode(&rows)?, ()))
            },
        )
    }

    fn start_locked(
        &self,
        dir: &Directory,
        lock: &File,
        attempted: &mut bool,
        next: Entry,
        completed: &[String],
    ) -> Result<()> {
        let active = self.active_document();
        let before = active.load(dir)?;
        let mut rows = decode(&before, ACTIVE_LIMIT, false)?;
        let settled = self.settled_document();
        let settled_before = settled.load(dir)?;
        let mut history = decode(&settled_before, SETTLED_LIMIT, true)?;
        need(
            !rows
                .iter()
                .chain(&history)
                .any(|row| row.operation_id == next.operation_id),
            StoreFault::Changed,
        )?;
        rows.retain(|row| {
            row.owner != next.owner
                || row.employee_id != next.employee_id
                || !completed.contains(&row.operation_id)
        });
        need(
            !rows.iter().any(|row| row.overlaps(&next)),
            StoreFault::Changed,
        )?;
        if rows.len() == ACTIVE_LIMIT {
            let index = rows
                .iter()
                .position(|row| row.phase == Phase::NotStarted)
                .ok_or(StoreError::Refused(StoreFault::StoreBound))?;
            if retain_settled(&mut history, &rows[index])? {
                // Confirm the positive outcome before dropping its active copy.
                settled.replace(dir, lock, &settled_before, &encode(&history)?, attempted)?;
            } else {
                settled.confirm(dir, &settled_before)?;
            }
            rows.remove(index);
        }
        rows.push(next);
        active.replace(dir, lock, &before, &encode(&rows)?, attempted)
    }

    fn active_document(&self) -> Document<'_> {
        document(&self.active, &self.lock, 65536)
    }

    fn settled_document(&self) -> Document<'_> {
        document(&self.settled, &self.lock, 1024 * 1024)
    }

    fn read(&self, document: &Document<'_>, limit: usize, terminal: bool) -> Result<Vec<Entry>> {
        match Directory::open_owner_writable(&self.root) {
            Ok(directory) => decode(&document.read_from(directory)?, limit, terminal),
            Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
                Ok(Vec::new())
            }
            Err(error) => Err(error),
        }
    }
}

impl Owner {
    fn matches(&self, owner: Option<&str>) -> bool {
        match self {
            Self::Named(name) => owner == Some(name),
            Self::Primary(()) => owner.is_none(),
        }
    }
}

impl Entry {
    fn valid(&self) -> bool {
        crate::uuid_wire::canonical_lower(&self.operation_id)
            && crate::uuid_wire::canonical_lower(&self.employee_id)
            && match &self.owner {
                Owner::Named(name) => (1..=200).contains(&name.encode_utf16().count()),
                Owner::Primary(()) => true,
            }
    }

    fn overlaps(&self, next: &Self) -> bool {
        self.employee_id == next.employee_id
            && self.owner == next.owner
            && self.phase != Phase::NotStarted
    }
}

fn document<'a>(name: &'a str, lock: &'a str, bound: usize) -> Document<'a> {
    Document {
        name,
        lock,
        bound,
        temporary: ".plan-resource-attempt-",
        stamp: private_stamp,
    }
}

fn decode(snapshot: &Snapshot, limit: usize, terminal: bool) -> Result<Vec<Entry>> {
    let Some(bytes) = snapshot.existing() else {
        return Ok(Vec::new());
    };
    let rows: Vec<Entry> = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    let mut seen = HashSet::new();
    need(
        rows.len() <= limit
            && rows.iter().all(|row| {
                row.valid()
                    && seen.insert(row.operation_id.as_str())
                    && (!terminal || row.phase == Phase::NotStarted)
            }),
        StoreFault::PrivateFile,
    )?;
    need(
        serde_json::to_vec(&rows).map_err(|_| INVALID)? == bytes,
        StoreFault::PrivateFile,
    )?;
    Ok(rows)
}

fn retain_settled(history: &mut Vec<Entry>, entry: &Entry) -> Result<bool> {
    if let Some(existing) = history
        .iter()
        .find(|row| row.operation_id == entry.operation_id)
    {
        need(existing == entry, StoreFault::Changed)?;
        return Ok(false);
    }
    need(history.len() < SETTLED_LIMIT, StoreFault::StoreBound)?;
    history.push(entry.clone());
    Ok(true)
}

fn encode(rows: &[Entry]) -> Result<Vec<u8>> {
    serde_json::to_vec(rows).map_err(|_| INVALID)
}

#[cfg(test)]
mod tests;
