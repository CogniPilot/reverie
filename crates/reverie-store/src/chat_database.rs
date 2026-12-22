//! The installed chat database, shared by Office transport and maintenance.
mod backup;
mod journaled;
pub mod office_rooms;
mod read;
mod recovery;
#[cfg(test)]
mod tests;
mod window;

pub use backup::{backup, check_file};
pub use journaled::{JournalOutcome, recover_archive};
pub use read::{
    Contents, Cursor, HistoryWindow, NoticeBudget, NoticePage, SearchCursor, SearchPage, StoredRoom,
};
pub use recovery::{ImportReport, RebuildReport, import_legacy, rebuild_from_archive};
pub use window::{
    Journal, Retirement, SyncResult, Trimmed, WindowInput, WindowMessage, WindowRoom,
};

use crate::chat_history::{self, Source};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::Serialize;
use std::{
    fmt,
    fs::OpenOptions,
    io,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

const VERSION: f64 = 1.0;
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS rooms(id TEXT PRIMARY KEY, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS messages(room_id TEXT NOT NULL, id TEXT NOT NULL, at INTEGER NOT NULL, data TEXT NOT NULL, PRIMARY KEY(room_id, id));
CREATE INDEX IF NOT EXISTS messages_room_at ON messages(room_id, at, id);
CREATE INDEX IF NOT EXISTS messages_owner_notice ON messages(room_id, at DESC, id DESC)
  WHERE json_extract(data, '$.from.kind') = 'user'
    AND json_extract(data, '$.from.mark') IN ('owner_typed', 'owner_spoken');
CREATE INDEX IF NOT EXISTS messages_notice_reply ON messages(room_id, json_extract(data, '$.replyTo'), at, id)
  WHERE json_extract(data, '$.from.kind') = 'agent' AND json_extract(data, '$.replyTo') IS NOT NULL;
CREATE INDEX IF NOT EXISTS messages_multiple_answers ON messages(room_id, at, id)
  WHERE json_extract(data, '$.from.kind') = 'agent' AND json_extract(data, '$.alsoAnswers') IS NOT NULL;
CREATE TABLE IF NOT EXISTS txns(id TEXT PRIMARY KEY);
CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(text, sender, tokenize = 'unicode61 remove_diacritics 2');
";

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    Json(serde_json::Error),
    Refused(String),
    Replaced,
    Limit(&'static str),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<rusqlite::Error> for Error {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

impl From<chat_history::Error> for Error {
    fn from(error: chat_history::Error) -> Self {
        match error {
            chat_history::Error::Io(error) => error.into(),
            chat_history::Error::Sqlite(error) => error.into(),
            _ => Self::Replaced,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Sqlite(error) => error.fmt(formatter),
            Self::Json(error) => error.fmt(formatter),
            Self::Refused(message) => formatter.write_str(message),
            Self::Replaced => formatter.write_str("Chat history database changed during access"),
            Self::Limit(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

pub struct Store {
    db: Connection,
    path: PathBuf,
    source: Source,
    window: window::CommittedWindow,
}

#[derive(Serialize)]
struct RoomRecord {
    id: String,
    data: String,
}

struct MessageRecord {
    room_id: String,
    id: String,
    at: f64,
    data: String,
    index: Option<IndexText>,
}

struct IndexText {
    text: String,
    sender: String,
}

struct Batch {
    rooms: Vec<RoomRecord>,
    messages: Vec<MessageRecord>,
    deleted_rooms: Vec<String>,
    txn: Option<String>,
}

#[derive(Serialize)]
pub struct Counts {
    pub rooms: i64,
    pub messages: i64,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, Error> {
        if let Err(error) = create_private(path)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        Self::initialize(path)
    }

    fn initialize(path: &Path) -> Result<Self, Error> {
        let (mut db, source) = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        require_integrity(&db, path)?;
        check_version(&db, path)?;
        db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")?;
        let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_version(&transaction, path)?;
        transaction.execute_batch(SCHEMA)?;
        transaction.execute(
            "INSERT INTO meta(key, value) VALUES ('schema_version', '1') ON CONFLICT(key) DO NOTHING",
            [],
        )?;
        check_current(path, &source, &transaction)?;
        transaction.commit()?;
        Ok(Self {
            db,
            path: path.to_owned(),
            source,
            window: window::CommittedWindow::default(),
        })
    }

    fn open_installed(path: &Path) -> Result<Self, Error> {
        let (db, source) = connect(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        if source.path != path {
            return Err(Error::Replaced);
        }
        check_version(&db, path)?;
        db.execute_batch("PRAGMA synchronous = FULL")?;
        Ok(Self {
            db,
            path: path.to_owned(),
            source,
            window: window::CommittedWindow::default(),
        })
    }

    pub fn history_source(&self) -> &Source {
        &self.source
    }

    pub fn history_current(&self) -> bool {
        check_current(&self.path, &self.source, &self.db).is_ok()
    }

    fn commit(&mut self, batch: &Batch) -> Result<(), Error> {
        self.write(batch, WriteMode::Live, batch.txn.as_slice())
    }

    fn write(&mut self, batch: &Batch, mode: WriteMode, receipts: &[String]) -> Result<(), Error> {
        self.write_checked(batch, mode, receipts, |_| Ok(()))
    }

    fn write_checked(
        &mut self,
        batch: &Batch,
        mode: WriteMode,
        receipts: &[String],
        check: impl FnOnce(&Connection) -> Result<(), Error>,
    ) -> Result<(), Error> {
        check_current(&self.path, &self.source, &self.db)?;
        let transaction = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check(&transaction)?;
        write_rooms(&transaction, &batch.rooms, mode)?;
        write_messages(&transaction, &batch.messages, mode)?;
        let mut remove = transaction.prepare_cached("DELETE FROM rooms WHERE id = ?")?;
        for id in &batch.deleted_rooms {
            // Messages outlive removal of their room.
            remove.execute([id])?;
        }
        for id in receipts {
            transaction.execute("INSERT INTO txns(id) VALUES (?)", [id])?;
        }
        drop(remove);
        check_current(&self.path, &self.source, &transaction)?;
        transaction.commit()?;
        Ok(())
    }

    #[cfg(test)]
    fn committed_txns(&self, ids: &[String]) -> Result<Vec<String>, Error> {
        observed_txns(&self.db, ids, true)
    }

    pub fn counts(&self) -> Result<Counts, Error> {
        counts(&self.db)
    }

    pub fn journal_mode(&self) -> Result<String, Error> {
        Ok(self
            .db
            .pragma_query_value(None, "journal_mode", |row| row.get(0))?)
    }
}

#[derive(Clone, Copy)]
enum WriteMode {
    Live,
    Seed,
}

fn write_rooms(db: &Connection, rooms: &[RoomRecord], mode: WriteMode) -> Result<(), Error> {
    let mut statement = db.prepare_cached(match mode {
        WriteMode::Live => "INSERT INTO rooms(id, data) VALUES (?, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
        WriteMode::Seed => "INSERT INTO rooms(id, data) VALUES (?, ?)",
    })?;
    for row in rooms {
        statement.execute(params![row.id, row.data])?;
    }
    Ok(())
}

fn write_messages(
    db: &Connection,
    messages: &[MessageRecord],
    mode: WriteMode,
) -> Result<(), Error> {
    let mut write = db.prepare_cached(match mode {
        WriteMode::Live => "INSERT INTO messages(room_id, id, at, data) VALUES (?, ?, ?, ?)
            ON CONFLICT(room_id, id) DO UPDATE SET at = excluded.at, data = excluded.data RETURNING rowid",
        WriteMode::Seed => "INSERT INTO messages(room_id, id, at, data) VALUES (?, ?, ?, ?) RETURNING rowid",
    })?;
    let mut drop_fts = db.prepare_cached("DELETE FROM messages_fts WHERE rowid = ?")?;
    let mut add_fts =
        db.prepare_cached("INSERT INTO messages_fts(rowid, text, sender) VALUES (?, ?, ?)")?;
    for row in messages {
        let rowid: i64 = write
            .query_row(params![row.room_id, row.id, row.at, row.data], |row| {
                row.get(0)
            })?;
        if matches!(mode, WriteMode::Live) {
            drop_fts.execute([rowid])?;
        }
        if let Some(index) = &row.index {
            add_fts.execute(params![rowid, index.text, index.sender])?;
        }
    }
    Ok(())
}

fn create_private(file: &Path) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)?;
    Ok(())
}

fn connect(path: &Path, access: OpenFlags) -> Result<(Connection, Source), Error> {
    let source = Source::select(path)?;
    let db = Connection::open_with_flags(&source.path, access | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    db.busy_timeout(Duration::from_secs(5))?;
    check_current(path, &source, &db)?;
    Ok((db, source))
}

fn check_current(path: &Path, source: &Source, db: &Connection) -> Result<(), Error> {
    if Source::select(path)? != *source {
        return Err(Error::Replaced);
    }
    Ok(source.check_connection(db)?)
}

fn integrity(db: &Connection) -> Result<Vec<String>, Error> {
    let mut statement = db.prepare("PRAGMA integrity_check")?;
    Ok(statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

fn require_integrity(db: &Connection, path: &Path) -> Result<(), Error> {
    let rows = integrity(db)?;
    if rows == ["ok"] {
        return Ok(());
    }
    let details = &rows[..rows.len().min(5)];
    Err(Error::Refused(format!(
        "chat database {} failed its integrity check: {details:?}",
        path.display()
    )))
}

fn check_version(db: &Connection, path: &Path) -> Result<(), Error> {
    let exists = db
        .prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta'")?
        .exists([])?;
    if exists {
        let schema: Option<String> = db
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(schema) = schema
            && schema
                .trim()
                .parse::<f64>()
                .is_ok_and(|version| version > VERSION)
        {
            return Err(Error::Refused(format!(
                "chat database {} has schema {schema}; this build knows {VERSION}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn counts(db: &Connection) -> Result<Counts, Error> {
    Ok(db.query_row(
        "SELECT (SELECT count(*) FROM rooms), (SELECT count(*) FROM messages)",
        [],
        |row| {
            Ok(Counts {
                rooms: row.get(0)?,
                messages: row.get(1)?,
            })
        },
    )?)
}

fn observed_txns(db: &Connection, ids: &[String], committed: bool) -> Result<Vec<String>, Error> {
    let mut statement = db.prepare_cached("SELECT 1 FROM txns WHERE id = ?")?;
    let mut outcome = Vec::new();
    for id in ids {
        if statement.exists([id])? == committed {
            outcome.push(id.clone());
        }
    }
    Ok(outcome)
}
