//! Bounded transfers of complete private-lane request and reply documents.
use super::RequestId;
use serde::{Deserialize, Serialize};

/// Even the longest decimal UTF-16 units leave room for the enclosing frame.
pub const PART_UNITS: usize = 4096;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Transfer {
    Begin {
        units: u64,
    },
    Append {
        handle: RequestId,
        offset: u64,
        units: Vec<u16>,
    },
    Commit {
        handle: RequestId,
    },
    Inspect {
        handle: RequestId,
    },
    Part {
        handle: RequestId,
        offset: u64,
    },
    Release {
        handle: RequestId,
        accepted: bool,
    },
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum TransferReply {
    Upload { handle: RequestId },
    Appended { units: u64 },
    Download { handle: RequestId, units: u64 },
    Part { units: Vec<u16> },
    Released,
}
