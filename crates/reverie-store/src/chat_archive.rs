//! Durable access to the installed weekly chat journals.

mod directory;
mod sweep;
#[cfg(test)]
mod tests;

use directory::{Directory, Entry};
use flate2::read::MultiGzDecoder;
use indexmap::IndexMap;
pub use reverie_time_zone::chat_calendar;
use serde::Deserialize;
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

pub use sweep::{SweepIssue, SweepReport};

#[derive(Clone, Ord, PartialOrd, PartialEq, Eq, Hash)]
pub struct Week(String);

impl Week {
    pub fn parse(value: &str) -> io::Result<Self> {
        let week = value.as_bytes();
        if week.len() == 8
            && week[..4].iter().all(u8::is_ascii_digit)
            && &week[4..6] == b"-W"
            && week[6..].iter().all(u8::is_ascii_digit)
        {
            Ok(Self(value.to_owned()))
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid chat archive week",
            ))
        }
    }

    fn plain(&self) -> String {
        format!("{}.jsonl", self.0)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchivedMessage {
    pub room_id: String,
    pub at: f64,
    pub line: String,
}

pub struct LegacyBatch {
    pub week: Week,
    pub messages: Vec<ArchivedMessage>,
}

pub struct Archive {
    root: PathBuf,
    last_at: Mutex<Option<HashMap<String, f64>>>,
    swept_on: Mutex<Option<String>>,
    recovery_pending: AtomicBool,
}

impl Archive {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            last_at: Mutex::new(None),
            swept_on: Mutex::new(None),
            recovery_pending: AtomicBool::new(false),
        }
    }

    /// Persist these exact JSONL bytes before the related database commit.
    pub fn append(&self, week: &Week, lines: &[String]) -> io::Result<()> {
        if lines.is_empty() {
            return Ok(());
        }
        self.writer()?.append(week, lines)
    }

    pub(crate) fn writer(&self) -> io::Result<Writer<'_>> {
        Ok(Writer::new(self, Directory::create_and_lock(&self.root)?))
    }

    pub(crate) fn existing_writer(&self) -> io::Result<Option<Writer<'_>>> {
        match Directory::open_exclusive(&self.root) {
            Ok(directory) => Ok(Some(Writer::new(self, directory))),
            Err(error) if error.kind() == io::ErrorKind::NotFound && !self.recovery_pending() => {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn recovery_pending(&self) -> bool {
        self.recovery_pending.load(Ordering::Acquire)
    }

    /// The old JSON room store still uses archive positions to retry a partial drop.
    pub fn append_legacy(&self, batches: Vec<LegacyBatch>) -> io::Result<()> {
        let mut remembered = self.last_at.lock().map_err(|_| poisoned())?;
        if remembered.is_none() {
            *remembered = Some(load_last_seen(&self.root)?);
        }
        let last_at = remembered.as_mut().ok_or_else(poisoned)?;
        for (week, week_plan) in plan_legacy(batches, last_at) {
            self.append(&week, &week_plan.lines)?;
            last_at.extend(week_plan.newest);
        }
        Ok(())
    }
}

pub(crate) struct Writer<'a> {
    archive: &'a Archive,
    directory: Directory,
    may_have_written: bool,
}

impl<'a> Writer<'a> {
    fn new(archive: &'a Archive, directory: Directory) -> Self {
        Self {
            archive,
            directory,
            may_have_written: false,
        }
    }

    pub(crate) fn plain_files(&self) -> io::Result<ArchiveReader> {
        open_files(&self.directory, true)
    }

    pub(crate) fn append(&mut self, week: &Week, lines: &[String]) -> io::Result<()> {
        let path = self.archive.root.join(week.plain());
        let mut opened = open_append(&path)?;
        let mut entry = Vec::new();
        if needs_separator(&mut opened.file)? {
            entry.push(b'\n');
        }
        for line in lines {
            entry.extend_from_slice(line.as_bytes());
            entry.push(b'\n');
        }
        self.may_have_written = true;
        opened.file.write_all(&entry)?;
        opened.file.sync_all()?;
        if opened.created {
            // Durably publish the name before the database can refer to it.
            self.directory.sync()?;
        }
        self.directory.check_current()
    }

    pub(crate) fn may_have_written(&self) -> bool {
        self.may_have_written
    }

    pub(crate) fn hold_for_recovery(&self) {
        // Set under the same directory lock used to publish packed weeks.
        self.archive.recovery_pending.store(true, Ordering::Release);
    }

