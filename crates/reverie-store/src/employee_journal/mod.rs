//! Employee journal records and the installed SQLite contract.
mod agent;
mod citation;
mod draft;
mod import;
mod outcome;
mod payload;
mod read;
mod schema;
#[cfg(test)]
mod tests;
mod write;

pub use agent::{AgentJournalWrite, AgentReply, AgentRequest, JournalWriteKind, ScopedAgentRead};
pub use draft::validate_draft;
pub use import::{ImportOutcome, ImportReply, ImportRequest};
pub use read::ReadRequest;
pub use write::{Committed, Refused, SaveReply, SaveRequest, VisibleMessage, decode_observation};

pub(crate) const STARTUP_POINTERS: usize = 3;

use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::Connection;
use std::{fmt, io, path::Path};

pub struct Journal {
    db: Connection,
}

fn timestamp(ms: i64) -> Result<String, Error> {
    DateTime::<Utc>::from_timestamp_millis(ms)
        .ok_or(Error::InvalidStoredPayload)
        .map(|at| at.to_rfc3339_opts(SecondsFormat::Millis, true))
}

impl Journal {
    pub fn open(path: &Path) -> Result<Self, Error> {
        Ok(Self {
            db: schema::open(path)?,
        })
    }

    fn for_employee_read(path: &Path) -> Result<Self, Error> {
        match path.symlink_metadata() {
            Ok(_) => Ok(Self {
                db: schema::open_read_only(path)?,
            }),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                Self::open(Path::new(":memory:"))
            }
            Err(error) => Err(error.into()),
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    Json(serde_json::Error),
    InvalidStoredPayload,
    InvalidObservation,
    InvalidRead(&'static str),
    AuthorityChanged,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Sqlite(error) => error.fmt(formatter),
            Self::Json(error) => error.fmt(formatter),
            Self::InvalidStoredPayload => formatter.write_str("Invalid stored journal payload"),
            Self::InvalidObservation => formatter.write_str("Invalid journal chat observation"),
            Self::InvalidRead(message) => formatter.write_str(message),
            Self::AuthorityChanged => formatter.write_str("The journal write authority changed"),
        }
    }
}

impl std::error::Error for Error {}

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
