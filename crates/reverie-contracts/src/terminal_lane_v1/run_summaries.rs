//! Run summaries use bounded frames without restricting the original document size.
use super::RequestId;
use serde::{Deserialize, Serialize};

/// Even the longest decimal UTF-16 units leave room for the enclosing frame.
pub const PART_UNITS: usize = 4096;

/// Preserve every JavaScript number, including non-finite values and negative zero.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Number(pub [u8; 8]);

impl Number {
    pub fn value(self) -> f64 {
        f64::from_le_bytes(self.0)
    }
}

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

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Request {
    Registry(RegistryRequest),
    Run {
        handle: RequestId,
        request: RunRequest,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RegistryRequest {
    Create,
    Size {
        owner: RequestId,
    },
    Open {
        owner: RequestId,
        id: Vec<u16>,
        name: Vec<u16>,
        now: Number,
        replace: bool,
    },
    Get {
        owner: RequestId,
        id: Vec<u16>,
    },
    Ids {
        owner: RequestId,
    },
    Finish {
        owner: RequestId,
        id: Vec<u16>,
        now: Number,
    },
    Clear {
        owner: RequestId,
    },
    Release {
        owner: RequestId,
    },
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum RunRequest {
    Summary {
        now: Number,
    },
    Recent {
        count: u32,
    },
    Name {
        name: Vec<u16>,
    },
    Activity {
        active: bool,
        now: Number,
    },
    Tokens {
        input: Number,
        output: Number,
        now: Number,
    },
    Maintenance {
        compact: bool,
        tokens: Number,
        threshold: Number,
        now: Number,
    },
    Start {
        mode: Vec<u16>,
        directory: Vec<u16>,
        now: Number,
    },
    Error {
        title: Vec<u16>,
        details: Option<Vec<u16>>,
        now: Number,
    },
    Hook {
        event: Vec<u16>,
        details: Option<Vec<u16>>,
        metadata: String,
        now: Number,
    },
    Release,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum Reply {
    Registry(RequestId),
    Run(Option<RequestId>),
    Size(u32),
    Ids(Vec<Vec<u16>>),
    Json(String),
    Failure(String),
    Complete,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worst_case_parts_fit_the_unchanged_terminal_frame() {
        let handle = RequestId::try_new(reverie_core::revision::JS_SAFE_MAX).unwrap();
        let read = super::super::Read::RunSummaries {
            request: Transfer::Append {
                handle,
                offset: reverie_core::revision::JS_SAFE_MAX,
                units: vec![u16::MAX; PART_UNITS],
            },
        };
        let reply = super::super::Reply::RunSummaries {
            outcome: TransferReply::Part {
                units: vec![u16::MAX; PART_UNITS],
            },
        };
        assert!(serde_json::to_vec(&read).unwrap().len() + 128 < super::super::MAX_FRAME);
        assert!(serde_json::to_vec(&reply).unwrap().len() + 128 < super::super::MAX_FRAME);
    }

    #[test]
    fn numbers_retain_their_bits_across_json() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.0, 0.0, 1.5] {
            let number = Number(value.to_le_bytes());
            let decoded: Number =
                serde_json::from_str(&serde_json::to_string(&number).unwrap()).unwrap();
            assert_eq!(decoded.value().to_bits(), value.to_bits());
        }
    }
}
