//! Read one consistent snapshot of the installed chat database.
use reverie_core::mentions::Cursor;
use rusqlite::{Connection, FileControl, OpenFlags, Transaction, params};
use std::{
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};

const ROWS_PER_ROOM: i64 = 2000;
const FORWARD: &str = "SELECT data FROM messages INDEXED BY messages_room_at WHERE room_id = ?1
    AND (at, id) > (?2, ?3) ORDER BY at, id LIMIT ?4";
const RECENT: &str = "SELECT data FROM messages INDEXED BY messages_room_at WHERE room_id = ?1
    AND (at, id) > (?2, ?3) ORDER BY at DESC, id DESC LIMIT ?4";

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    Replaced,
    InvalidCursor,
    InvalidMessage,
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

/// The database already selected by the application. The HTTP request supplies no path.
#[derive(Clone, PartialEq, Eq)]
pub struct Source {
    pub path: PathBuf,
    pub device: u64,
    pub inode: u64,
}

impl Source {
    pub(crate) fn select(path: &Path) -> io::Result<Self> {
        let path = path.canonicalize()?;
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "chat database is not a regular file",
            ));
        }
        Ok(Self {
            path,
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }

    fn check_path(&self) -> Result<(), Error> {
        if !self.path.is_absolute() || self.path.canonicalize()? != self.path {
            return Err(Error::Replaced);
        }
        let named = fs::symlink_metadata(&self.path)?;
        if !named.is_file() || (named.dev(), named.ino()) != (self.device, self.inode) {
            return Err(Error::Replaced);
        }
        Ok(())
    }

    pub(crate) fn check_connection(&self, connection: &Connection) -> Result<(), Error> {
        self.check_path()?;
        let mut moved = 1;
        connection.file_control(Some("main"), FileControl::HasMoved(&mut moved))?;
        if moved != 0 {
            return Err(Error::Replaced);
        }
        Ok(())
    }

    pub fn read<T>(&self, run: impl FnOnce(&Snapshot<'_>) -> Result<T, Error>) -> Result<T, Error> {
        self.read_snapshot(run)
    }

    pub(crate) fn read_snapshot<T, E: From<Error>>(
        &self,
        run: impl FnOnce(&Snapshot<'_>) -> Result<T, E>,
    ) -> Result<T, E> {
        self.check_path()?;
        let mut connection = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NOFOLLOW
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(Error::from)?;
        connection
            .busy_timeout(Duration::from_secs(2))
            .map_err(Error::from)?;
        connection
            .pragma_update(None, "trusted_schema", "OFF")
            .map_err(Error::from)?;
        self.check_connection(&connection)?;
        let result = {
            let snapshot = Snapshot(connection.transaction().map_err(Error::from)?);
            let result = run(&snapshot)?;
            self.check_connection(&snapshot.0)?;
            snapshot.0.rollback().map_err(Error::from)?;
            result
        };
        self.check_connection(&connection)?;
        Ok(result)
    }
}

pub struct Snapshot<'connection>(Transaction<'connection>);

impl Snapshot<'_> {
    pub(crate) fn connection(&self) -> &Connection {
        &self.0
    }

    /// Visit one authorized room in index order. The first omitted row marks a capped scan.
    pub fn room(
        &self,
        room_id: &str,
        cursor: &Cursor,
        recent: bool,
        mut visit: impl FnMut(&str) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let mut statement = self
            .0
            .prepare_cached(if recent { RECENT } else { FORWARD })?;
        let at = i64::try_from(cursor.at).map_err(|_| Error::InvalidCursor)?;
        let mut rows = statement.query(params![room_id, at, cursor.id, ROWS_PER_ROOM + 1])?;
        for _ in 0..ROWS_PER_ROOM {
            let Some(row) = rows.next()? else {
                return Ok(false);
            };
            let bytes = row
                .get_ref(0)?
                .as_str()
                .map_err(|_| Error::InvalidMessage)?;
            visit(bytes)?;
        }
        Ok(rows.next()?.is_some())
    }
}
