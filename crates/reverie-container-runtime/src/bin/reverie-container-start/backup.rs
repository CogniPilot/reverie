//! The office's own records, copied before a new image version first starts.
//!
//! Only what the office itself writes and may migrate is copied: its settings, state and journal
//! files, and its SQLite databases through SQLite's own backup, which also takes in a write-ahead
//! log that was never checkpointed. Bulk folders are left out (see [`bulk`]). A backup is a
//! directory `records-<time>-<previous version>` under `backups/`, written as a hidden partial
//! directory and renamed into place once it is complete. The newest [`KEPT`] are kept.
use rusqlite::{Connection, OpenFlags, backup::Progress};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Backups kept. One record backup is about the size of the chat database (a few hundred MB);
/// three cover the version now starting and the two before it, so an update and the one before
/// it can each be stepped back, while the backups stay near a gigabyte on a disk that is often
/// close to full.
pub(super) const KEPT: usize = 3;
const PREFIX: &str = "records-";
const PARTIAL: &str = ".partial-records-";
/// Free space kept beyond the copy: a sixteenth of it and 64 MiB, for the databases' own
/// growth while they are written and for the office that starts next.
const MARGIN_BYTES: u64 = 64 << 20;
const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

/// Folders of the console that are not records the office migrates: provider sign-ins and
/// sessions (`accounts`, owned by the provider tools), the nightly chat copies (`chat-backups`),
/// the append-only archive of past chat weeks (`chat-archive`), files kept from deleted channels
/// (`*-deleted`) and copies an earlier migration left beside the folder it changed (`*-before-*`).
/// These hold almost all of the console's bytes.
fn bulk(name: &OsStr) -> bool {
    let name = name.as_bytes();
    matches!(name, b"accounts" | b"chat-backups" | b"chat-archive")
        || name.ends_with(b"-deleted")
        || name.windows(8).any(|part| part == b"-before-")
}

/// Copies the office's records from `console` into a new backup under `backups` and keeps the
/// newest [`KEPT`]. Nothing is left behind when it fails.
pub(super) fn records(
    console: &Path,
    backups: &Path,
    label: &str,
    time: &str,
) -> io::Result<PathBuf> {
    remove_partials(backups);
    let needed = required(estimate(console, true)?);
    if available(backups)? < needed {
        prune(backups, KEPT - 1);
        let available = available(backups)?;
        if available < needed {
            return Err(io::Error::other(format!(
                "{needed} bytes are needed and {available} are free"
            )));
        }
    }
    let name = format!("{PREFIX}{time}-{label}");
    let partial = backups.join(format!("{PARTIAL}{time}-{label}"));
    let destination = backups.join(&name);
    let copied = fs::create_dir(&partial)
        .and_then(|()| copy_directory(console, &partial, true))
        .and_then(|()| fs::rename(&partial, &destination))
        .and_then(|()| File::open(backups)?.sync_all());
    if let Err(error) = copied {
        let _ = fs::remove_dir_all(&partial);
        return Err(error);
    }
    prune(backups, KEPT);
    Ok(destination)
}

fn required(bytes: u64) -> u64 {
    bytes
        .saturating_add(bytes / 16)
        .saturating_add(MARGIN_BYTES)
}

fn available(path: &Path) -> io::Result<u64> {
    let space = nix::sys::statvfs::statvfs(path).map_err(io::Error::from)?;
    Ok(space
        .blocks_available()
        .saturating_mul(space.fragment_size()))
}

/// The entries of `directory` that are copied, by name.
fn entries(directory: &Path, top: bool) -> io::Result<Vec<fs::DirEntry>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !(top && bulk(&entry.file_name())) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

