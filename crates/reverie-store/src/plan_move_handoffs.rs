//! One durable receipt for a closed plan move's outstanding handoff.
//! A terminal writer may act only after its exact issued record was confirmed.
use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_document::{Document, Edit, Snapshot},
    private_fs::{Directory, private_stamp},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

const PURPOSE: &str = "plan-move-handoffs-v1";
const MAX_BYTES: usize = 1024 * 1024;
const MAX_TIME: u64 = (1 << 53) - 1;
const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);

pub struct HandoffStore {
    root: PathBuf,
    file: String,
    lock: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Issued,
    Delivered,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    employee_id: String,
    session_id: String,
    digest: String,
    phase: Phase,
    at: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    version: u8,
    purpose: String,
    since: u64,
    moves: BTreeMap<String, Entry>,
}

/// A candidate read from the plan move journal. It carries no input grant.
pub struct Candidate {
    pub move_id: String,
    pub employee_id: String,
    pub session_id: String,
    pub text: Vec<u16>,
    pub typed: bool,
    pub closed_at: u64,
}

pub enum Outstanding {
    Owed(Candidate),
    Unconfirmed(String),
}

/// The exact durable claim that the selected installation may confirm.
pub struct Issued<'a> {
    store: &'a HandoffStore,
    move_id: String,
    entry: Entry,
}

pub fn submission_digest(text: &[u16]) -> String {
    let text = reverie_core::recovery_prompt::submission_text(text);
    format!("{:x}", Sha256::digest(String::from_utf16_lossy(&text)))
}

impl HandoffStore {
    pub fn new(path: &Path) -> Result<Self> {
        let absolute = std::path::absolute(path).map_err(StoreError::io)?;
        let file = absolute
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
        let root = absolute
            .parent()
            .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
        Ok(Self {
            root: root.to_owned(),
            file: file.to_owned(),
            lock: format!("{file}.lock"),
        })
    }

    pub fn read(&self, now: impl FnOnce() -> Option<u64>) -> Result<Record> {
        let document = self.document();
        if let Some(record) = decode(&document.read_from(self.directory()?)?)? {
            return Ok(record);
        }
        document.update_from(self.directory()?, Duration::ZERO, |snapshot| {
            if let Some(record) = decode(snapshot)? {
                return Ok(Edit::Keep(record));
            }
            let record = Record::initialize(now)?;
            Ok(Edit::Replace(encode(&record)?, record))
        })
    }

    pub fn outstanding(
        &self,
        candidates: Vec<Candidate>,
        employee: &str,
        session: &str,
        now: impl FnOnce() -> Option<u64>,
    ) -> Option<Outstanding> {
        let candidate = candidates.into_iter().rfind(|candidate| {
            candidate.employee_id == employee && candidate.session_id == session
        })?;
        let Ok(record) = self.read(now) else {
            return Some(Outstanding::Unconfirmed(candidate.move_id));
        };
        match record.disposition(&candidate, &submission_digest(&candidate.text)) {
            Disposition::Owed => Some(Outstanding::Owed(candidate)),
            Disposition::Unconfirmed => Some(Outstanding::Unconfirmed(candidate.move_id)),
            Disposition::Absent => None,
        }
    }

