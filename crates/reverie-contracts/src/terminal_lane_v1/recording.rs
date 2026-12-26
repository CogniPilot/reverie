//! Bounded recording requests on the console's private terminal read lane.
use super::RequestId;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

const PART_UNITS: usize = 12 * 1024;

/// UTF-16 code units, including lone surrogates, encoded as little-endian bytes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecordingPart(Vec<u16>);

impl RecordingPart {
    pub const MAX_UNITS: usize = PART_UNITS;

    pub fn try_new(units: Vec<u16>) -> Option<Self> {
        (units.len() <= PART_UNITS).then_some(Self(units))
    }

    pub fn into_units(self) -> Vec<u16> {
        self.0
    }
}

impl Serialize for RecordingPart {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let bytes: Vec<_> = self.0.iter().flat_map(|unit| unit.to_le_bytes()).collect();
        serializer.serialize_str(&STANDARD.encode(bytes))
    }
}

impl<'de> Deserialize<'de> for RecordingPart {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        if encoded.len() > PART_UNITS * 8 / 3 {
            return Err(D::Error::custom("terminal recording part is too long"));
        }
        let raw = STANDARD.decode(encoded).map_err(D::Error::custom)?;
        if raw.len() % 2 != 0 || raw.len() > PART_UNITS * 2 {
            return Err(D::Error::custom("invalid terminal recording part"));
        }
        Ok(Self(
            raw.chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect(),
        ))
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RecordingRequest {
    Open {
        max_units: u32,
        trim_units: u32,
    },
    Close {
        id: RequestId,
    },
    Size {
        id: RequestId,
    },
    Read {
        id: RequestId,
        offset: u64,
        limit: u32,
        revision: u64,
    },
    Snapshot {
        id: RequestId,
    },
    ReadSnapshot {
        id: RequestId,
        offset: u64,
    },
    CloseSnapshot {
        id: RequestId,
    },
    /// Publish only after the entire append or replacement has arrived.
    Write {
        id: RequestId,
        offset: u64,
        total: u64,
        replace: bool,
        #[serde(default)]
        live: bool,
        part: RecordingPart,
    },
    Clear {
        id: RequestId,
    },
    ArmClaudeStartup {
        id: RequestId,
    },
    CancelClaudeStartup {
        id: RequestId,
        attempt: RequestId,
    },
    SelectDisplay {
        id: RequestId,
    },
    PrepareDisplay {
        id: RequestId,
    },
    RevokeDisplay {
        id: RequestId,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RecordingReply {
    Opened { id: RequestId },
    Size { length: u64, revision: u64 },
    Snapshot { id: RequestId, length: u64 },
    Display { id: RequestId },
    PreparedDisplay { id: RequestId },
    Read { part: RecordingPart },
    ClaudeStartupArmed { attempt: RequestId },
    Done,
}
