//! A verified console copy whose long part is done while the console runs.
//!
//! `LiveBase::capture` archives the running console, extracts the archive and
//! reads both back. A settled entry must match the extraction and predate the
//! live settling window. After the console has stopped,
//! `LiveBase::finish` reads again every entry that is new, unsettled or has
//! another stamp. It archives what differs from the verified extraction, applies
//! that archive to the copy and requires it to equal the stopped source.
//! Recently written files are copied provisionally and always read again after
//! the stop.
//!
//! Restoring is: extract `base.tar`, remove the paths of `removed`, extract
//! `delta.tar`. Both archives stay in the private destination.
use super::manifest::{self, Known, Manifest};
use super::{
    Directory, RehearsalRoot, Result, SnapshotError, SnapshotSource, SnapshotTools, admit,
    close_directory, combine, deadline, mounts, require,
};
use crate::native;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
    thread,
    time::Instant,
};

/// What a stop would still have to read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Pending {
    pub entries: u64,
    pub bytes: u64,
}

struct Archive {
    file: File,
    digest: String,
}

pub struct LiveBase {
    tools: SnapshotTools,
    source: SnapshotSource,
    destination: Arc<Directory>,
    copy: Arc<Directory>,
    base: Archive,
    settled: Known,
    restored: Known,
    mounts: mounts::Observed,
}

/// The finished copy. The descriptors are closed; the files stay.
#[derive(Debug)]
pub struct LiveSnapshot {
    pub base: PathBuf,
    pub base_sha256: String,
    pub delta: PathBuf,
    pub delta_sha256: String,
    pub removed: PathBuf,
    pub removed_sha256: String,
    pub manifest_sha256: String,
    pub entries: usize,
    pub regular_bytes: u64,
    pub read_after_stop: usize,
}

impl LiveBase {
    /// The console keeps running. `destination` must be a new private directory.
    pub fn capture(
        tools: &SnapshotTools,
        source: &Path,
        destination: &Path,
        rehearsal: &RehearsalRoot,
        end: Instant,
    ) -> Result<Self> {
        let settled = manifest::SETTLED_SECONDS;
        Self::capture_settling(tools, (source, Some(destination)), rehearsal, settled, end)
    }

