use super::{Archive, Directory, Week, directory::Identity, poisoned};
use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};
use serde::Serialize;
use std::{
    ffi::OsString,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum IssueKind {
    AlreadyPacked,
    Mismatch,
    Changed,
    RecoveryPending,
}

#[derive(Serialize)]
pub struct SweepIssue {
    file: String,
    kind: IssueKind,
}

#[derive(Default, Serialize)]
pub struct SweepReport {
    packed: Vec<String>,
    issues: Vec<SweepIssue>,
    deferred: bool,
}

impl Archive {
    pub fn sweep(&self, day: &str, week: &Week) -> io::Result<SweepReport> {
        let mut last_day = self.swept_on.lock().map_err(|_| poisoned())?;
        let mut report = SweepReport::default();
        if self.recovery_pending() {
            report.deferred = true;
            return Ok(report);
        }
        if last_day.as_deref() == Some(day) {
            return Ok(report);
        }
        let entries = Directory::open_shared(&self.root)?
            .map(|dir| dir.entries(true))
            .transpose()?
            .unwrap_or_default();
        for entry in entries.into_iter().take_while(|entry| &entry.week < week) {
            let file = entry.name();
            match pack(self, &file, compress)? {
                None => report.packed.push(file),
                Some(IssueKind::RecoveryPending) => {
                    report.deferred = true;
                    return Ok(report);
                }
                Some(kind) => report.issues.push(SweepIssue { file, kind }),
            }
        }
        *last_day = Some(day.to_owned());
        Ok(report)
    }
}

#[derive(PartialEq, Eq)]
struct Generation {
    identity: Identity,
    len: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Generation {
    fn from(metadata: &Metadata) -> Self {
        Self {
            identity: Identity::from(metadata),
            len: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

struct Plain {
    file: File,
    generation: Generation,
    root: Identity,
}

impl Plain {
    fn read(root: &Path, plain: &Path) -> io::Result<Option<Self>> {
        let Some(dir) = Directory::open_shared(root)? else {
            return Ok(None);
        };
        let meta = match fs::symlink_metadata(plain) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !meta.is_file() {
            return Err(io::Error::other(
                "Chat archive sweep requires a regular plain file",
            ));
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(plain)?;
        let generation = Generation::from(&meta);
        if generation != Generation::from(&file.metadata()?) {
            return Ok(None);
        }
        Ok(Some(Self {
            file,
            generation,
            root: dir.identity(),
        }))
    }
}

pub(super) fn pack(
    archive: &Archive,
    name: &str,
    compress: impl FnOnce(&mut File, u64, &mut File) -> io::Result<()>,
) -> io::Result<Option<IssueKind>> {
    let root = &archive.root;
    let path = root.join(name);
    let mut target = OsString::from(name);
    target.push(".gz");
    let target = root.join(target);
    if exists(&target)? {
        return Ok(Some(IssueKind::AlreadyPacked));
    }
    let Some(mut plain) = Plain::read(root, &path)? else {
        return Ok(Some(IssueKind::Changed));
    };
    let mut staged = Staged::new(root, plain.root)?;
    compress(&mut plain.file, plain.generation.len, &mut staged.file)?;
    staged.file.sync_all()?;
    if !same_bytes(&mut plain.file, plain.generation.len, &mut staged.file) {
        return Ok(Some(IssueKind::Mismatch));
    }
    publish(archive, &path, &target, &plain, &staged)
}

fn publish(
    archive: &Archive,
    path: &Path,
    target: &Path,
    plain: &Plain,
    staged: &Staged,
) -> io::Result<Option<IssueKind>> {
    let dir = Directory::open_exclusive(&archive.root)?;
    if archive.recovery_pending() {
        return Ok(Some(IssueKind::RecoveryPending));
    }
    if dir.identity() != plain.root
        || !matches!(fs::symlink_metadata(path), Ok(metadata) if Generation::from(&metadata) == plain.generation)
    {
        return Ok(Some(IssueKind::Changed));
    }
    staged.check()?;
    match fs::hard_link(&staged.path, target) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            return Ok(Some(IssueKind::AlreadyPacked));
        }
        Err(error) => return Err(error),
    }
    // The compressed name must survive a crash before the plain name can go.
    dir.sync()?;
    fs::remove_file(path)?;
    dir.sync()?;
    dir.check_current()?;
    Ok(None)
}

pub(super) fn compress(source: &mut File, len: u64, output: &mut File) -> io::Result<()> {
    let mut gzip = GzEncoder::new(output, Compression::default());
    io::copy(&mut source.take(len), &mut gzip)?;
    gzip.finish()?;
    Ok(())
}

fn same_bytes(original: &mut File, len: u64, staged: &mut File) -> bool {
    if original.rewind().is_err() || staged.rewind().is_err() {
        return false;
    }
    equal_readers(
        BufReader::new(original.take(len)),
        BufReader::new(MultiGzDecoder::new(staged)),
    )
    .unwrap_or(false)
}

fn equal_readers(mut left: impl BufRead, mut right: impl BufRead) -> io::Result<bool> {
    loop {
        let a = left.fill_buf()?;
        let b = right.fill_buf()?;
        let len = a.len().min(b.len());
        if len == 0 {
            return Ok(a.is_empty() && b.is_empty());
        }
        if a[..len] != b[..len] {
            return Ok(false);
        }
        left.consume(len);
        right.consume(len);
    }
}

struct Staged {
    path: PathBuf,
    file: File,
    identity: Identity,
}

impl Staged {
    fn new(root: &Path, expected: Identity) -> io::Result<Self> {
        if Identity::from(&fs::metadata(root)?) != expected {
            return Err(io::Error::other(
                "Chat archive directory changed during packing",
            ));
        }
        let uuid = crate::private_fs::random_uuid().map_err(io::Error::other)?;
        let path = root.join(format!(".chat-archive-{uuid}.tmp"));
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let identity = Identity::from(&file.metadata()?);
        Ok(Self {
            path,
            file,
            identity,
        })
    }

    fn check(&self) -> io::Result<()> {
        if Identity::from(&fs::symlink_metadata(&self.path)?) != self.identity {
            return Err(io::Error::other(
                "Chat archive staging file changed during packing",
            ));
        }
        Ok(())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if self.check().is_ok() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}
