use super::{Error, LIMIT, NATIVE_POST, Receipt, SCHEMA, Store};
use chrono::{DateTime, Utc};
use rusqlite::{Connection, ErrorCode, FileControl, OpenFlags, TransactionBehavior, params};
use std::{
    ffi::OsString,
    fs::{self, DirBuilder, OpenOptions},
    io::{self, ErrorKind},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const COLUMNS: [&str; 7] = [
    "id",
    "sessionId",
    "roomId",
    "messageId",
    "passive",
    "at",
    "state",
];

struct ReadQueue {
    db: Connection,
    original: (u64, u64),
}

impl Store {
    pub fn scheduled_sessions(file: &Path, after: &str) -> Result<Vec<String>, Error> {
        let Some(ReadQueue { db, original }) = readable(file)? else {
            return Ok(Vec::new());
        };
        let mut query = db.prepare(
            "SELECT DISTINCT sessionId FROM pending
             WHERE state = 'queued' AND id GLOB ?1 AND sessionId > ?2
             ORDER BY sessionId LIMIT 8",
        )?;
        let sessions = query
            .query_map(params![format!("{NATIVE_POST}*"), after], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        same_file(file, original)?;
        Ok(sessions)
    }

    /// A startup observation cannot open, recover or create the delivery writer.
    pub(crate) fn pending_for(file: &Path, session: &str) -> Result<Vec<Receipt>, Error> {
        let Some(ReadQueue { db, original }) = readable(file)? else {
            return Ok(Vec::new());
        };
        let mut statement = db.prepare(
            "SELECT id, sessionId, roomId, messageId, passive, at, state
             FROM pending WHERE sessionId = ?1 ORDER BY rowid LIMIT ?2",
        )?;
        let mut rows = statement
            .query_map(rusqlite::params![session, LIMIT + 1], Receipt::read)?
            .collect::<Result<Vec<_>, _>>()?;
        if rows.len() as i64 > LIMIT {
            return Err(Error::Refused(
                "Pending delivery observation exceeds its limit",
            ));
        }
        same_file(file, original)?;
        super::native::filter_committed(file, &mut rows)?;
        same_file(file, original)?;
        Ok(rows)
    }

    /// Settle an exact pull read without creating, importing or recovering a ledger.
    pub(crate) fn acknowledge_existing(
        file: &Path,
        session: &str,
        room: &str,
        message: &str,
        current: impl FnOnce() -> bool,
    ) -> Result<bool, Error> {
        let original = match identity(file) {
            Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => return Ok(current()),
            result => result?,
        };
        let mut db = connect(file, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        db.busy_timeout(Duration::from_millis(250))?;
        let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != 1 {
            return Err(Error::Format("Unsupported pending delivery schema"));
        }
        let objects = strings(
            &transaction,
            "SELECT type || ':' || name FROM sqlite_schema
             WHERE type IN ('table', 'view', 'trigger')",
            0,
        )?;
        if objects != ["table:pending"] {
            return Err(Error::Format("Unrecognized pending delivery schema"));
        }
        validate_columns(&transaction)?;
        check_open_file(file, original, &transaction)?;
        transaction.execute(
            "DELETE FROM pending WHERE sessionId = ?1 AND roomId = ?2 AND messageId = ?3
             AND state IN ('queued', 'uncertain')",
            params![session, room, message],
        )?;
        if !current() {
            return Ok(false);
        }
        check_open_file(file, original, &transaction)?;
        transaction.commit()?;
        Ok(true)
    }

    pub fn open(file: &Path, recover: bool) -> Result<(Self, Option<PathBuf>), Error> {
        create_private(file)?;
        let identity = identity(file)?;
        match validate_file(file) {
            Err(Error::Format(_)) if recover => {
                same_file(file, identity)?;
                let quarantined = quarantine(file)?;
                create_private(file)?;
                Ok((
                    open_writable(file, self::identity(file)?)?,
                    Some(quarantined),
                ))
            }
            result => {
                result?;
                same_file(file, identity)?;
                Ok((open_writable(file, identity)?, None))
            }
        }
    }
}

fn readable(file: &Path) -> Result<Option<ReadQueue>, Error> {
    let original = match identity(file) {
        Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    let db = connect(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_millis(250))?;
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version != 1 {
        return Err(Error::Format("Unsupported pending delivery schema"));
    }
    validate_columns(&db)?;
    Ok(Some(ReadQueue { db, original }))
}

pub(super) fn check_open_file(
    file: &Path,
    expected: (u64, u64),
    db: &Connection,
) -> Result<(), Error> {
    same_file(file, expected)?;
    let mut moved = 1;
    db.file_control(Some("main"), FileControl::HasMoved(&mut moved))?;
    if moved != 0 {
        return Err(Error::Refused("Pending delivery database was replaced"));
    }
    Ok(())
}

fn create_private(file: &Path) -> Result<(), Error> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(file)
    {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn identity(file: &Path) -> Result<(u64, u64), Error> {
    let metadata = fs::symlink_metadata(file)?;
    if !metadata.is_file() {
        return Err(Error::Refused(
            "Pending delivery database must be a regular file",
        ));
    }
    Ok((metadata.dev(), metadata.ino()))
}

fn same_file(file: &Path, expected: (u64, u64)) -> Result<(), Error> {
    if identity(file)? != expected {
        return Err(Error::Refused(
            "Pending delivery database changed during open",
        ));
    }
    Ok(())
}

fn connect(file: &Path, access: OpenFlags) -> Result<Connection, rusqlite::Error> {
    let connection = Connection::open_with_flags(file, access | OpenFlags::SQLITE_OPEN_NOFOLLOW)?;
    connection.busy_timeout(BUSY_TIMEOUT)?;
    connection.pragma_update(None, "trusted_schema", "OFF")?;
    Ok(connection)
}

fn open_writable(file: &Path, original: (u64, u64)) -> Result<Store, Error> {
    let mut db = connect(file, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")?;
    let transaction = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute_batch(SCHEMA)?;
    check_open_file(file, original, &transaction)?;
    transaction.commit()?;
    Ok(Store {
        db,
        path: file.to_owned(),
        identity: original,
    })
}

// A foreign schema and its WAL are observed read-only before allowing any write.
fn validate_file(file: &Path) -> Result<(), Error> {
    let result = connect(file, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(Error::from)
        .and_then(|db| validate_schema(&db));
    match result {
        Err(Error::Sqlite(rusqlite::Error::SqliteFailure(error, _)))
            if matches!(
                error.code,
                ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase
            ) =>
        {
            Err(Error::Format("Pending delivery database is corrupt"))
        }
        result => result,
    }
}

fn validate_schema(db: &Connection) -> Result<(), Error> {
    if strings(db, "PRAGMA integrity_check", 0)? != ["ok"] {
        return Err(Error::Format("Pending deliveries failed integrity check"));
    }
    let version: i64 = db.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if !matches!(version, 0 | 1) {
        return Err(Error::Format("Unsupported pending delivery schema"));
    }
    let tables = strings(db, "SELECT name FROM sqlite_master WHERE type = 'table'", 0)?;
    match tables.as_slice() {
        [] if version == 0 => Ok(()),
        [name] if name == "pending" => validate_columns(db),
        _ => Err(Error::Format("Unrecognized pending delivery schema")),
    }
}

fn validate_columns(db: &Connection) -> Result<(), Error> {
    if strings(db, "PRAGMA table_info(pending)", 1)? != COLUMNS {
        return Err(Error::Format("Unrecognized pending delivery columns"));
    }
    Ok(())
}

fn strings(db: &Connection, sql: &str, column: usize) -> Result<Vec<String>, Error> {
    let mut statement = db.prepare(sql)?;
    Ok(statement
        .query_map([], |row| row.get(column))?
        .collect::<Result<_, _>>()?)
}

fn with_suffix(file: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(file.as_os_str());
    name.push(suffix);
    name.into()
}

fn quarantine(file: &Path) -> Result<PathBuf, Error> {
    let stamp = DateTime::<Utc>::from(SystemTime::now()).format("%Y%m%dT%H%M%S%3fZ");
    let nonce = crate::private_fs::random_uuid()
        .map_err(|_| Error::Refused("Pending delivery quarantine could not obtain entropy"))?;
    let directory = with_suffix(file, &format!(".quarantine-{stamp}-{nonce}"));
    DirBuilder::new().mode(0o700).create(&directory)?;
    let mut moved = Vec::new();
    // Preserve sidecars before the database, so a fresh queue cannot inherit the old WAL.
    for suffix in ["-wal", "-shm", ""] {
        let source = with_suffix(file, suffix);
        let name = source
            .file_name()
            .ok_or(Error::Refused("Invalid pending delivery path"))?;
        let destination = directory.join(name);
        match fs::rename(&source, &destination) {
            Ok(()) => moved.push((source, destination)),
            Err(error) if !suffix.is_empty() && error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                rollback_moves(moved)?;
                return Err(error.into());
            }
        }
    }
    Ok(directory)
}

fn rollback_moves(moved: Vec<(PathBuf, PathBuf)>) -> io::Result<()> {
    for (from, to) in moved.into_iter().rev() {
        fs::rename(to, from)?;
    }
    Ok(())
}
