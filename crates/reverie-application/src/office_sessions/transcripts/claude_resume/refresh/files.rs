//! Adjacent staged payloads and reversible publication of one refresh.
use reverie_host::transcript_file::{Identity, TranscriptFile};
use std::{
    fs::{self, DirBuilder, File, OpenOptions, Permissions},
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static STAGE_ID: AtomicU64 = AtomicU64::new(0);

pub(super) struct Stage {
    directory: PathBuf,
}

impl Stage {
    fn beside(destination: &Path) -> io::Result<Self> {
        let serial = STAGE_ID.fetch_add(1, Ordering::Relaxed);
        let name = format!(".reverie-resume-{}-{serial}", std::process::id());
        let directory = parent(destination)?.join(name);
        create_directory(&directory, false)?;
        Ok(Self { directory })
    }

    pub(super) fn file(
        destination: &Path,
        input: impl Read,
        expected: u64,
        permissions: Permissions,
    ) -> io::Result<Self> {
        let stage = Self::beside(destination)?;
        copy_snapshot(&stage.payload(), input, expected, permissions)?;
        sync_path(&stage.directory)?;
        Ok(stage)
    }

    pub(super) fn tree(destination: &Path, source: &Path) -> io::Result<Self> {
        let stage = Self::beside(destination)?;
        copy_entry(source, &stage.payload())?;
        sync_path(&stage.directory)?;
        Ok(stage)
    }

    fn payload(&self) -> PathBuf {
        self.directory.join("payload")
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

fn copy_entry(source: &Path, destination: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    let kind = metadata.file_type();
    if kind.is_symlink() {
        let target = fs::read_link(source)?;
        let target = std::path::absolute(parent(source)?.join(target))?;
        copy_link(&target, destination, kind)?;
    } else if kind.is_dir() {
        create_directory(destination, false)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_entry(&entry.path(), &destination.join(entry.file_name()))?;
        }
        fs::set_permissions(destination, metadata.permissions())?;
        sync_path(destination)?;
    } else if kind.is_file() {
        let mut original = TranscriptFile::open_no_follow(source)?;
        if original.identity != Identity::of(&metadata) || original.length != metadata.len() {
            return Err(changed_source());
        }
        copy_snapshot(
            destination,
            original.snapshot()?,
            metadata.len(),
            metadata.permissions(),
        )?;
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Unsupported transcript sidecar file",
        ));
    }
    let observed = fs::symlink_metadata(source)?;
    if Identity::of(&observed) != Identity::of(&metadata)
        || observed.len() != metadata.len()
        || observed.modified()? != metadata.modified()?
    {
        return Err(changed_source());
    }
    Ok(())
}

fn copy_snapshot(
    destination: &Path,
    mut input: impl Read,
    expected: u64,
    permissions: Permissions,
) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)?;
    if io::copy(&mut input, &mut file)? != expected {
        return Err(changed_source());
    }
    file.set_permissions(permissions)?;
    file.sync_all()
}

fn changed_source() -> io::Error {
    io::Error::other("A transcript refresh source changed while copying")
}

#[cfg(unix)]
fn copy_link(target: &Path, link: &Path, _kind: fs::FileType) -> io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn copy_link(target: &Path, link: &Path, kind: fs::FileType) -> io::Result<()> {
    use std::os::windows::fs::{FileTypeExt, symlink_dir, symlink_file};
    if kind.is_symlink_dir() {
        symlink_dir(target, link)
    } else {
        symlink_file(target, link)
    }
}

#[cfg(not(any(unix, windows)))]
fn copy_link(_target: &Path, _link: &Path, _kind: fs::FileType) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Transcript sidecar links are unsupported",
    ))
}

pub(super) fn parent(path: &Path) -> io::Result<&Path> {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "A transcript path has no parent",
            )
        })
}

pub(super) fn create_private(path: &Path) -> io::Result<()> {
    create_directory(path, true)
}

fn create_directory(path: &Path, recursive: bool) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(recursive);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

fn sync_path(path: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0200_0000); // FILE_FLAG_BACKUP_SEMANTICS allows a directory.
    }
    options.open(path)?.sync_all()
}

fn metadata(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn require_absent(path: &Path) -> io::Result<()> {
    if metadata(path)?.is_some() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "A new target transcript appeared during refresh",
        ));
    }
    Ok(())
}

