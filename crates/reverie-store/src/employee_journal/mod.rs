//! Employee journal records and the installed SQLite contract.
mod draft;
mod payload;

pub use draft::validate_draft;
pub use payload::{EncodedPayload, encode_payload, index_text};
