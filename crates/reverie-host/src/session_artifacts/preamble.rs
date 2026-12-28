//! A private per-session copy of the packaged skill preamble. A different
//! Office can use the same cache, so only stale, unclaimed copies are swept.
use super::{files::component, retirement::Selected};
use nix::unistd::mkstemp;
use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const PREFIX: &str = "reverie-agent-";
const SUFFIX: &str = ".sh";
const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub(super) fn path(cache: &Path, id: &str) -> io::Result<PathBuf> {
    Ok(cache.join(format!("{PREFIX}{}{SUFFIX}", component(id)?)))
}

pub fn seed(cache: &Path, id: &str, source: &Path) -> io::Result<()> {
    let target = path(cache, id)?;
    let bytes = fs::read(source)?;
    fs::create_dir_all(cache)?;
    // mkstemp creates a fresh 0600 inode. Neither a link to a different
    // document nor a reader of the previous version sees a partial rewrite.
    let (fd, pending) = mkstemp(&cache.join(".reverie-preamble-XXXXXX"))?;
    let result = File::from(fd)
        .write_all(&bytes)
        .and_then(|()| fs::rename(&pending, target));
    if result.is_err() {
        let _ = fs::remove_file(pending);
    }
    result
}

fn expired(entry: fs::DirEntry, keep: &HashSet<String>, cutoff: SystemTime) -> Option<Selected> {
    let name = entry.file_name();
    let id = component(name.to_str()?.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?).ok()?;
    if keep.contains(id) {
        return None;
    }
    Selected::file(entry.path()).filter(|file| file.older_than(cutoff))
}

pub fn prune(cache: &Path, keep: &HashSet<String>, now: SystemTime) -> u32 {
    let (Ok(entries), Some(cutoff)) = (fs::read_dir(cache), now.checked_sub(MAX_AGE)) else {
        return 0;
    };
    let removed = entries
        .flatten()
        .filter_map(|entry| expired(entry, keep, cutoff))
        .filter_map(Selected::detach)
        .filter_map(|file| file.discard().ok())
        .filter(|removed| *removed)
        .count();
    u32::try_from(removed).unwrap_or(u32::MAX)
}
