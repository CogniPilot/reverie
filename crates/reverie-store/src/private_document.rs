//! Bounded updates of a single document in an already private data directory.
use crate::error::{Result, StoreError, StoreFault, finalized, need};
use crate::private_fs::{self, CloseRole, Directory, Stamp};
use crate::transaction;
use std::{
    fs::File,
    io::ErrorKind,
    path::Path,
    thread,
    time::{Duration, Instant},
};

pub(crate) struct Document<'a> {
    pub(crate) name: &'a str,
    pub(crate) lock: &'a str,
    pub(crate) temporary: &'static str,
    pub(crate) bound: usize,
    pub(crate) stamp: fn(&File) -> Result<Stamp>,
}

pub(crate) struct Snapshot {
    pub(crate) bytes: Vec<u8>,
    stamp: Option<Stamp>,
}

impl Snapshot {
    pub(crate) fn existing(&self) -> Option<&[u8]> {
        self.stamp.as_ref().map(|_| self.bytes.as_slice())
    }

    pub(crate) fn stamp(&self) -> Option<&Stamp> {
        self.stamp.as_ref()
    }
}

pub(crate) enum Edit<T> {
    Keep(T),
    Confirm(T),
    Replace(Vec<u8>, T),
    Remove(T),
}

impl Document<'_> {
    pub(crate) fn load(&self, dir: &Directory) -> Result<Snapshot> {
        let Some(mut file) = dir.read_file(self.name)? else {
            need(dir.stamp(self.name)?.is_none(), StoreFault::Changed)?;
            return Ok(Snapshot {
                bytes: Vec::new(),
                stamp: None,
            });
        };
        let result = (|| {
            let stamp = (self.stamp)(&file)?;
            let bytes = private_fs::read_bounded(&mut file, self.bound)?;
            need(
                (self.stamp)(&file)? == stamp && dir.stamp(self.name)?.as_ref() == Some(&stamp),
                StoreFault::Changed,
            )?;
            Ok(Snapshot {
                bytes,
                stamp: Some(stamp),
            })
        })();
        finalized(result, private_fs::close(file, CloseRole::Data, dir.path()))
    }

    pub(crate) fn read(&self, root: &Path) -> Result<Snapshot> {
        self.read_from(Directory::open(root)?)
    }

    pub(crate) fn read_from(&self, dir: Directory) -> Result<Snapshot> {
        let result = finalized(self.load(&dir), dir.check());
        finalized(result, dir.close())
    }

    pub(crate) fn update<T>(
        &self,
        root: &Path,
        wait: Duration,
        apply: impl FnOnce(&Snapshot) -> Result<Edit<T>>,
    ) -> Result<T> {
        self.update_from(Directory::open(root)?, wait, apply)
    }

    pub(crate) fn update_from<T>(
        &self,
        dir: Directory,
        wait: Duration,
        apply: impl FnOnce(&Snapshot) -> Result<Edit<T>>,
    ) -> Result<T> {
        self.transact(dir, wait, |dir, lock, attempted| {
            self.edit(dir, lock, apply, attempted)
        })
    }

    pub(crate) fn transact<T>(
        &self,
        dir: Directory,
        wait: Duration,
        apply: impl FnOnce(&Directory, &File, &mut bool) -> Result<T>,
    ) -> Result<T> {
        let mut attempted = false;
        let result = self.lock(&dir, wait).and_then(|lock| {
            let edited = apply(&dir, &lock, &mut attempted);
            let checked = finalized(edited, dir.check_lock_named(&lock, self.lock));
            finalized(
                checked,
                private_fs::close(lock, CloseRole::Lock, dir.path()),
            )
        });
        let result = finalized(finalized(result, dir.check()), dir.close());
        if attempted {
            result.map_err(StoreError::uncertain)
        } else {
            result
        }
    }

    fn lock(&self, dir: &Directory, wait: Duration) -> Result<File> {
        let start = Instant::now();
        loop {
            let result = dir.lock_named(self.lock);
            let busy = matches!(&result, Err(StoreError::Io { fault: StoreFault::LockBusy, source })
                if source.kind() == ErrorKind::WouldBlock);
            let remaining = wait.saturating_sub(start.elapsed());
            if !busy || remaining.is_zero() {
                return result;
            }
            thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    }

    fn edit<T>(
        &self,
        dir: &Directory,
        lock: &File,
        apply: impl FnOnce(&Snapshot) -> Result<Edit<T>>,
        attempted: &mut bool,
    ) -> Result<T> {
        let before = self.load(dir)?;
        match apply(&before)? {
            Edit::Keep(value) => Ok(value),
            Edit::Confirm(value) => {
                self.confirm(dir, &before)?;
                Ok(value)
            }
            Edit::Replace(bytes, value) => {
                self.replace(dir, lock, &before, &bytes, attempted)?;
                Ok(value)
            }
            Edit::Remove(value) => {
                self.remove(dir, lock, &before, attempted)?;
                Ok(value)
            }
        }
    }

    pub(crate) fn confirm(&self, dir: &Directory, before: &Snapshot) -> Result<()> {
        dir.sync()?;
        need(dir.stamp(self.name)? == before.stamp, StoreFault::Changed)
    }

    pub(crate) fn remove(
        &self,
        dir: &Directory,
        lock: &File,
        before: &Snapshot,
        attempted: &mut bool,
    ) -> Result<()> {
        dir.check()?;
        dir.check_lock_named(lock, self.lock)?;
        need(
            before.stamp.is_some() && dir.stamp(self.name)? == before.stamp,
            StoreFault::Changed,
        )?;
        *attempted = true;
        dir.unlink_leaf(self.name)?;
        dir.sync()?;
        need(dir.stamp(self.name)?.is_none(), StoreFault::Changed)
    }

    pub(crate) fn replace(
        &self,
        dir: &Directory,
        lock: &File,
        before: &Snapshot,
        bytes: &[u8],
        attempted: &mut bool,
    ) -> Result<()> {
        self.publish(dir, lock, before, bytes, attempted)
            .map(|_| ())
    }

    pub(crate) fn publish(
        &self,
        dir: &Directory,
        lock: &File,
        before: &Snapshot,
        bytes: &[u8],
        attempted: &mut bool,
    ) -> Result<Snapshot> {
        self.publish_checked(dir, lock, before, bytes, attempted, || Ok(()))
    }

    pub(crate) fn publish_checked(
        &self,
        dir: &Directory,
        lock: &File,
        before: &Snapshot,
        bytes: &[u8],
        attempted: &mut bool,
        current: impl FnOnce() -> Result<()>,
    ) -> Result<Snapshot> {
        need(bytes.len() <= self.bound, StoreFault::StoreBound)?;
        let temp = transaction::prepare(dir, bytes, self.bound, self.temporary)?;
        let result = (|| {
            current()?;
            dir.check()?;
            dir.check_lock_named(lock, self.lock)?;
            need(dir.stamp(self.name)? == before.stamp, StoreFault::Changed)?;
            temp.check(dir)?;
            *attempted = true;
            dir.publish_named(&temp.name, self.name, before.stamp.is_none())?;
            dir.sync()?;
            let actual = self.load(dir)?;
            need(
                actual.bytes == bytes && actual.stamp == Some(temp.stamp()?),
                StoreFault::Changed,
            )?;
            Ok(actual)
        })();
        finalized(result, temp.cleanup(dir))
    }
}
