//! Employee journal records and the installed SQLite contract.
mod draft;
mod import;
mod outcome;
mod payload;
mod read;
mod schema;
#[cfg(test)]
mod tests;
mod write;

pub use draft::validate_draft;
pub use import::{ImportOutcome, ImportReply, ImportRequest};
pub use read::ReadRequest;
pub use write::{Committed, Refused, SaveReply, SaveRequest, VisibleMessage, decode_observation};

use rusqlite::Connection;
use std::{fmt, io, path::Path};

pub struct Journal {
    db: Connection,
}

impl Journal {
    pub fn open(path: &Path) -> Result<Self, Error> {
        Ok(Self {
            db: schema::open(path)?,
        })
    }
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Sqlite(rusqlite::Error),
    Json(serde_json::Error),
    InvalidStoredPayload,
    InvalidObservation,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(formatter),
            Self::Sqlite(error) => error.fmt(formatter),
            Self::Json(error) => error.fmt(formatter),
            Self::InvalidStoredPayload => formatter.write_str("Invalid stored journal payload"),
            Self::InvalidObservation => formatter.write_str("Invalid journal chat observation"),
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