    pub(crate) fn finish_recovery(&self, flush: bool) -> io::Result<()> {
        self.directory.check_current()?;
        // If an earlier append wrote bytes before a sync failure, make those
        // files durable before allowing their receipts to be packed again.
        if flush {
            for (_, file, _) in self.plain_files()?.0 {
                file.sync_all()?;
            }
            self.directory.sync()?;
        }
        self.archive
            .recovery_pending
            .store(false, Ordering::Release);
        Ok(())
    }
}

struct Appending {
    file: File,
    created: bool,
}

fn open_append(path: &Path) -> io::Result<Appending> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NONBLOCK);
    match options.clone().create_new(true).open(path) {
        Ok(file) => Ok(Appending {
            file,
            created: true,
        }),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let file = options.create(true).open(path)?;
            let metadata = file.metadata()?;
            if !metadata.is_file() {
                return Err(io::Error::other("Chat archive entry is not a regular file"));
            }
            // This also covers an installed dangling archive link whose target
            // directory appeared during a retry.
            let created = metadata.len() == 0;
            Ok(Appending { file, created })
        }
        Err(error) => Err(error),
    }
}

fn needs_separator(file: &mut File) -> io::Result<bool> {
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    Ok(last[0] != b'\n')
}

struct LegacyWeek {
    lines: Vec<String>,
    newest: HashMap<String, f64>,
}

fn plan_legacy(
    batches: Vec<LegacyBatch>,
    last: &HashMap<String, f64>,
) -> IndexMap<Week, LegacyWeek> {
    let mut planned = IndexMap::new();
    for batch in batches {
        let mut accepted = Vec::new();
        let previous = planned
            .get(&batch.week)
            .map(|week: &LegacyWeek| &week.newest);
        let mut newest = HashMap::new();
        for message in batch.messages {
            let at = newest
                .get(&message.room_id)
                .or_else(|| previous.and_then(|p| p.get(&message.room_id)))
                .or_else(|| last.get(&message.room_id))
                .copied()
                .unwrap_or(f64::NEG_INFINITY);
            if message.at > at {
                newest.insert(message.room_id, message.at);
                accepted.push(message.line);
            }
        }
        if !accepted.is_empty() {
            let plan = planned.entry(batch.week).or_insert_with(|| LegacyWeek {
                lines: Vec::new(),
                newest: HashMap::new(),
            });
            plan.lines.extend(accepted);
            plan.newest.extend(newest);
        }
    }
    planned
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PositionLine {
    room_id: String,
    message: Position,
}

#[derive(Deserialize)]
struct Position {
    at: f64,
}

fn load_last_seen(root: &Path) -> io::Result<HashMap<String, f64>> {
    let mut last = HashMap::new();
    let Some(dir) = Directory::open_shared(root)? else {
        return Ok(last);
    };
    let Some(entry) = dir.entries(true)?.pop() else {
        return Ok(last);
    };
    let (file, len) = dir.open_entry(&entry)?;
    drop(dir);
    for line in BufReader::new(file.take(len)).split(b'\n') {
        if let Ok(item) = serde_json::from_slice::<PositionLine>(&line?) {
            let at = last.entry(item.room_id).or_insert(f64::NEG_INFINITY);
            *at = at.max(item.message.at);
        }
    }
    Ok(last)
}

/// Read the chosen archive files in stable file order. Open every file under
/// the shared directory lock and limit plain files to their observed length.
pub fn read_files(root: &Path, plain_only: bool) -> io::Result<ArchiveReader> {
    let Some(dir) = Directory::open_shared(root)? else {
        return Ok(ArchiveReader(Vec::new().into_iter()));
    };
    open_files(&dir, plain_only)
}

fn open_files(dir: &Directory, plain_only: bool) -> io::Result<ArchiveReader> {
    let opened = dir
        .entries(plain_only)?
        .into_iter()
        .map(|entry| {
            let (file, len) = dir.open_entry(&entry)?;
            Ok((entry, file, len))
        })
        .collect::<io::Result<Vec<_>>>()?;
    Ok(ArchiveReader(opened.into_iter()))
}

pub struct ArchiveReader(std::vec::IntoIter<(Entry, File, u64)>);

impl Iterator for ArchiveReader {
    type Item = io::Result<String>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0
            .next()
            .map(|(entry, file, len)| read_text(entry, file, len))
    }
}

fn read_text(entry: Entry, file: File, len: u64) -> io::Result<String> {
    let mut bytes = Vec::new();
    if entry.compressed {
        MultiGzDecoder::new(file.take(len)).read_to_end(&mut bytes)?;
    } else {
        file.take(len).read_to_end(&mut bytes)?;
    }
    Ok(String::from_utf8(bytes)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
}

fn poisoned() -> io::Error {
    io::Error::other("Chat archive work did not complete")
}