/// Bytes the copy of `directory` will take at most.
fn estimate(directory: &Path, top: bool) -> io::Result<u64> {
    let mut bytes = 0_u64;
    for entry in entries(directory, top)? {
        let kind = entry.file_type()?;
        bytes = bytes.saturating_add(if kind.is_dir() {
            estimate(&entry.path(), false)?
        } else if kind.is_file() {
            entry.metadata()?.len()
        } else {
            0
        });
    }
    Ok(bytes)
}

fn copy_directory(source: &Path, destination: &Path, top: bool) -> io::Result<()> {
    for entry in entries(source, top)? {
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            fs::create_dir(&to)?;
            copy_directory(&from, &to, false)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&from)?, &to)?;
        } else if kind.is_file() && !companion(&from)? {
            copy_file(&from, &to)?;
        }
    }
    File::open(destination)?.sync_all()
}

/// A SQLite database's write-ahead log, shared memory or rollback journal: its content is
/// taken in by the backup of the database itself.
fn companion(path: &Path) -> io::Result<bool> {
    let name = path.file_name().unwrap_or_default().as_bytes();
    for suffix in [&b"-wal"[..], b"-shm", b"-journal"] {
        if let Some(base) = name.strip_suffix(suffix) {
            let database = path.with_file_name(OsStr::from_bytes(base));
            if database.is_file() && sqlite(&database)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn sqlite(path: &Path) -> io::Result<bool> {
    let mut header = [0_u8; 16];
    let mut file = File::open(path)?;
    match file.read_exact(&mut header) {
        Ok(()) => Ok(&header == SQLITE_MAGIC),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

fn copy_file(from: &Path, to: &Path) -> io::Result<()> {
    if sqlite(from)? {
        copy_database(from, to)?;
    } else {
        fs::copy(from, to)?;
    }
    File::open(to)?.sync_all()
}

/// SQLite's online backup: a consistent copy that includes committed pages still in the log.
fn copy_database(from: &Path, to: &Path) -> io::Result<()> {
    let source = Connection::open_with_flags(
        from,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| database_error(from, &error))?;
    source
        .backup(rusqlite::MAIN_DB, to, None::<fn(Progress)>)
        .map_err(|error| database_error(from, &error))
}

fn database_error(path: &Path, error: &rusqlite::Error) -> io::Error {
    io::Error::other(format!("{}: {error}", path.display()))
}

fn remove_partials(backups: &Path) {
    for path in named(backups, PARTIAL) {
        let _ = fs::remove_dir_all(path);
    }
}

/// Removes all but the newest `keep` record backups. Names sort by the time they were made.
fn prune(backups: &Path, keep: usize) {
    let backups = named(backups, PREFIX);
    let excess = backups.len().saturating_sub(keep);
    for path in &backups[..excess] {
        if let Err(error) = fs::remove_dir_all(path) {
            eprintln!(
                "reverie-start: an old backup {} could not be removed: {error}",
                path.display()
            );
        }
    }
}

/// The directories in `backups` whose names start with `prefix`, sorted by name. Earlier
/// backups of other kinds (the former whole-console archives) are never touched.
fn named(backups: &Path, prefix: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(backups) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| entry.file_name().as_bytes().starts_with(prefix.as_bytes()))
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    paths
}

#[cfg(test)]
mod tests {
    use super::{bulk, required};
    use std::ffi::OsStr;

    #[test]
    fn bulk_folders_are_the_provider_data_copies_and_deleted_files() {
        for name in [
            "accounts",
            "chat-backups",
            "chat-archive",
            "chatroom-files-deleted",
            "chatroom-files-before-shared-1792789175812302258",
        ] {
            assert!(bulk(OsStr::new(name)), "{name}");
        }
        for name in [
            "chat.db",
            "company.json",
            "people",
            "state.json",
            "docker-runtime",
        ] {
            assert!(!bulk(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn the_space_needed_keeps_a_margin() {
        assert_eq!(required(0), 64 << 20);
        assert_eq!(required(16 << 20), (17 << 20) + (64 << 20));
        assert_eq!(required(u64::MAX), u64::MAX);
    }
}
