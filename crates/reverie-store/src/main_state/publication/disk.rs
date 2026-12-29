//! The state writer reads the same private files it can publish. Reconciliation
//! keeps native byte revisions so that neither JSON nor UTF-8 conversion in the
//! caller can turn a different disk observation into permission to write.
use super::{InitialFile, MainStateImport, MainStatePublication, ObservedRevision, StateStartup};
use crate::{
    error::{Result, StoreError, StoreFault, finalized, need},
    main_state::{ApplicationFields, document, launch_history, location},
    private_fs::Directory,
};
use std::{
    io::ErrorKind,
    path::Path,
    sync::{Arc, OnceLock},
};

#[derive(Clone, Copy)]
enum Slot {
    Main,
    Backup,
}

fn read(path: &Path, slot: Slot) -> Result<Option<Arc<[u8]>>> {
    let (root, primary) = location(path)?;
    let name = match slot {
        Slot::Main => primary.to_owned(),
        Slot::Backup => format!("{primary}.bak"),
    };
    let directory = match Directory::open_owner_writable(root) {
        Ok(directory) => directory,
        Err(StoreError::Io { source, .. }) if source.kind() == ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    // Installed snapshots may exceed the detached reader's limit. Bound this
    // read by the original file length and reject growth or replacement.
    let stamp = match directory.stamp(&name) {
        Ok(stamp) => stamp,
        Err(error) => return finalized(Err(error), directory.close()),
    };
    let bound = stamp.as_ref().map_or(0, |entry| entry.size);
    let Some(bound) = usize::try_from(bound)
        .ok()
        .filter(|&size| size < usize::MAX)
    else {
        return finalized(
            Err(StoreError::Refused(StoreFault::StoreBound)),
            directory.close(),
        );
    };
    let lock = format!("{primary}.lock");
    let snapshot = document(&name, &lock, ".state-", bound).read_from(directory)?;
    need(snapshot.stamp() == stamp.as_ref(), StoreFault::Changed)?;
    #[cfg(test)]
    crate::faults::hit(crate::faults::Point::AfterDataRead, root)?;
    Ok(stamp.map(|_| Arc::from(snapshot.bytes)))
}

fn initial(path: &Path, slot: Slot) -> InitialFile {
    match read(path, slot) {
        Ok(Some(bytes)) => InitialFile::Present(bytes),
        Ok(None) => InitialFile::Missing,
        Err(_) => InitialFile::Unavailable,
    }
}

impl MainStatePublication {
    pub fn prepare_directory(&self) -> Result<()> {
        if matches!(self.revision, ObservedRevision::Missing) {
            let (root, _) = location(&self.path)?;
            Directory::prepare_owner_writable(root)?;
        }
        Ok(())
    }

    pub fn open(&mut self, defaults: &str) -> Result<MainStateImport> {
        let startup = StateStartup::read(defaults, initial(&self.path, Slot::Main), || {
            initial(&self.path, Slot::Backup)
        })?;
        self.initialize(startup)
    }

    /// Select both revisions before replacing any live records. A successful
    /// explicit restore uses the same first-write protection as startup.
    pub fn restore_backup(
        &mut self,
        defaults: &str,
        retained: &ApplicationFields,
    ) -> Result<MainStateImport> {
        self.require_idle()?;
        let backup =
            read(&self.path, Slot::Backup)?.ok_or(StoreError::Refused(StoreFault::Changed))?;
        let state = MainStateImport::from_backup(defaults, &backup, retained)?;
        let main = self.current_bytes(None)?;
        self.revision = ObservedRevision::Recovered { main, backup };
        self.epoch = Arc::new(());
        self.launch_owner = Arc::new(());
        self.import_denials(&state);
        Ok(state)
    }

    fn current_bytes(&self, prior: Option<&StoppedRevision>) -> Result<Option<Arc<[u8]>>> {
        let bytes = read(&self.path, Slot::Main)?;
        let current = match prior {
            None => self.matches_observed(bytes.as_deref()),
            Some(proof) => proof.accepts(&self.epoch, bytes.as_deref()),
        };
        need(current, StoreFault::Changed)?;
        Ok(bytes)
    }

    pub fn check_stopped(&self, prior: Option<&StoppedRevision>) -> Result<()> {
        need(self.allows_recovery(prior), StoreFault::Changed)?;
        self.current_bytes(prior).map(|_| ())
    }

    pub fn select_stopped_launch(
        &mut self,
        id: &[u16],
        original: Option<&str>,
        prior: Option<&StoppedRevision>,
    ) -> Result<StoppedRevision> {
        let target = StoppedTarget {
            id: id.to_vec(),
            original: original.map(str::to_owned),
        };
        if let Some(prior) = prior {
            need(*prior.target == target, StoreFault::Changed)?;
        }
        need(self.allows_recovery(prior), StoreFault::Changed)?;
        self.require_observed_launch(id, original)?;
        let before = self.current_bytes(prior)?;
        need(original.is_none() || before.is_some(), StoreFault::Changed)?;
        let next = StoppedRevision {
            epoch: self.epoch.clone(),
            target: Arc::new(target),
            before,
            attempted: Arc::default(),
        };
        self.renew_recovery(&next)?;
        Ok(next)
    }

    /// An already acknowledged retirement only needs proof that the row
    /// remains absent. A new retirement also needs the original file revision.
    pub fn check_launch(&self, id: &[u16], check: DiskLaunch<'_>) -> Result<()> {
        let (bytes, expected) = match check {
            DiskLaunch::Original(row) => (self.current_bytes(None)?, row),
            DiskLaunch::Retired => (read(&self.path, Slot::Main)?, None),
        };
        Self::require_launch(bytes.as_deref(), id, expected)
    }

    pub(super) fn require_observed_launch(&self, id: &[u16], expected: Option<&str>) -> Result<()> {
        self.observed()?;
        need(
            self.denials.observed() && self.denials.row_json(id).as_deref() == expected,
            StoreFault::Changed,
        )
    }

    fn require_launch(bytes: Option<&[u8]>, id: &[u16], expected: Option<&str>) -> Result<()> {
        let Some(bytes) = bytes else {
            return need(expected.is_none(), StoreFault::Changed);
        };
        let mut state =
            super::decode(bytes).map_err(|_| StoreError::Refused(StoreFault::Changed))?;
        let history = launch_history(&mut state).ok_or(StoreError::Refused(StoreFault::Changed))?;
        need(
            history.observed() && history.row_json(id).as_deref() == expected,
            StoreFault::Changed,
        )
    }
}

pub enum DiskLaunch<'a> {
    Original(Option<&'a str>),
    Retired,
}

#[derive(Clone)]
pub struct StoppedRevision {
    epoch: Arc<()>,
    target: Arc<StoppedTarget>,
    before: Option<Arc<[u8]>>,
    attempted: Arc<Reconciliation>,
}

#[derive(PartialEq)]
struct StoppedTarget {
    id: Vec<u16>,
    original: Option<String>,
}

#[derive(Default)]
struct Reconciliation {
    claimed: OnceLock<()>,
    possible: OnceLock<Arc<[u8]>>,
}

impl StoppedRevision {
    pub(super) fn launch(&self, epoch: &Arc<()>) -> Result<(&[u16], Option<&str>)> {
        need(Arc::ptr_eq(epoch, &self.epoch), StoreFault::Changed)?;
        Ok((&self.target.id, self.target.original.as_deref()))
    }

    pub(super) fn same_recovery(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.attempted, &other.attempted)
    }

    fn accepts(&self, epoch: &Arc<()>, disk: Option<&[u8]>) -> bool {
        Arc::ptr_eq(&self.epoch, epoch)
            && (self.before.as_deref() == disk
                || self
                    .attempted
                    .possible
                    .get()
                    .is_some_and(|bytes| Some(bytes.as_ref()) == disk))
    }

    /// A refused publication consumes the claim without authorizing its
    /// proposed bytes as a possible result of an earlier write.
    pub(super) fn reconcile(
        &self,
        epoch: &Arc<()>,
        bytes: &[u8],
        publish: impl FnOnce(Option<&[u8]>) -> Result<()>,
    ) -> Result<()> {
        need(Arc::ptr_eq(&self.epoch, epoch), StoreFault::Changed)?;
        need(self.attempted.claimed.set(()).is_ok(), StoreFault::Changed)?;
        let result = publish(self.before.as_deref());
        if result.is_ok() || result.as_ref().is_err_and(|e| e.is_uncertain()) {
            self.attempted.possible.get_or_init(|| Arc::from(bytes));
        }
        result
    }
}
