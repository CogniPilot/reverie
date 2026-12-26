//! Durable notice dispositions shared by the paired and standalone Office.
mod digest;
mod model;
#[cfg(test)]
mod tests;

use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_document::Document,
    private_fs::{Directory, Stamp, owned_stamp},
};
pub(crate) use digest::source_digest;
pub(crate) use model::Reference;
pub use model::{Disposition, Recipient, Record, Snapshot};
use std::{
    fs::File,
    path::{Path, PathBuf},
    time::Duration,
};

const NAME: &str = "chat-notice-state.json";

struct NoticeFile {
    root: PathBuf,
    name: String,
    lock: String,
}

impl NoticeFile {
    fn from_path(path: &Path) -> Result<Self> {
        let (Some(root), Some(name)) = (
            path.parent(),
            path.file_name().and_then(|name| name.to_str()),
        ) else {
            return Err(StoreError::Refused(StoreFault::InvalidPath));
        };
        need(root.is_absolute(), StoreFault::InvalidPath)?;
        Ok(Self {
            root: root.to_owned(),
            name: name.to_owned(),
            lock: format!(".{name}.lock"),
        })
    }

    fn document(&self) -> Document<'_> {
        Document {
            name: &self.name,
            lock: &self.lock,
            temporary: ".notice-",
            bound: model::MAX_BYTES,
            stamp: notice_stamp,
        }
    }

    fn read(&self) -> Result<Snapshot> {
        Ok(self.observe()?.state)
    }

    fn observe(&self) -> Result<Observation> {
        let snapshot = self
            .document()
            .read_from(Directory::open_owner_writable(&self.root)?)?;
        Ok(Observation {
            state: Snapshot::parse(snapshot.existing())?,
            stamp: snapshot.stamp().cloned(),
        })
    }

    fn commit(
        &self,
        record: Record,
        mut current: impl FnMut() -> bool,
        unreadable: &mut bool,
    ) -> Result<(Snapshot, Record)> {
        let document = self.document();
        let directory = Directory::open_owner_writable(&self.root)?;
        document.transact(directory, Duration::ZERO, |dir, lock, attempted| {
            let (before, mut state) = (|| {
                let before = document.load(dir)?;
                let state = Snapshot::parse(before.existing())?;
                Ok((before, state))
            })()
            .inspect_err(|_: &StoreError| *unreadable = true)?;
            need(current(), StoreFault::Changed)?;
            if let Some(existing) = state.duplicate(&record) {
                return Ok((state, existing));
            }
            let bytes = state.appended(&record)?;
            document.publish_checked(dir, lock, &before, &bytes, attempted, || {
                need(current(), StoreFault::Changed)
            })?;
            state.push(record.clone());
            Ok((state, record))
        })
    }
}

fn notice_stamp(file: &File) -> Result<Stamp> {
    let stamp = owned_stamp(file)?;
    need(stamp.allows_owner_append(), StoreFault::PrivateFile)?;
    Ok(stamp)
}

pub fn installed_snapshot(root: &Path) -> Result<Snapshot> {
    NoticeFile::from_path(&root.join(NAME))?.read()
}

pub(crate) struct Observation {
    pub(crate) state: Snapshot,
    stamp: Option<Stamp>,
}

pub(crate) fn observe_installed(root: &Path) -> Result<Observation> {
    NoticeFile::from_path(&root.join(NAME))?.observe()
}

impl Observation {
    pub(crate) fn is_current(&self, root: &Path) -> bool {
        (|| {
            let dir = Directory::open_owner_writable(root)?;
            let stamp = dir.stamp(NAME)?;
            dir.close()?;
            Ok::<_, StoreError>(stamp == self.stamp)
        })()
        .unwrap_or(false)
    }
}

pub(crate) fn commit_installed(
    root: &Path,
    record: Record,
    current: impl FnMut() -> bool,
) -> Result<Record> {
    record.check()?;
    let mut unreadable = false;
    NoticeFile::from_path(&root.join(NAME))?
        .commit(record, current, &mut unreadable)
        .map(|(_, saved)| saved)
}

pub struct Journal {
    file: Option<NoticeFile>,
    state: Option<Snapshot>,
}

impl Journal {
    pub fn open(path: Option<&Path>) -> Result<Self> {
        let file = path.map(NoticeFile::from_path).transpose()?;
        let state = match &file {
            Some(file) => file.read().ok(),
            None => Some(Snapshot::default()),
        };
        Ok(Self { file, state })
    }

    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.state.as_ref()
    }

    pub fn commit(&mut self, record: Record, mut current: impl FnMut() -> bool) -> Result<Record> {
        let state = self
            .state
            .as_mut()
            .ok_or(StoreError::Refused(StoreFault::Changed))?;
        record.check()?;
        let Some(file) = &self.file else {
            need(current(), StoreFault::Changed)?;
            return state.commit_memory(record);
        };
        let mut unreadable = false;
        match file.commit(record, current, &mut unreadable) {
            Ok((snapshot, saved)) => {
                self.state = Some(snapshot);
                Ok(saved)
            }
            Err(error) if unreadable || error.is_uncertain() => {
                self.state = None;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }
}

impl Snapshot {
    fn commit_memory(&mut self, record: Record) -> Result<Record> {
        if let Some(existing) = self.duplicate(&record) {
            return Ok(existing);
        }
        self.appended(&record)?;
        self.push(record.clone());
        Ok(record)
    }
}
