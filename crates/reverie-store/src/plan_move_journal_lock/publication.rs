//! The journal's rename happens in the same turn as the caller's authority
//! check. Preparation and durability confirmation can run on an I/O worker.
mod history;
mod retention;
use history::JournalHistory;
pub use retention::{JournalRetention, RetentionObservation, retention_needed};

use super::PlanMoveJournalLock;
use crate::{
    company_file::COMPANY,
    error::{Result, StoreError, StoreFault, finalized, need},
    plan_move_journal::{
        capacity::SettlementCapacity,
        docker::Edit,
        reservation::{ProjectedJournal, Reservation},
    },
    private_document::Document,
    private_fs::{CloseRole, Directory, Stamp, close, private_stamp},
    transaction::{self, Temporary},
};
use reverie_core::plan_move::MAX_JOURNAL_BYTES;
use std::{fs::File, path::PathBuf, sync::Arc};

const LIMIT: usize = MAX_JOURNAL_BYTES as usize;

pub struct JournalRead(JournalLocation);

#[derive(Clone)]
struct Revision {
    location: JournalLocation,
    stamp: Option<Stamp>,
}

#[derive(Clone)]
struct JournalLocation {
    root: PathBuf,
    identity: [u64; 2],
    lock: String,
    company: bool,
}

#[derive(Clone)]
pub struct JournalRevision {
    revision: Revision,
    wire: Option<Arc<str>>,
}

pub struct JournalReservation {
    revision: Revision,
    pending: Reservation,
}

pub struct JournalEdit {
    revision: Revision,
    pending: Edit,
}

#[derive(Debug)]
pub enum ReservationError {
    Invalid(&'static str),
    Store(StoreError),
}

pub struct JournalWrite {
    revision: Revision,
    wire: String,
}

pub struct JournalDraft {
    write: JournalWrite,
    files: Option<DraftFiles>,
    reserved_row: Option<String>,
    recovery_target: Option<String>,
}

struct DraftFiles {
    directory: Directory,
    temporary: Temporary,
}

pub struct JournalPublication {
    draft: JournalDraft,
    lock: File,
}

impl PlanMoveJournalLock {
    pub fn read(&self) -> Result<JournalRead> {
        self.read_document(false)
    }

    /// Read the installed company state under the same lock as its existing writer.
    pub fn read_company(&self) -> Result<JournalRead> {
        need(self.name == COMPANY.lock, StoreFault::InvalidPath)?;
        self.read_document(true)
    }

    fn read_document(&self, company: bool) -> Result<JournalRead> {
        self.check()?;
        Ok(JournalRead(JournalLocation {
            root: self.directory.path().to_owned(),
            identity: self.directory.identity(),
            lock: self.name.clone(),
            company,
        }))
    }
}

impl JournalLocation {
    fn document(&self) -> Document<'_> {
        if self.company {
            return COMPANY;
        }
        Document {
            name: self
                .lock
                .strip_suffix(".lock")
                .expect("fixed journal lock suffix"),
            lock: &self.lock,
            temporary: ".plan-move-journal-",
            bound: LIMIT,
            stamp: private_stamp,
        }
    }

    fn open(&self) -> Result<Directory> {
        let directory = Directory::open_owner_writable(&self.root)?;
        if directory.identity() != self.identity {
            return finalized(
                Err(StoreError::Refused(StoreFault::DirectoryRebound)),
                directory.close(),
            );
        }
        Ok(directory)
    }

    fn matches(&self, lock: &PlanMoveJournalLock) -> bool {
        self.root == lock.directory.path()
            && self.identity == lock.directory.identity()
            && self.lock == lock.name
    }
}