    pub fn claim(&self, candidate: &Candidate, at: u64) -> Result<Issued<'_>> {
        let entry = Entry {
            employee_id: candidate.employee_id.clone(),
            session_id: candidate.session_id.clone(),
            digest: submission_digest(&candidate.text),
            phase: Phase::Issued,
            at,
        };
        need(
            identifier(&candidate.move_id) && entry.valid(),
            StoreFault::PrivateFile,
        )?;
        self.update(|record| {
            need(
                record.disposition(candidate, &entry.digest) == Disposition::Owed,
                StoreFault::Changed,
            )?;
            record
                .moves
                .insert(candidate.move_id.clone(), entry.clone());
            Ok(())
        })?;
        Ok(Issued {
            store: self,
            move_id: candidate.move_id.clone(),
            entry,
        })
    }

    fn update(&self, change: impl FnOnce(&mut Record) -> Result<()>) -> Result<()> {
        self.document()
            .update_from(self.directory()?, Duration::ZERO, |snapshot| {
                let mut record =
                    decode(snapshot)?.ok_or(StoreError::Refused(StoreFault::Changed))?;
                change(&mut record)?;
                Ok(Edit::Replace(encode(&record)?, ()))
            })
    }

    fn document(&self) -> Document<'_> {
        Document {
            name: &self.file,
            lock: &self.lock,
            temporary: ".plan-move-handoff-",
            bound: MAX_BYTES,
            stamp: private_stamp,
        }
    }

    fn directory(&self) -> Result<Directory> {
        match Directory::open_owner_writable(&self.root) {
            Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
                fs::create_dir_all(&self.root).map_err(StoreError::io)?;
                Directory::open_owner_writable(&self.root)
            }
            outcome => outcome,
        }
    }
}

impl Issued<'_> {
    pub fn confirm(self, at: u64) -> Result<()> {
        let entry = Entry {
            phase: Phase::Delivered,
            at,
            ..self.entry
        };
        need(entry.valid(), StoreFault::PrivateFile)?;
        self.store.update(move |record| {
            let before = record.moves.get(&self.move_id);
            need(
                before.is_some_and(|before| entry.confirms(before)),
                StoreFault::Changed,
            )?;
            record.moves.insert(self.move_id, entry);
            Ok(())
        })
    }
}

#[derive(PartialEq, Eq)]
enum Disposition {
    Owed,
    Unconfirmed,
    Absent,
}

impl Entry {
    fn valid(&self) -> bool {
        identifier(&self.employee_id)
            && identifier(&self.session_id)
            && reverie_contracts::worker_pool::hex_id(&self.digest)
            && self.at <= MAX_TIME
    }

    fn confirms(&self, before: &Self) -> bool {
        before.phase == Phase::Issued
            && before.employee_id == self.employee_id
            && before.session_id == self.session_id
            && before.digest == self.digest
    }
}

impl Record {
    fn disposition(&self, candidate: &Candidate, digest: &str) -> Disposition {
        if candidate.closed_at < self.since {
            return Disposition::Absent;
        }
        match self.moves.get(&candidate.move_id) {
            Some(entry)
                if entry.phase == Phase::Delivered
                    && entry.digest == digest
                    && entry.employee_id == candidate.employee_id
                    && entry.session_id == candidate.session_id =>
            {
                Disposition::Absent
            }
            Some(_) => Disposition::Unconfirmed,
            None if candidate.typed => Disposition::Unconfirmed,
            None => Disposition::Owed,
        }
    }

    fn initialize(now: impl FnOnce() -> Option<u64>) -> Result<Self> {
        let since = now().filter(|time| *time <= MAX_TIME).ok_or(INVALID)?;
        Ok(Self {
            version: 1,
            purpose: PURPOSE.to_owned(),
            since,
            moves: BTreeMap::new(),
        })
    }

    fn validate(&self) -> Result<()> {
        need(
            self.version == 1
                && self.purpose == PURPOSE
                && self.since <= MAX_TIME
                && self
                    .moves
                    .iter()
                    .all(|(id, entry)| identifier(id) && entry.valid()),
            StoreFault::PrivateFile,
        )
    }
}

fn identifier(value: &str) -> bool {
    (1..=100).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

fn decode(snapshot: &Snapshot) -> Result<Option<Record>> {
    snapshot
        .existing()
        .map(|bytes| {
            let record: Record = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
            record.validate()?;
            Ok(record)
        })
        .transpose()
}

fn encode(record: &Record) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(record).map_err(|_| INVALID)?;
    need(bytes.len() <= MAX_BYTES, StoreFault::StoreBound)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests;
