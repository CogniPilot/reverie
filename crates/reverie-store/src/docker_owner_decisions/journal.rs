//! One private append-only decision journal beside the company store.
//!
//! The custody checks, the bounded read, the durable append and the compare-and-append are the
//! console's: a file that is not this user's own private regular file, that is over its budget or
//! whose last line was never finished approves nothing and is left as it is.
use super::{Failure, Standing};
use crate::{
    error::{Result as StoreResult, StoreError, finalized},
    private_document::Document,
    private_fs::{self, CloseRole, Directory, Stamp},
};
use reverie_contracts::js_json::{self, Value};
use std::{path::Path, time::Duration};

/// The most one journal file may hold.
const BUDGET: usize = 512 * 1024;
/// How long the console waits for the journal's lock.
const WAIT: Duration = Duration::from_secs(5);
const DEPTH: usize = 16;

/// One owner decision as a journal line. Every decision names its revision and its box.
pub(super) trait Decision: Clone + PartialEq {
    /// What the console's schema accepts.
    fn parse(value: &Value) -> Option<Self>;
    /// The line's object, in the console's key order.
    fn value(&self) -> Value;
    fn revision(&self) -> &str;
    fn box_id(&self) -> &str;
}

pub(super) struct Journal<'a> {
    pub(super) root: &'a Path,
    pub(super) leaf: &'static str,
    pub(super) box_id: &'a str,
    /// Prefixes every refusal, as in `DOCKER_POOL_CPU_CEILING_CHANGED`.
    pub(super) code: &'static str,
}

enum Stop {
    Store(StoreError),
    Failure(Failure),
}

impl From<StoreError> for Stop {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Failure(failure)
    }
}

fn unconfirmed(_: StoreError) -> Failure {
    Failure::Unconfirmed
}

fn custody(stamp: &Stamp) -> bool {
    stamp.owner_only_file() && stamp.size <= BUDGET as u64
}

impl Journal<'_> {
    fn refuse(&self, suffix: &str) -> Failure {
        Failure::Refused(format!("{}_{suffix}", self.code))
    }

    /// The file's text, or `None` when it is not this user's own private file within its budget.
    /// A missing file has no text.
    fn read(&self, dir: &Directory) -> StoreResult<Option<String>> {
        let Some(mut file) = dir.read_file(self.leaf)? else {
            return Ok(Some(String::new()));
        };
        let result = (|| {
            let stamp = Stamp::from_metadata(&file.metadata().map_err(StoreError::io)?);
            if !custody(&stamp) {
                return Ok(None);
            }
            let bytes = private_fs::read_bounded(&mut file, BUDGET)?;
            Ok(String::from_utf8(bytes).ok())
        })();
        finalized(result, private_fs::close(file, CloseRole::Data, dir.path()))
    }

    /// Every decision for this box, oldest first. Every line of the file must be a decision.
    fn decode<T: Decision>(&self, raw: Option<String>) -> Result<Vec<T>, Failure> {
        let raw = raw.ok_or_else(|| self.refuse("JOURNAL_UNCONFIRMED"))?;
        if raw.is_empty() {
            return Ok(Vec::new());
        }
        let lines = raw
            .strip_suffix('\n')
            .ok_or_else(|| self.refuse("JOURNAL_UNCONFIRMED"))?;
        let mut entries = Vec::new();
        for line in lines.split('\n') {
            let value = js_json::parse(line, DEPTH).map_err(|_| Failure::Unconfirmed)?;
            let entry = T::parse(&value).ok_or(Failure::Invalid)?;
            if entry.box_id() == self.box_id {
                entries.push(entry);
            }
        }
        Ok(entries)
    }

    /// Every decision for this box, oldest first.
    pub(super) fn entries<T: Decision>(&self) -> Result<Vec<T>, Failure> {
        let dir = Directory::open_owner_writable(self.root).map_err(unconfirmed)?;
        let read = finalized(self.read(&dir), dir.check());
        let raw = finalized(read, dir.close()).map_err(unconfirmed)?;
        self.decode(raw)
    }

    /// Compare-and-append under the console's lock. `expected` is the revision of the decision
    /// the owner saw. A repeated identical request is the same decision, not a second one.
    pub(super) fn approve<T: Decision>(
        &self,
        next: &T,
        expected: Option<&str>,
        current: Standing<'_>,
    ) -> Result<T, Failure> {
        if next.box_id() != self.box_id {
            return Err(self.refuse("CHANGED"));
        }
        let dir = Directory::open_owner_writable(self.root).map_err(unconfirmed)?;
        let lock = format!("{}.lock", self.leaf);
        let document = Document {
            name: self.leaf,
            lock: &lock,
            temporary: ".docker-owner-decision-",
            bound: BUDGET,
            stamp: private_fs::owned_stamp,
        };
        document
            .transact(dir, WAIT, |dir, _lock, attempted| {
                match self.decide(dir, next, expected, current, attempted) {
                    Ok(saved) => Ok(Ok(saved)),
                    Err(Stop::Failure(failure)) => Ok(Err(failure)),
                    Err(Stop::Store(error)) => Err(error),
                }
            })
            .map_err(unconfirmed)?
    }

    fn decide<T: Decision>(
        &self,
        dir: &Directory,
        next: &T,
        expected: Option<&str>,
        current: Standing<'_>,
        attempted: &mut bool,
    ) -> Result<T, Stop> {
        current()?;
        let entries: Vec<T> = self.decode(self.read(dir)?)?;
        let last = entries.last();
        if last == Some(next) {
            return Ok(next.clone());
        }
        let reused = entries
            .iter()
            .any(|entry| entry.revision() == next.revision());
        if last.map(T::revision) != expected || reused {
            return Err(self.refuse("CHANGED").into());
        }
        let mut line = String::new();
        js_json::stringify(&next.value(), &mut line);
        line.push('\n');
        current()?;
        self.append(dir, line.as_bytes(), attempted)?;
        let saved: Option<T> = self.decode(self.read(dir)?)?.pop();
        saved
            .filter(|saved| saved == next)
            .ok_or_else(|| self.refuse("JOURNAL_UNCONFIRMED").into())
    }

    /// Appends one line and makes it and its directory entry durable.
    fn append(&self, dir: &Directory, line: &[u8], attempted: &mut bool) -> Result<(), Stop> {
        let mut file = dir.open_append(self.leaf)?;
        let result = (|| {
            let stamp = Stamp::from_metadata(&file.metadata().map_err(StoreError::io)?);
            if !custody(&stamp) {
                return Ok(Some("JOURNAL_UNCONFIRMED"));
            }
            if stamp.size + line.len() as u64 > BUDGET as u64 {
                return Ok(Some("JOURNAL_FULL"));
            }
            *attempted = true;
            private_fs::write_all(&mut file, line, dir.path())?;
            dir.sync()?;
            Ok(None)
        })();
        let closed = private_fs::close(file, CloseRole::Data, dir.path());
        match finalized(result, closed)? {
            Some(suffix) => Err(self.refuse(suffix).into()),
            None => Ok(()),
        }
    }
}