impl JournalRead {
    pub fn load(self) -> Result<JournalRevision> {
        let Self(location) = self;
        let observed = location.document().read_from(location.open()?)?;
        let stamp = observed.stamp().cloned();
        let wire = stamp
            .as_ref()
            .map(|_| {
                String::from_utf8(observed.bytes)
                    .map_err(|_| StoreError::Refused(StoreFault::PrivateFile))
            })
            .transpose()?
            .map(Arc::from);
        Ok(JournalRevision {
            revision: Revision { location, stamp },
            wire,
        })
    }
}

impl JournalRevision {
    pub fn wire(&self) -> Option<&str> {
        self.wire.as_deref()
    }

    pub fn reserve_docker(
        &self,
        wire: &str,
        capacity: SettlementCapacity,
    ) -> std::result::Result<JournalReservation, &'static str> {
        if self.revision.location.company {
            return Err("Original Docker plan journal is required");
        }
        Ok(JournalReservation {
            revision: self.revision.clone(),
            pending: Reservation::read(self.wire(), wire, capacity)?,
        })
    }

    /// Keep the selected edit bound to this revision through its publication.
    pub fn edit_docker(
        &self,
        id: &[u16],
        expected: &str,
        command: &str,
    ) -> std::result::Result<JournalEdit, &'static str> {
        if self.revision.location.company {
            return Err("Original Docker plan journal is required");
        }
        let wire = self
            .wire()
            .ok_or("Original Docker plan move cursor changed")?;
        Ok(JournalEdit {
            revision: self.revision.clone(),
            pending: Edit::read(wire, id, expected, command)?,
        })
    }

    pub fn write(&self, wire: String) -> JournalWrite {
        JournalWrite {
            revision: self.revision.clone(),
            wire,
        }
    }

    pub(super) fn archive(
        &self,
        held: &PlanMoveJournalLock,
        ids: Vec<Vec<u16>>,
    ) -> Result<JournalHistory> {
        need(!self.revision.location.company, StoreFault::InvalidPath)?;
        need(
            self.revision.location.matches(held),
            StoreFault::LockRebound,
        )?;
        held.check()?;
        let lock = held.acquired()?.try_clone().map_err(StoreError::io)?;
        Ok(JournalHistory::new(self.revision.clone(), lock, ids))
    }
}

impl JournalReservation {
    pub fn requires_disjoint_admission(&self) -> bool {
        self.pending.requires_disjoint_admission()
    }

    /// Derive all settlement reserves and stage only bytes from the original
    /// revision. The actual rename still needs its original locked authority.
    pub fn stage(self) -> std::result::Result<Option<JournalDraft>, ReservationError> {
        let Some(data) = self.pending.project().map_err(ReservationError::Invalid)? else {
            return Ok(None);
        };
        stage_projection(self.revision, data).map(Some)
    }
}

impl JournalEdit {
    pub fn stage(
        self,
        capacity: &SettlementCapacity,
    ) -> std::result::Result<Option<JournalDraft>, ReservationError> {
        let target = self.pending.recovery_target().map(str::to_owned);
        self.pending
            .project(capacity)
            .map_err(ReservationError::Invalid)?
            .map(|data| stage_edit(self.revision, data, target))
            .transpose()
    }

    pub(crate) fn close(self) -> std::result::Result<JournalDraft, ReservationError> {
        let target = self.pending.recovery_target().map(str::to_owned);
        let data = self.pending.close().map_err(ReservationError::Invalid)?;
        stage_edit(self.revision, data, target)
    }
}

fn stage_edit(
    revision: Revision,
    data: ProjectedJournal,
    target: Option<String>,
) -> std::result::Result<JournalDraft, ReservationError> {
    let mut draft = stage_projection(revision, data)?;
    draft.recovery_target = target;
    Ok(draft)
}

fn stage_projection(
    revision: Revision,
    data: ProjectedJournal,
) -> std::result::Result<JournalDraft, ReservationError> {
    let mut draft = JournalWrite {
        revision,
        wire: data.wire,
    }
    .prepare()
    .map_err(ReservationError::Store)?;
    draft.reserved_row = Some(data.row);
    Ok(draft)
}