    /// Keep the live archives and verified extraction in separate children of
    /// the same pinned private root.
    pub fn capture_on_rehearsal_disk(
        tools: &SnapshotTools,
        source: &Path,
        rehearsal: &RehearsalRoot,
        end: Instant,
    ) -> Result<Self> {
        Self::capture_settling(
            tools,
            (source, None),
            rehearsal,
            manifest::SETTLED_SECONDS,
            end,
        )
    }
    pub(super) fn capture_settling(
        tools: &SnapshotTools,
        (source, destination): (&Path, Option<&Path>),
        rehearsal: &RehearsalRoot,
        settled_seconds: i64,
        end: Instant,
    ) -> Result<Self> {
        deadline(end)?;
        let source = SnapshotSource::observe(source)?;
        let opened = (|| {
            let staged = rehearsal.path().join("snapshot");
            let path = destination.unwrap_or(&staged);
            let mut mounts = admit(&source, path, end)?;
            mounts.include(rehearsal.directory().path())?;
            mounts.disjoint(source.root.path(), rehearsal.directory().path())?;
            let archive = match destination {
                Some(path) => {
                    let archive = Directory::create(path)?;
                    mounts.disjoint(archive.path(), rehearsal.directory().path())?;
                    archive
                }
                None => rehearsal.directory().create_child("snapshot")?,
            };
            let copy = Arc::new(rehearsal.directory().create_child("rehearsal")?);
            mounts.disjoint(archive.path(), copy.path())?;
            rehearsal.directory().check()?;
            mounts.require_current(end)?;
            Ok((mounts, Arc::new(archive), copy))
        })();
        let (mounts, destination, copy) = match opened {
            Ok(opened) => opened,
            Err(error) => return combine(Err(error), close_directory(source.root)),
        };
        let held = (tools, &source, &destination, &copy);
        match Self::fill(held, settled_seconds, end) {
            Ok((base, settled, restored)) => Ok(Self {
                tools: tools.clone(),
                source,
                destination,
                copy,
                base,
                settled,
                restored,
                mounts,
            }),
            Err(error) => {
                let closed = combine(close_directory(copy), close_directory(destination));
                combine(combine(Err(error), closed), close_directory(source.root))
            }
        }
    }
    fn fill(
        (tools, source, destination, copy): (
            &SnapshotTools,
            &SnapshotSource,
            &Arc<Directory>,
            &Arc<Directory>,
        ),
        settled_seconds: i64,
        end: Instant,
    ) -> Result<(Archive, Known, Known)> {
        let (seen, cutoff) =
            Manifest::capture_live(&source.root, destination, &tools.0, settled_seconds, end)?;
        let file = destination.create_file("base.tar")?;
        let listed: Vec<&Path> = seen.paths().collect();
        tools
            .0
            .create_listed(&source.root, destination, &file, &listed, end, true)?;
        let base = seal(file, destination, end)?;
        tools.0.extract(copy, destination, &base.file, end)?;
        let restored = Manifest::capture(copy, destination, &tools.0, end)?;
        Ok((base, seen.settled(&restored, cutoff), restored.known()))
    }
    /// What `finish` would read if the console stopped now. This changes
    /// nothing and reads no content.
    pub fn pending(&self, end: Instant) -> Result<Pending> {
        let mut pending = Pending::default();
        let mut open = vec![PathBuf::from("console")];
        while let Some(relative) = open.pop() {
            deadline(end)?;
            self.count(relative, &mut pending, &mut open)?;
        }
        Ok(pending)
    }
    fn count(
        &self,
        relative: PathBuf,
        pending: &mut Pending,
        open: &mut Vec<PathBuf>,
    ) -> Result<()> {
        let path = self.source.root.fd_path().join(&relative);
        let info = match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            info => info?,
        };
        let known = self.settled.get(&relative);
        if !known.is_some_and(|entry| entry.unchanged(&native::Stamp::of(&info))) {
            pending.entries += 1;
            let bytes = if info.is_file() { info.len() } else { 0 };
            pending.bytes = pending.bytes.saturating_add(bytes);
        }
        if info.is_dir() {
            let names = fs::read_dir(&path).into_iter().flatten().flatten();
            open.extend(names.map(|entry| relative.join(entry.file_name())));
        }
        Ok(())
    }
    /// The console is stopped, and stays so until this returns.
    pub fn finish(self, end: Instant) -> Result<LiveSnapshot> {
        let result = self.complete(end);
        combine(result, self.close())
    }
    pub fn close(self) -> Result<()> {
        let base = native::close(self.base.file).map_err(SnapshotError::from);
        let copy = close_directory(self.copy);
        let destination = close_directory(self.destination);
        let source = close_directory(self.source.root);
        combine(combine(base, copy), combine(destination, source))
    }
    fn complete(&self, end: Instant) -> Result<LiveSnapshot> {
        self.mounts.require_current(end)?;
        let stopped = self.source_manifest(&self.settled, end)?;
        let changed = stopped.delta_paths(&self.restored);
        let removed = self.withdraw(&stopped, &changed, end)?;
        // Writing an entry changes the times of its directory in the copy, so
        // every directory above a changed entry is written again as well.
        let listed: BTreeSet<&Path> = changed
            .iter()
            .flat_map(|path| path.ancestors())
            .filter(|path| !path.as_os_str().is_empty())
            .collect();
        let listed: Vec<&Path> = listed.into_iter().collect();
        let file = self.destination.create_file("delta.tar")?;
        self.tools.0.create_listed(
            &self.source.root,
            &self.destination,
            &file,
            &listed,
            end,
            false,
        )?;
        let snapshot = self
            .verify_delta(&stopped, &file, end)
            .map(|delta_sha256| LiveSnapshot {
                base: self.destination.path().join("base.tar"),
                base_sha256: self.base.digest.clone(),
                delta: self.destination.path().join("delta.tar"),
                delta_sha256,
                removed: self.destination.path().join("removed"),
                removed_sha256: removed,
                manifest_sha256: stopped.digest(),
                entries: stopped.entry_count(),
                regular_bytes: stopped.regular_bytes(),
                read_after_stop: stopped.changed(&self.settled).count(),
            });
        combine(snapshot, native::close(file).map_err(Into::into))
    }
    fn source_manifest(&self, known: &Known, end: Instant) -> Result<Manifest> {
        Manifest::capture_reusing(
            &self.source.root,
            &self.destination,
            &self.tools.0,
            Some(known),
            end,
        )
    }
    fn verify_delta(&self, stopped: &Manifest, file: &File, end: Instant) -> Result<String> {
        self.destination.check_file("delta.tar", file)?;
        let written = native::Stamp::of(&file.metadata()?);
        let digest = thread::scope(|scope| {
            let seal = thread::Builder::new()
                .name("reverie-delta-seal".into())
                .spawn_scoped(scope, || seal_bytes(file, &self.destination, end))?;
            let restored = self.verify_extraction(stopped, file, end);
            let digest = seal
                .join()
                .unwrap_or_else(|_| Err(SnapshotError::refused("SNAPSHOT_DELTA_SEAL_UNCONFIRMED")));
            combine(digest, restored)
        })?;
        self.verify_source(stopped, end)?;
        self.destination.check_file("delta.tar", file)?;
        require(
            native::Stamp::of(&file.metadata()?) == written,
            "SNAPSHOT_DELTA_CHANGED",
        )?;
        Ok(digest)
    }
    fn verify_extraction(&self, stopped: &Manifest, delta: &File, end: Instant) -> Result<()> {
        self.tools
            .0
            .extract(&self.copy, &self.destination, delta, end)?;
        let restored = Manifest::capture_reusing(
            &self.copy,
            &self.destination,
            &self.tools.0,
            Some(&self.restored),
            end,
        )?;
        require(
            stopped.same_restored(&restored),
            "SNAPSHOT_RESTORE_MISMATCH",
        )
    }
    fn verify_source(&self, stopped: &Manifest, end: Instant) -> Result<()> {
        let after = self.source_manifest(&stopped.known(), end)?;
        require(stopped.same_source(&after), "SNAPSHOT_SOURCE_CHANGED")?;
        self.mounts.require_current(end)?;
        self.destination.check_file("base.tar", &self.base.file)?;
        self.copy.sync()?;
        self.destination.sync()
    }
    /// Take out of the extracted copy what the source no longer has and every
    /// changed file, so that applying the delta cannot write through an old
    /// hard link or into an entry of another type. The removed paths are kept.
    fn withdraw(
        &self,
        stopped: &Manifest,
        changed: &BTreeSet<&Path>,
        end: Instant,
    ) -> Result<String> {
        let present: BTreeSet<&Path> = stopped.paths().collect();
        let mut list = self.destination.create_file("removed")?;
        // Deepest first, so that a directory is empty when its turn comes.
        for path in self.restored.keys().rev() {
            deadline(end)?;
            let copy = self.copy.fd_path().join(path);
            let directory = fs::symlink_metadata(&copy)?.is_dir();
            let gone = !present.contains(path.as_path());
            let replaced =
                changed.contains(path.as_path()) && !(directory && stopped.is_directory(path));
            if !gone && !replaced {
                continue;
            }
            if directory {
                fs::remove_dir(&copy)?;
            } else {
                fs::remove_file(&copy)?;
            }
            list.write_all(path.as_os_str().as_bytes())?;
            list.write_all(&[0])?;
        }
        let sealed = seal(list, &self.destination, end)?;
        combine(
            Ok(sealed.digest),
            native::close(sealed.file).map_err(Into::into),
        )
    }
}

fn seal(file: File, directory: &Directory, end: Instant) -> Result<Archive> {
    match seal_bytes(&file, directory, end) {
        Ok(digest) => Ok(Archive { file, digest }),
        Err(error) => combine(Err(error), native::close(file).map_err(Into::into)),
    }
}

fn seal_bytes(file: &File, directory: &Directory, end: Instant) -> Result<String> {
    deadline(end)?;
    file.sync_all()?;
    directory.sync()?;
    manifest::file_digest(file, end)
}
