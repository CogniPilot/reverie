//! Hold the shared plan journal lock through one complete publication.
mod publication;
pub use publication::{
    JournalDraft, JournalEdit, JournalPublication, JournalRead, JournalReservation,
    JournalRetention, JournalRevision, JournalWrite, ReservationError, RetentionObservation,
    retention_needed,
};

use crate::{
    error::{Result, StoreError, StoreFault, finalized},
    private_fs::{CloseRole, Directory, close},
};
use std::{fs::File, io::ErrorKind, path::Path, time::Instant};

const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

pub struct PlanMoveJournalLock {
    directory: Directory,
    name: String,
    acquired: Option<File>,
    started: Instant,
}

impl PlanMoveJournalLock {
    pub fn open(journal: &Path) -> Result<Self> {
        let journal = std::path::absolute(journal).map_err(StoreError::io)?;
        let invalid = StoreError::Refused(StoreFault::InvalidPath);
        let name = journal
            .file_name()
            .and_then(|leaf| leaf.to_str())
            .ok_or(invalid)?;
        let directory = Directory::open_owner_writable(
            journal
                .parent()
                .ok_or(StoreError::Refused(StoreFault::InvalidPath))?,
        )?;
        Ok(Self {
            directory,
            name: format!("{name}.lock"),
            acquired: None,
            started: Instant::now(),
        })
    }

    /// A contended lock yields to the event loop without tying up a native thread.
    pub fn try_acquire(&mut self) -> Result<bool> {
        if self.acquired.is_some() {
            self.check()?;
            return Ok(true);
        }
        match self.directory.lock_named(&self.name) {
            Ok(file) => {
                self.acquired = Some(file);
                Ok(true)
            }
            Err(StoreError::Io {
                fault: StoreFault::LockBusy,
                ref source,
            }) if source.kind() == ErrorKind::WouldBlock && self.started.elapsed() < WAIT => {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub fn check(&self) -> Result<()> {
        let file = self.acquired()?;
        self.directory.check()?;
        self.directory.check_lock_named(file, &self.name)
    }

    fn duplicate(&self) -> Result<Self> {
        self.check()?;
        let directory = Directory::open_owner_writable(self.directory.path())?;
        if directory.identity() != self.directory.identity() {
            return finalized(
                Err(StoreError::Refused(StoreFault::DirectoryRebound)),
                directory.close(),
            );
        }
        let acquired = self.acquired()?.try_clone().map_err(StoreError::io);
        let file = match acquired {
            Ok(file) => file,
            Err(error) => return finalized(Err(error), directory.close()),
        };
        let duplicate = Self {
            directory,
            name: self.name.clone(),
            acquired: Some(file),
            started: self.started,
        };
        match duplicate.check() {
            Ok(()) => Ok(duplicate),
            Err(error) => finalized(Err(error), duplicate.close()),
        }
    }

    fn acquired(&self) -> Result<&File> {
        self.acquired
            .as_ref()
            .ok_or(StoreError::Refused(StoreFault::LockBusy))
    }

    pub fn close(mut self) -> Result<()> {
        let result = if self.acquired.is_some() {
            self.check()
        } else {
            Ok(())
        };
        let locked = self.acquired.take().map_or(Ok(()), |file| {
            close(file, CloseRole::Lock, self.directory.path())
        });
        finalized(finalized(result, locked), self.directory.close())
    }
}

#[cfg(test)]
mod tests;
