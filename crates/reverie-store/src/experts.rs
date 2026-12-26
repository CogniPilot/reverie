//! Expert templates, hiring settings, hires and hire requests: the console's `experts.json`.
//!
//! The file is read and written as the console's `ExpertStore` does. The whole state is checked
//! against the console's schemas on every read and before every write, so a file the console calls
//! damaged is never accepted here and a state it would refuse is never written. A damaged file is
//! reported and left alone. A missing file is seeded once from the seed directory. The text is
//! `JSON.stringify(state, null, 2)` with the console's key order, published by one rename under
//! the store's lock.
mod changes;
mod check;
mod credential;
mod file;
mod modes;
mod records;
mod rows;
mod schema;
mod state;
#[cfg(test)]
mod tests;
mod transitions;

pub use changes::{Limits, PermissionChange, SavedTemplate, Settings};
pub use file::{SavedSessions, audit, read, replace, saved_sessions, update};
pub use state::{State, Usage};

use crate::StoreError;

/// A refusal the console words for the caller, with its HTTP status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub status: u16,
    pub message: String,
}

impl Refusal {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::new(400, message)
    }

    /// The console's error code for the status.
    pub fn code(&self) -> &'static str {
        match self.status {
            403 => "FORBIDDEN",
            404 => "NOT_FOUND",
            409 => "CONFLICT",
            500.. => "OPERATION_FAILED",
            _ => "INVALID_INPUT",
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Refused(Refusal),
    /// The file is not what the console's schema accepts. Nothing was changed.
    Damaged,
    /// The file names a custom CLI mode that only the console's registry can check. Nothing was changed.
    UnqualifiedMode,
    /// The change would leave a state the console's schema refuses. Nothing was changed.
    Unwritable,
    /// The store refused, or the write is unconfirmed when `StoreError::is_uncertain` says so.
    Store(StoreError),
}

impl From<Refusal> for Error {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<StoreError> for Error {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

impl Error {
    /// The refusal the console words for this failure. None for a store failure, which the
    /// caller reports as unavailable, or as unconfirmed when `StoreError::is_uncertain` says so.
    pub fn refusal(&self) -> Option<Refusal> {
        match self {
            Self::Refused(refusal) => Some(refusal.clone()),
            Self::Damaged => Some(Refusal::new(
                503,
                "experts.json is damaged; fix or move it aside (nothing was changed)",
            )),
            Self::UnqualifiedMode => Some(Refusal::new(
                503,
                "experts.json names a custom CLI mode this Office cannot check yet (nothing was changed)",
            )),
            Self::Unwritable => Some(Refusal::new(
                500,
                "The experts change was refused (nothing was changed)",
            )),
            Self::Store(_) => None,
        }
    }
}

/// What a caller is told when the store could not be reached and nothing was changed.
pub const UNAVAILABLE: &str = "Experts are unavailable";
/// What a caller is told when a write may or may not have reached the disk.
pub const UNCONFIRMED: &str =
    "The experts change could not be confirmed. Refresh before trying again.";