impl JournalWrite {
    pub fn prepare(self) -> Result<JournalDraft> {
        let document = self.revision.location.document();
        need(self.wire.len() <= document.bound, StoreFault::StoreBound)?;
        let directory = self.revision.location.open()?;
        let result = transaction::prepare(
            &directory,
            self.wire.as_bytes(),
            document.bound,
            document.temporary,
        );
        match result {
            Ok(temporary) => Ok(JournalDraft {
                write: self,
                files: Some(DraftFiles {
                    directory,
                    temporary,
                }),
                reserved_row: None,
                recovery_target: None,
            }),
            Err(error) => finalized(Err(error), directory.close()),
        }
    }
}

impl JournalDraft {
    pub fn wire(&self) -> &str {
        &self.write.wire
    }

    pub fn reserved_row(&self) -> Option<&str> {
        self.reserved_row.as_deref()
    }

    pub fn publish(mut self, held: &PlanMoveJournalLock) -> Result<JournalPublication> {
        match self.rename(held) {
            Ok(lock) => Ok(JournalPublication { draft: self, lock }),
            Err(error) => {
                let uncertain = error.is_uncertain();
                let result = finalized(Err(error), self.release());
                if uncertain {
                    result.map_err(StoreError::uncertain)
                } else {
                    result
                }
            }
        }
    }

    fn rename(&self, held: &PlanMoveJournalLock) -> Result<File> {
        let revision = &self.write.revision;
        need(revision.location.matches(held), StoreFault::LockRebound)?;
        held.check()?;
        need(
            self.recovery_target.as_deref().is_none_or(|session| {
                !crate::boxed_recovery::input_held(&revision.location.root, session)
            }),
            StoreFault::Changed,
        )?;
        let files = self.files();
        let document = revision.location.document();
        files.temporary.check(&files.directory)?;
        need(
            files.directory.stamp(document.name)? == revision.stamp,
            StoreFault::Changed,
        )?;
        // On Linux, dup shares the original open file description and its flock.
        // The I/O worker keeps the lock alive until it verifies durability.
        let file = held.acquired()?.try_clone().map_err(StoreError::io)?;
        let rename = files.directory.publish_named(
            &files.temporary.name,
            document.name,
            revision.stamp.is_none(),
        );
        match rename {
            Ok(()) => Ok(file),
            Err(error) => finalized(
                Err(error),
                close(file, CloseRole::Lock, &revision.location.root),
            )
            .map_err(StoreError::uncertain),
        }
    }

    fn files(&self) -> &DraftFiles {
        self.files
            .as_ref()
            .expect("an unconsumed plan journal draft")
    }

    fn release(&mut self) -> Result<()> {
        let Some(DraftFiles {
            directory,
            temporary,
        }) = self.files.take()
        else {
            return Ok(());
        };
        finalized(temporary.cleanup(&directory), directory.close())
    }

    pub fn discard(mut self) -> Result<()> {
        self.release()
    }
}

impl Drop for JournalDraft {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

impl JournalPublication {
    pub fn confirm(self) -> Result<()> {
        let Self { mut draft, lock } = self;
        let outcome = confirm(&draft, &lock);
        let released = draft.release();
        let closed = close(lock, CloseRole::Lock, &draft.write.revision.location.root);
        finalized(finalized(outcome, released), closed).map_err(StoreError::uncertain)
    }
}

fn confirm(draft: &JournalDraft, lock: &File) -> Result<()> {
    let document = draft.write.revision.location.document();
    let files = draft.files();
    let directory = &files.directory;
    directory.sync()?;
    let actual = document.load(directory)?;
    need(
        actual.bytes == draft.write.wire.as_bytes()
            && actual.stamp() == Some(&files.temporary.stamp()?),
        StoreFault::Changed,
    )?;
    directory.check()?;
    directory.check_lock_named(lock, document.lock)
}