pub(super) struct Changes {
    stamp: u64,
    undo: Vec<Undo>,
}

impl Changes {
    pub(super) fn new(stamp: u64) -> Self {
        Self {
            stamp,
            undo: Vec::new(),
        }
    }

    pub(super) fn install(&mut self, stage: &Stage, path: &Path) -> io::Result<()> {
        let payload = stage.payload();
        let installed = Identity::of(&fs::symlink_metadata(&payload)?);
        let backup = metadata(path)?
            .map(|previous| self.backup(path, &previous))
            .transpose()?;
        if let Err(error) = fs::rename(&payload, path) {
            return Err(match backup {
                Some(backup) => backup.unwind_unpublished(path, error),
                None => error,
            });
        }
        self.undo.push(Undo {
            destination: path.to_owned(),
            saved: backup.map(|backup| backup.path),
            installed: Some(installed),
        });
        sync_path(parent(path)?)
    }

    pub(super) fn set_aside(&mut self, path: &Path) -> io::Result<()> {
        let backup = self.backup_path(path)?;
        fs::rename(path, &backup)?;
        self.undo.push(Undo {
            destination: path.to_owned(),
            saved: Some(backup),
            installed: None,
        });
        sync_path(parent(path)?)
    }

    fn backup_path(&self, path: &Path) -> io::Result<PathBuf> {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".bak-{}", self.stamp));
        let backup = PathBuf::from(name);
        if metadata(&backup)?.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "A transcript refresh backup already exists",
            ));
        }
        Ok(backup)
    }

    fn backup(&self, path: &Path, previous: &fs::Metadata) -> io::Result<Backup> {
        let backup = self.backup_path(path)?;
        if previous.is_file() {
            if fs::hard_link(path, &backup).is_err() {
                copy_backup(path, &backup, previous.permissions())?;
            }
            return Ok(Backup {
                path: backup,
                moved: false,
            });
        }
        fs::rename(path, &backup)?;
        Ok(Backup {
            path: backup,
            moved: true,
        })
    }

    pub(super) fn rollback(self, error: io::Error) -> io::Error {
        self.undo
            .into_iter()
            .rev()
            .fold(error, |error, undo| combine_errors(error, undo.restore()))
    }
}

fn copy_backup(source: &Path, backup: &Path, permissions: Permissions) -> io::Result<()> {
    let mut source = File::open(source)?;
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(backup)?;
    let copied = io::copy(&mut source, &mut target)
        .and_then(|_| target.set_permissions(permissions))
        .and_then(|_| target.sync_all());
    if let Err(error) = copied {
        drop(target);
        return Err(combine_errors(error, fs::remove_file(backup)));
    }
    Ok(())
}

struct Backup {
    path: PathBuf,
    moved: bool,
}

impl Backup {
    fn unwind_unpublished(self, original: &Path, error: io::Error) -> io::Error {
        let restored = if self.moved {
            fs::rename(&self.path, original)
        } else {
            fs::remove_file(&self.path)
        };
        combine_errors(error, restored.and_then(|()| sync_path(parent(original)?)))
    }
}

struct Undo {
    destination: PathBuf,
    saved: Option<PathBuf>,
    installed: Option<Identity>,
}

impl Undo {
    fn restore(self) -> io::Result<()> {
        let current = metadata(&self.destination)?;
        if current
            .as_ref()
            .is_some_and(|metadata| self.installed != Some(Identity::of(metadata)))
        {
            return Err(io::Error::other(
                "The refresh destination changed before rollback",
            ));
        }
        if current.as_ref().is_some_and(fs::Metadata::is_dir) {
            fs::remove_dir_all(&self.destination)?;
        } else if current.is_some() && self.saved.is_none() {
            fs::remove_file(&self.destination)?;
        }
        if let Some(backup) = self.saved {
            fs::rename(backup, &self.destination)?;
        }
        sync_path(parent(&self.destination)?)
    }
}

fn combine_errors(error: io::Error, undo: io::Result<()>) -> io::Error {
    match undo {
        Ok(()) => error,
        Err(rollback) => io::Error::other(format!(
            "{error}. Transcript refresh rollback failed: {rollback}"
        )),
    }
}
