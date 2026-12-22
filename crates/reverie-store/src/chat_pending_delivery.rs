//! Durable queued and uncertain terminal submissions. The delivery worker owns
//! when to change a receipt; this store owns atomic writes and recovery.

mod claim;
mod native;
mod open;

pub use claim::WakeClaim;
use rusqlite::{Connection, Row, Transaction, TransactionBehavior, params, params_from_iter};
use std::{fmt, io, path::PathBuf};

const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS pending (
    id TEXT PRIMARY KEY, sessionId TEXT NOT NULL, roomId TEXT NOT NULL, messageId TEXT NOT NULL,
    passive INTEGER NOT NULL, at REAL NOT NULL, state TEXT NOT NULL CHECK(state IN ('queued', 'uncertain'))
);
CREATE INDEX IF NOT EXISTS pending_session ON pending(sessionId, roomId, messageId);
PRAGMA user_version = 1;";

const LIMIT: i64 = 50_000;
const INSERT: &str = "INSERT INTO pending
    SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7 WHERE (SELECT count(*) FROM pending) < ?8";

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    Refused(&'static str),
    Format(&'static str),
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

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Sqlite(error) => error.fmt(formatter),
            Self::Refused(reason) | Self::Format(reason) => formatter.write_str(reason),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum State {
    Queued,
    Uncertain,
}

impl State {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "queued" => Some(Self::Queued),
            "uncertain" => Some(Self::Uncertain),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Uncertain => "uncertain",
        }
    }
}

pub struct Receipt {
    pub id: String,
    pub session_id: String,
    pub room_id: String,
    pub message_id: String,
    pub passive: bool,
    pub at: f64,
    pub state: State,
}

pub(crate) const NATIVE_POST: &str = "native-post-v1:";

impl Receipt {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let state: String = row.get(6)?;
        Ok(Self {
            id: row.get(0)?,
            session_id: row.get(1)?,
            room_id: row.get(2)?,
            message_id: row.get(3)?,
            passive: row.get::<_, i64>(4)? == 1,
            at: row.get(5)?,
            state: State::parse(&state).ok_or(rusqlite::Error::InvalidQuery)?,
        })
    }
}

pub struct Store {
    db: Connection,
    path: PathBuf,
    identity: (u64, u64),
}

impl Store {
    pub fn list(&self) -> Result<Vec<Receipt>, Error> {
        let mut rows = self.db.prepare_cached(
            "SELECT id, sessionId, roomId, messageId, passive, at, state FROM pending ORDER BY rowid",
        )?;
        let mut receipts = rows
            .query_map([], Receipt::read)?
            .collect::<Result<Vec<_>, _>>()?;
        self.filter_native(&mut receipts)?;
        Ok(receipts)
    }

    pub fn add(&self, entry: &Receipt) -> Result<(), Error> {
        // Check the limit and insert in one write, including when two handles are open.
        let inserted = self.db.prepare_cached(INSERT)?.execute(params![
            entry.id,
            entry.session_id,
            entry.room_id,
            entry.message_id,
            entry.passive,
            entry.at,
            entry.state.as_str(),
            LIMIT
        ])?;
        if inserted == 0 {
            return Err(Error::Refused(
                "Pending delivery limit reached; inspect unconfirmed submissions before resuming",
            ));
        }
        Ok(())
    }

    /// Requeue only when the terminal adapter proved it did not issue the wake.
    pub fn requeue_unissued(&mut self, session: &str, ids: &[String]) -> Result<(), Error> {
        self.batch(
            ids,
            "UPDATE pending SET state = 'queued'
             WHERE sessionId = ?1 AND id = ?2 AND state = 'uncertain'",
            |statement, id| statement.execute(params![session, id]),
        )
    }

    pub fn remove(&mut self, ids: &[String]) -> Result<(), Error> {
        self.batch(ids, "DELETE FROM pending WHERE id = ?1", |statement, id| {
            statement.execute([id])
        })
    }

    pub fn acknowledge(&mut self, session: &str, room: &str, ids: &[String]) -> Result<(), Error> {
        self.batch(
            ids,
            "DELETE FROM pending WHERE sessionId = ?1 AND roomId = ?2 AND messageId = ?3",
            |statement, id| statement.execute(params![session, room, id]),
        )
    }

    pub fn forget(
        &self,
        session: Option<&str>,
        room: Option<&str>,
        message: Option<&str>,
    ) -> Result<(), Error> {
        let (columns, values): (Vec<_>, Vec<_>) = [
            ("sessionId = ?", session),
            ("roomId = ?", room),
            ("messageId = ?", message),
        ]
        .into_iter()
        .filter_map(|(column, value)| value.map(|value| (column, value)))
        .unzip();
        if columns.is_empty() {
            return Err(Error::Refused("A delivery identity is required"));
        }
        let sql = format!("DELETE FROM pending WHERE {}", columns.join(" AND "));
        self.db
            .prepare_cached(&sql)?
            .execute(params_from_iter(values))?;
        Ok(())
    }

    pub fn probe(&mut self) -> Result<(), Error> {
        let id = format!(
            "probe-{}",
            crate::private_fs::random_uuid()
                .map_err(|_| Error::Refused("Pending delivery probe could not obtain entropy"))?
        );
        let txn = self.write()?;
        txn.execute(
            "INSERT INTO pending VALUES (?, '', '', '', 0, 0, 'queued')",
            [&id],
        )?;
        txn.execute("DELETE FROM pending WHERE id = ?", [&id])?;
        Ok(txn.commit()?)
    }

    fn write(&mut self) -> Result<Transaction<'_>, Error> {
        Ok(self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?)
    }

    fn batch(
        &mut self,
        ids: &[String],
        sql: &str,
        mut execute: impl FnMut(&mut rusqlite::Statement<'_>, &str) -> rusqlite::Result<usize>,
    ) -> Result<(), Error> {
        if ids.is_empty() {
            return Ok(());
        }
        let txn = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        open::check_open_file(&self.path, self.identity, &txn)?;
        {
            let mut statement = txn.prepare_cached(sql)?;
            for id in ids {
                execute(&mut statement, id)?;
            }
        }
        open::check_open_file(&self.path, self.identity, &txn)?;
        Ok(txn.commit()?)
    }
}
