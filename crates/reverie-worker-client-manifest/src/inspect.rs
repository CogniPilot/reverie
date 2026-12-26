//! Read the selected immutable capsule through pinned directory descriptors.
use super::{
    Error, MAX_FILE_BYTES, MAX_MANIFEST_BYTES, Manifest, READBACK_PURPOSE, Readback, valid_digest,
};
use nix::fcntl::{OFlag, open, openat};
use nix::sys::stat::Mode;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

const DIRECTORY: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_DIRECTORY)
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_CLOEXEC);
const ARTIFACT: OFlag = OFlag::O_RDONLY
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_NONBLOCK)
    .union(OFlag::O_CLOEXEC);

#[derive(Clone, Copy, Eq, PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    mode: u32,
    uid: u32,
    gid: u32,
    links: u64,
    bytes: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<Metadata> for Stamp {
    fn from(metadata: Metadata) -> Self {
        Self {
            dev: metadata.dev(),
            ino: metadata.ino(),
            mode: metadata.mode(),
            uid: metadata.uid(),
            gid: metadata.gid(),
            links: metadata.nlink(),
            bytes: metadata.len(),
            modified: (metadata.mtime(), metadata.mtime_nsec()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}

struct Directory {
    path: PathBuf,
    file: File,
    stamp: Stamp,
}

impl Directory {
    fn new(path: PathBuf, file: File, uid: Option<u32>) -> Result<Self, Error> {
        let metadata = file.metadata().map_err(|_| Error::DirectoryCustody)?;
        if !metadata.is_dir()
            || metadata.mode() & 0o777 != 0o555
            || uid.is_some_and(|owner| owner != metadata.uid())
        {
            return Err(Error::DirectoryCustody);
        }
        let directory = Self {
            path,
            file,
            stamp: metadata.into(),
        };
        directory.current()?;
        Ok(directory)
    }

    fn current(&self) -> Result<(), Error> {
        if Stamp::from(self.file.metadata().map_err(|_| Error::FileChanged)?) != self.stamp
            || Stamp::from(fs::symlink_metadata(&self.path).map_err(|_| Error::FileChanged)?)
                != self.stamp
        {
            return Err(Error::FileChanged);
        }
        Ok(())
    }

    fn child(&self, name: &str) -> Result<Self, Error> {
        let path = self.path.join(name);
        let open = openat(&self.file, name, DIRECTORY, Mode::empty())
            .map_err(|_| Error::DirectoryCustody)?;
        Self::new(path, File::from(open), Some(self.stamp.uid))
    }
}

/// Actual protected file evidence. The installed callers enforce root ownership.
pub struct Observation {
    root: Directory,
    digest: String,
    entry: String,
    files: u16,
    node: Stamp,
}

impl Observation {
    pub fn require_installed(&self) -> Result<(), Error> {
        if self.root.stamp.uid != 0 || self.root.path != Path::new(super::PREFIX) {
            return Err(Error::DirectoryCustody);
        }
        for parent in self.root.path.ancestors().skip(1) {
            let metadata = fs::symlink_metadata(parent).map_err(|_| Error::DirectoryCustody)?;
            if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
                return Err(Error::DirectoryCustody);
            }
        }
        self.current()
    }

    pub fn current(&self) -> Result<(), Error> {
        self.root.current()?;
        let path = self.root.path.join("bin/node");
        if !canonical(&path)
            || Stamp::from(fs::symlink_metadata(path).map_err(|_| Error::FileChanged)?) != self.node
        {
            return Err(Error::PathChanged);
        }
        Ok(())
    }

    pub fn readback(&self, node_major: u8) -> Readback {
        Readback {
            version: 1,
            purpose: READBACK_PURPOSE.into(),
            manifest_digest: self.digest.clone(),
            entry_sha256: self.entry.clone(),
            files_checked: self.files,
            node_major,
            owner_uid: self.root.stamp.uid,
        }
    }
}

pub fn inspect(path: &Path, digest: &str) -> Result<Observation, Error> {
    if !valid_digest(digest) {
        return Err(Error::Digest);
    }
    if !canonical(path) {
        return Err(Error::PathChanged);
    }
    let file = open(path, DIRECTORY, Mode::empty()).map_err(|_| Error::DirectoryCustody)?;
    let root = Directory::new(path.to_owned(), File::from(file), None)?;
    let manifest = read_manifest(&root, digest)?;
    let mut node = None;
    let mut entry = None;
    for expected in manifest.files() {
        let seen = fingerprint(&root, &expected.path, expected.mode, MAX_FILE_BYTES, |_| {})?;
        if seen.hash != expected.sha256 || seen.stamp.bytes != expected.bytes {
            return Err(Error::ArtifactDiffers);
        }
        match expected.path.as_str() {
            "bin/node" => node = Some(seen.stamp),
            "bin/reverie" => entry = Some(seen.hash),
            _ => (),
        }
    }
    root.current()?;
    Ok(Observation {
        root,
        digest: digest.to_owned(),
        entry: entry.ok_or(Error::ManifestCanonical)?,
        files: u16::try_from(manifest.files().len()).map_err(|_| Error::ManifestCanonical)?,
        node: node.ok_or(Error::ManifestCanonical)?,
    })
}

fn read_manifest(root: &Directory, digest: &str) -> Result<Manifest, Error> {
    let mut manifest = Vec::new();
    let seen = fingerprint(
        root,
        "manifest.json",
        0o444,
        MAX_MANIFEST_BYTES as u64,
        |chunk| manifest.extend_from_slice(chunk),
    )?;
    if seen.hash != digest {
        return Err(Error::ManifestDiffers);
    }
    Manifest::parse(&manifest)
}

struct Fingerprint {
    stamp: Stamp,
    hash: String,
}

fn fingerprint(
    root: &Directory,
    relative: &str,
    mode: u32,
    limit: u64,
    visit: impl FnMut(&[u8]),
) -> Result<Fingerprint, Error> {
    let mut components = relative.split('/').peekable();
    let mut directories = Vec::new();
    root.current()?;
    let name = loop {
        let part = components.next().ok_or(Error::ManifestCanonical)?;
        if components.peek().is_none() {
            break part;
        }
        directories.push(directories.last().unwrap_or(root).child(part)?);
    };
    let parent = directories.last().unwrap_or(root);
    let path = parent.path.join(name);
    if !canonical(&path) {
        return Err(Error::PathChanged);
    }
    let file =
        openat(&parent.file, name, ARTIFACT, Mode::empty()).map_err(|_| Error::FileUnavailable)?;
    let seen = read(File::from(file), &path, root.stamp.uid, mode, limit, visit)?;
    directories.iter().try_for_each(Directory::current)?;
    root.current()?;
    Ok(seen)
}

fn read(
    file: File,
    path: &Path,
    uid: u32,
    mode: u32,
    limit: u64,
    mut visit: impl FnMut(&[u8]),
) -> Result<Fingerprint, Error> {
    let metadata = file.metadata().map_err(|_| Error::FileUnavailable)?;
    let stamp = Stamp::from(metadata.clone());
    if !metadata.is_file()
        || stamp.links < 1
        || stamp.uid != uid
        || stamp.mode & 0o777 != mode
        || !same_named(path, stamp)
    {
        return Err(Error::FileCustody);
    }
    if stamp.bytes > limit {
        return Err(Error::FileBound);
    }
    let mut reader = (&file).take(stamp.bytes + 1);
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 65_536];
    let mut total = 0;
    loop {
        let bytes = reader
            .read(&mut buffer)
            .map_err(|_| Error::FileUnavailable)?;
        if bytes == 0 {
            break;
        }
        total += bytes as u64;
        if total > stamp.bytes {
            return Err(Error::FileChanged);
        }
        hasher.update(&buffer[..bytes]);
        visit(&buffer[..bytes]);
    }
    if total != stamp.bytes
        || Stamp::from(file.metadata().map_err(|_| Error::FileChanged)?) != stamp
        || !same_named(path, stamp)
    {
        return Err(Error::FileChanged);
    }
    Ok(Fingerprint {
        stamp,
        hash: format!("{:x}", hasher.finalize()),
    })
}

fn same_named(path: &Path, stamp: Stamp) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| Stamp::from(metadata) == stamp)
}

fn canonical(path: &Path) -> bool {
    fs::canonicalize(path).is_ok_and(|actual| actual.as_os_str() == path.as_os_str())
}

#[cfg(test)]
mod tests;
