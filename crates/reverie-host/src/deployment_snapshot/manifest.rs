use super::{Result, SnapshotError, deadline, directory::Directory, process::Tools, require};
use crate::native;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, MetadataExt},
        },
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

pub(super) const MAX_ENTRIES: usize = 200_000;
pub(super) const MAX_DEPTH: usize = 128;
const MAX_MANIFEST_BYTES: usize = 64 << 20;
#[derive(Clone, Debug, Eq, PartialEq)]
enum Content {
    Directory,
    Regular(String),
    Symlink(Vec<u8>),
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Entry {
    relative: PathBuf,
    content: Content,
    mode: u32,
    uid: u32,
    gid: u32,
    size: u64,
    mtime: (i64, i64),
    attrs: Vec<u8>,
    acl: Vec<u8>,
    hardlink: Option<PathBuf>,
    source: native::Stamp,
    inode: (u64, u64),
    links: u64,
}
impl Entry {
    pub(super) fn unchanged(&self, stamp: &native::Stamp) -> bool {
        self.source == *stamp
    }
    fn same_restored(&self, other: &Self) -> bool {
        self.same_copy(other) && self.hardlink == other.hardlink
    }
    fn same_copy(&self, other: &Self) -> bool {
        self.relative == other.relative
            && self.content == other.content
            && self.mode == other.mode
            && self.uid == other.uid
            && self.gid == other.gid
            && self.size == other.size
            && self.mtime == other.mtime
            && self.attrs == other.attrs
            && self.acl == other.acl
    }
}
pub(super) struct Manifest {
    entries: Vec<Entry>,
    bytes: u64,
    attribute_bytes: usize,
}
/// Entries observed earlier, by path. An entry is taken over only while its
/// whole stamp, change time included, is still the one it was read under.
pub(super) type Known = BTreeMap<PathBuf, Entry>;
/// A file written less than this before a live read is read again after the
/// stop: a page that a writer has mapped can change without a new change time
/// until it is written back.
pub(super) const SETTLED_SECONDS: i64 = 900;
/// One walk of the console.
struct Scan<'a> {
    output: &'a Arc<Directory>,
    tools: &'a Tools,
    end: Instant,
    known: Option<&'a Known>,
    /// The console still runs: an entry that changes or goes away meanwhile is
    /// left out instead of refusing the walk.
    live: bool,
}
impl Scan<'_> {
    fn tolerates(&self, error: &SnapshotError) -> bool {
        self.live
            && match error.code() {
                "SNAPSHOT_SOURCE_CHANGED"
                | "SNAPSHOT_DIRECTORY_CHANGED"
                | "SNAPSHOT_UNSUPPORTED_FILE_TYPE"
                | "SNAPSHOT_ATTRIBUTE_AMBIGUOUS"
                | "SNAPSHOT_GETFATTR"
                | "SNAPSHOT_GETFACL" => Instant::now() < self.end,
                "SNAPSHOT_IO" => std::error::Error::source(error)
                    .and_then(|cause| cause.downcast_ref::<std::io::Error>())
                    .is_some_and(|cause| cause.kind() == std::io::ErrorKind::NotFound),
                _ => false,
            }
    }
    fn known(&self, relative: &Path, stamp: &native::Stamp) -> Option<&Entry> {
        self.known?
            .get(relative)
            .filter(|entry| entry.source == *stamp)
    }
}
impl Manifest {
    pub(super) fn capture(
        root: &Arc<Directory>,
        output: &Arc<Directory>,
        tools: &Tools,
        end: Instant,
    ) -> Result<Self> {
        Self::capture_reusing(root, output, tools, None, end)
    }
    /// As `capture`, but an entry whose stamp is unchanged keeps what `known`
    /// read of it, so that only changed entries are read again.
    pub(super) fn capture_reusing(
        root: &Arc<Directory>,
        output: &Arc<Directory>,
        tools: &Tools,
        known: Option<&Known>,
        end: Instant,
    ) -> Result<Self> {
        let mut manifest = Self::scan(
            root,
            &Scan {
                output,
                tools,
                end,
                known,
                live: false,
            },
        )?;
        manifest.hardlinks()?;
        root.check()?;
        Ok(manifest)
    }
    /// What can be read of a console that still runs. It is never a complete
    /// manifest: entries in motion are missing from it.
    pub(super) fn capture_live(
        root: &Arc<Directory>,
        output: &Arc<Directory>,
        tools: &Tools,
        settled_seconds: i64,
        end: Instant,
    ) -> Result<(Self, i64)> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| SnapshotError::refused("SNAPSHOT_CLOCK"))?
            .as_secs();
        let settled = i64::try_from(now)
            .ok()
            .and_then(|now| now.checked_sub(settled_seconds))
            .ok_or_else(|| SnapshotError::refused("SNAPSHOT_CLOCK"))?;
        let manifest = Self::scan(
            root,
            &Scan {
                output,
                tools,
                end,
                known: None,
                live: true,
            },
        )?;
        Ok((manifest, settled))
    }
    fn scan(root: &Arc<Directory>, scan: &Scan<'_>) -> Result<Self> {
        root.check()?;
        let mut manifest = Self {
            entries: Vec::new(),
            bytes: 0,
            attribute_bytes: 0,
        };
        manifest.walk(root, Path::new("console"), scan)?;
        manifest.entries.sort_by(|a, b| a.relative.cmp(&b.relative));
        root.check()?;
        Ok(manifest)
    }
    /// The entries of this live manifest that the restored copy holds exactly.
    pub(super) fn settled(&self, restored: &Self, cutoff: i64) -> Known {
        let copies: BTreeMap<&Path, &Entry> = restored
            .entries
            .iter()
            .map(|entry| (entry.relative.as_path(), entry))
            .collect();
        self.entries
            .iter()
            .filter(|entry| {
                !matches!(entry.content, Content::Regular(_)) || !entry.source.changed_after(cutoff)
            })
            .filter(|entry| {
                copies
                    .get(entry.relative.as_path())
                    .is_some_and(|copy| entry.same_copy(copy))
            })
            .map(|entry| (entry.relative.clone(), entry.clone()))
            .collect()
    }
    pub(super) fn known(&self) -> Known {
        self.entries
            .iter()
            .map(|entry| (entry.relative.clone(), entry.clone()))
            .collect()
    }
    pub(super) fn paths(&self) -> impl Iterator<Item = &Path> {
        self.entries.iter().map(|entry| entry.relative.as_path())
    }
    pub(super) fn is_directory(&self, path: &Path) -> bool {
        self.entry_at(path)
            .is_some_and(|entry| matches!(entry.content, Content::Directory))
    }
    fn entry_at(&self, path: &Path) -> Option<&Entry> {
        self.entries
            .binary_search_by(|entry| entry.relative.as_path().cmp(path))
            .ok()
            .map(|index| &self.entries[index])
    }

    /// Rewrite any entry whose stopped contents or metadata differ from the base.
    pub(super) fn delta_paths<'a>(&'a self, restored: &'a Known) -> BTreeSet<&'a Path> {
        let mut paths = BTreeSet::new();
        let mut links = BTreeSet::new();
        for entry in &self.entries {
            if restored
                .get(&entry.relative)
                .is_none_or(|copy| !entry.same_restored(copy))
            {
                paths.insert(entry.relative.as_path());
                links.extend(entry.hardlink.as_deref());
            }
        }
        // Include a whole stopped link group if any member must be rewritten.
        // A tar containing only a new alias would otherwise create a new inode.
        paths.extend(
            self.entries
                .iter()
                .filter(|entry| {
                    entry
                        .hardlink
                        .as_deref()
                        .is_some_and(|key| links.contains(key))
                })
                .map(|entry| entry.relative.as_path()),
        );
        // Applying the removal list changes directory times in the base.
        for path in restored.keys().filter(|path| self.entry_at(path).is_none()) {
            paths.extend(
                path.ancestors()
                    .skip(1)
                    .filter(|parent| self.is_directory(parent)),
            );
        }
        paths
    }
    /// Entries that were read for this manifest instead of taken from `known`.
    pub(super) fn changed<'a>(&'a self, known: &'a Known) -> impl Iterator<Item = &'a Path> {
        self.entries
            .iter()
            .filter(|entry| {
                known
                    .get(&entry.relative)
                    .is_none_or(|old| old.source != entry.source)
            })
            .map(|entry| entry.relative.as_path())
    }
    fn walk(&mut self, root: &Arc<Directory>, relative: &Path, scan: &Scan<'_>) -> Result<()> {
        let entries = self.entries.len();
        match self.visit(root, relative, scan) {
            Err(error) if scan.tolerates(&error) => {
                // What was already read below a directory in motion stands on
                // its own stamps; only a file that moved is left out.
                if self.entries.get(entries).is_some_and(|entry| {
                    entry.relative == relative && !matches!(entry.content, Content::Directory)
                }) {
                    self.entries.truncate(entries);
                }
                Ok(())
            }
            result => result,
        }
    }
    fn visit(&mut self, root: &Arc<Directory>, relative: &Path, scan: &Scan<'_>) -> Result<()> {
        deadline(scan.end)?;
        require(
            relative.components().count() <= MAX_DEPTH,
            "SNAPSHOT_DEPTH_BOUND",
        )?;
        require(self.entries.len() < MAX_ENTRIES, "SNAPSHOT_ENTRY_BOUND")?;
        let name = Path::new(
            relative
                .file_name()
                .ok_or_else(|| SnapshotError::refused("SNAPSHOT_ENTRY_NAME"))?,
        );
        let path = root.fd_path().join(name);
        let info = fs::symlink_metadata(&path)?;
        let before = native::Stamp::of(&info);
        let entry = self.entry(root, relative, &info, scan)?;
        self.admit(entry)?;
        if info.is_dir() {
            self.children(root, relative, scan)?;
        }
        require(
            native::Stamp::of(&fs::symlink_metadata(&path)?) == before,
            "SNAPSHOT_SOURCE_CHANGED",
        )
    }
    fn admit(&mut self, entry: Entry) -> Result<()> {
        self.attribute_bytes = self
            .attribute_bytes
            .checked_add(entry.attrs.len())
            .and_then(|n| n.checked_add(entry.acl.len()))
            .and_then(|n| n.checked_add(entry.relative.as_os_str().as_bytes().len()))
            .ok_or_else(|| SnapshotError::refused("SNAPSHOT_MANIFEST_BOUND"))?;
        require(
            self.attribute_bytes <= MAX_MANIFEST_BYTES,
            "SNAPSHOT_MANIFEST_BOUND",
        )?;
        self.bytes = self
            .bytes
            .checked_add(entry.size)
            .ok_or_else(|| SnapshotError::refused("SNAPSHOT_SIZE_BOUND"))?;
        self.entries.push(entry);
        Ok(())
    }
    fn entry(
        &self,
        root: &Arc<Directory>,
        relative: &Path,
        info: &fs::Metadata,
        scan: &Scan<'_>,
    ) -> Result<Entry> {
        let stamp = native::Stamp::of(info);
        if let Some(known) = scan.known(relative, &stamp) {
            return Ok(Entry {
                hardlink: None,
                ..known.clone()
            });
        }
        let name = Path::new(relative.file_name().unwrap_or_default());
        let (attrs, acl) =
            scan.tools
                .attributes(root, scan.output, name, info.file_type(), scan.end)?;
        Ok(Entry {
            relative: relative.to_path_buf(),
            content: self.content(root, name, info, scan.end)?,
            mode: info.mode(),
            uid: info.uid(),
            gid: info.gid(),
            size: if info.is_file() { info.len() } else { 0 },
            mtime: (info.mtime(), info.mtime_nsec()),
            attrs,
            acl,
            hardlink: None,
            source: stamp,
            inode: (info.dev(), info.ino()),
            links: info.nlink(),
        })
    }
    fn content(
        &self,
        root: &Directory,
        relative: &Path,
        info: &fs::Metadata,
        end: Instant,
    ) -> Result<Content> {
        if info.is_dir() {
            return Ok(Content::Directory);
        }
        if info.is_symlink() {
            return Ok(Content::Symlink(
                fs::read_link(root.fd_path().join(relative))?
                    .as_os_str()
                    .as_bytes()
                    .to_vec(),
            ));
        }
        require(info.is_file(), "SNAPSHOT_UNSUPPORTED_FILE_TYPE")?;
        let file = native::open_at(
            root.file().as_raw_fd(),
            relative.as_os_str(),
            libc::O_RDONLY | libc::O_NONBLOCK,
        )?;
        let result = (|| {
            require(
                native::Stamp::of(&file.metadata()?) == native::Stamp::of(info),
                "SNAPSHOT_SOURCE_CHANGED",
            )?;
            let digest = file_digest(&file, end)?;
            require(
                native::Stamp::of(&file.metadata()?) == native::Stamp::of(info),
                "SNAPSHOT_SOURCE_CHANGED",
            )?;
            Ok(Content::Regular(digest))
        })();
        super::combine(result, native::close(file).map_err(Into::into))
    }
    fn children(&mut self, root: &Arc<Directory>, relative: &Path, scan: &Scan<'_>) -> Result<()> {
        let child = Arc::new(
            root.child(Path::new(
                relative
                    .file_name()
                    .ok_or_else(|| SnapshotError::refused("SNAPSHOT_ENTRY_NAME"))?,
            ))?,
        );
        let result = (|| {
            let mut names = fs::read_dir(child.fd_path())?
                .map(|entry| entry.map(|entry| entry.file_name()))
                .collect::<std::io::Result<Vec<_>>>()?;
            names.sort();
            require(
                names.len() <= MAX_ENTRIES.saturating_sub(self.entries.len()),
                "SNAPSHOT_ENTRY_BOUND",
            )?;
            for name in names {
                self.walk(&child, &relative.join(name), scan)?;
            }
            child.check()
        })();
        super::combine(result, super::close_directory(child))
    }
    fn hardlinks(&mut self) -> Result<()> {
        let mut groups: BTreeMap<(u64, u64), Vec<usize>> = BTreeMap::new();
        for (index, entry) in self.entries.iter().enumerate() {
            if !matches!(entry.content, Content::Directory) {
                groups.entry(entry.inode).or_default().push(index);
            }
        }
        for indices in groups.values() {
            let first = &self.entries[indices[0]];
            // A link outside console is not silently promoted into rollback
            // coverage. Its external identity cannot be restored from this copy.
            require(
                first.links == indices.len() as u64,
                "SNAPSHOT_EXTERNAL_HARDLINK",
            )?;
            if indices.len() <= 1 {
                continue;
            }
            let first_path = first.relative.clone();
            for index in indices {
                self.entries[*index].hardlink = Some(first_path.clone());
            }
        }
        Ok(())
    }
    pub(super) fn same_source(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
    pub(super) fn same_restored(&self, other: &Self) -> bool {
        self.entries.len() == other.entries.len()
            && self
                .entries
                .iter()
                .zip(&other.entries)
                .all(|(a, b)| a.same_restored(b))
    }
    pub(super) fn entry_count(&self) -> usize {
        self.entries.len()
    }
    pub(super) fn regular_bytes(&self) -> u64 {
        self.bytes
    }
    pub(super) fn archive_limit(&self) -> Result<u64> {
        let bound = self
            .bytes
            .checked_add(self.attribute_bytes as u64 * 2)
            .and_then(|n| n.checked_add(self.entries.len() as u64 * 32_768))
            .and_then(|n| n.checked_add(1 << 20))
            .ok_or_else(|| SnapshotError::refused("SNAPSHOT_ARCHIVE_BOUND"))?;
        require(bound <= 128 << 30, "SNAPSHOT_ARCHIVE_BOUND")?;
        Ok(bound)
    }
    pub(super) fn digest(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(b"reverie-console-snapshot-manifest-v1\0");
        for entry in &self.entries {
            for bytes in [
                entry.relative.as_os_str().as_bytes(),
                entry.attrs.as_slice(),
                entry.acl.as_slice(),
            ] {
                digest.update((bytes.len() as u64).to_le_bytes());
                digest.update(bytes);
            }
            digest.update(entry.mode.to_le_bytes());
            digest.update(entry.uid.to_le_bytes());
            digest.update(entry.gid.to_le_bytes());
            digest.update(entry.size.to_le_bytes());
            digest.update(entry.mtime.0.to_le_bytes());
            digest.update(entry.mtime.1.to_le_bytes());
            let content = match &entry.content {
                Content::Directory => vec![0],
                Content::Regular(hash) => [vec![1], hash.as_bytes().to_vec()].concat(),
                Content::Symlink(target) => [vec![2], target.clone()].concat(),
            };
            digest.update((content.len() as u64).to_le_bytes());
            digest.update(content);
            let link = entry
                .hardlink
                .as_deref()
                .map(|path| path.as_os_str().as_bytes())
                .unwrap_or_default();
            digest.update((link.len() as u64).to_le_bytes());
            digest.update(link);
        }
        format!("{:x}", digest.finalize())
    }
}
pub(super) fn file_digest(file: &File, end: Instant) -> Result<String> {
    // Archive extraction may be using the original open file description.
    // Positioned reads leave the extractor's cursor under its own control.
    let mut offset = 0u64;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 65_536];
    loop {
        deadline(end)?;
        match file.read_at(&mut buffer, offset) {
            Ok(0) => break,
            Ok(count) => {
                digest.update(&buffer[..count]);
                offset += count as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(format!("{:x}", digest.finalize()))
}
