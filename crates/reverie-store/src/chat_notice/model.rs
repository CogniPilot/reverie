use crate::error::{Result, StoreError, StoreFault, need};
pub use reverie_contracts::chat_notice::Disposition;
use reverie_contracts::js_json::{self, Value};
use serde::{Deserialize, Serialize};
use serde_json::{
    Number,
    value::{RawValue, to_raw_value},
};
use sha2::{Digest, Sha256};
use std::{borrow::Borrow, collections::HashMap};

pub(super) const MAX_RECORDS: usize = 10_000;
pub(super) const MAX_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Id(Vec<u16>);

impl Borrow<[u16]> for Id {
    fn borrow(&self) -> &[u16] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: serde::Deserializer<'de>>(input: D) -> std::result::Result<Self, D::Error> {
        let raw = Box::<RawValue>::deserialize(input)?;
        match js_json::parse(raw.get(), 1) {
            Ok(Value::String(units)) if (1..=200).contains(&units.len()) => Ok(Self(units)),
            _ => Err(serde::de::Error::custom("Invalid notice identifier")),
        }
    }
}

impl Serialize for Id {
    fn serialize<S: serde::Serializer>(&self, output: S) -> std::result::Result<S::Ok, S::Error> {
        let mut text = String::new();
        js_json::stringify(&Value::String(self.0.clone()), &mut text);
        RawValue::from_string(text)
            .map_err(serde::ser::Error::custom)?
            .serialize(output)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Employee,
    Session,
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recipient {
    #[serde(deserialize_with = "nullable_id")]
    owner: Option<Id>,
    kind: Kind,
    id: Id,
}

fn nullable_id<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Id>, D::Error> {
    Option::deserialize(deserializer)
}

impl Recipient {
    pub fn primary_employee(employee: &str) -> Self {
        Self {
            owner: None,
            kind: Kind::Employee,
            id: Id(employee.encode_utf16().collect()),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Hash, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Reference {
    room_id: Id,
    message_id: Id,
    #[serde(deserialize_with = "hex_digest")]
    digest: String,
}

impl Reference {
    pub(crate) fn new(room: &str, message: &str, digest: String) -> Self {
        Self {
            room_id: Id(room.encode_utf16().collect()),
            message_id: Id(message.encode_utf16().collect()),
            digest,
        }
    }

    pub(crate) fn target(&self) -> Option<(String, String)> {
        Some((
            String::from_utf16(&self.room_id.0).ok()?,
            String::from_utf16(&self.message_id.0).ok()?,
        ))
    }

    pub(crate) fn digest(&self) -> &str {
        &self.digest
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum ProofKind {
    ExactRead,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Proof {
    kind: ProofKind,
    #[serde(deserialize_with = "hex_digest")]
    receipt_digest: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Record {
    recipient: Recipient,
    source: Reference,
    disposition: Disposition,
    recorded_at: Number,
    proof: Proof,
    #[serde(
        default,
        deserialize_with = "replacement",
        skip_serializing_if = "Option::is_none"
    )]
    replacement: Option<Reference>,
}

fn replacement<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Reference>, D::Error> {
    Reference::deserialize(deserializer).map(Some)
}

fn hex_digest<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<String, D::Error> {
    let digest = String::deserialize(deserializer)?;
    if digest.len() == 64
        && digest
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        Ok(digest)
    } else {
        Err(serde::de::Error::custom("Invalid notice digest"))
    }
}

impl Record {
    pub(crate) fn exact_read(
        recipient: Recipient,
        source: Reference,
        disposition: Disposition,
        replacement: Option<Reference>,
        at: u64,
        token: &str,
    ) -> Self {
        Self {
            recipient,
            source,
            disposition,
            recorded_at: at.into(),
            proof: Proof {
                kind: ProofKind::ExactRead,
                receipt_digest: format!("{:x}", Sha256::digest(token.as_bytes())),
            },
            replacement,
        }
    }

    pub(crate) fn resolved_reply(&self) -> serde_json::Result<Box<RawValue>> {
        #[derive(Serialize)]
        struct Reply<'a> {
            source: &'a Reference,
            attention: Attention<'a>,
        }
        #[derive(Serialize)]
        struct Attention<'a> {
            disposition: Disposition,
            proof: Recorded,
            #[serde(skip_serializing_if = "Option::is_none")]
            replacement: Option<&'a Reference>,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Recorded {
            kind: ProofKind,
            recorded_at: Number,
        }
        to_raw_value(&Reply {
            source: &self.source,
            attention: Attention {
                disposition: self.disposition,
                proof: Recorded {
                    kind: self.proof.kind,
                    recorded_at: self.recorded_at.clone(),
                },
                replacement: self.replacement.as_ref(),
            },
        })
    }

    pub(crate) fn replacement(&self) -> Option<&Reference> {
        self.replacement.as_ref()
    }

    pub fn source_digest(&self) -> &str {
        &self.source.digest
    }

    pub fn disposition(&self) -> Disposition {
        self.disposition
    }

    pub(super) fn check(&self) -> Result<()> {
        need(
            self.recorded_at
                .as_f64()
                .is_some_and(|at| at.is_finite() && at >= 0.)
                && (self.disposition == Disposition::Superseded) == self.replacement.is_some(),
            StoreFault::Changed,
        )
    }

    fn same_resolution(&self, other: &Self) -> bool {
        self.source == other.source
            && self.disposition == other.disposition
            && self.replacement == other.replacement
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct File<T> {
    #[serde(deserialize_with = "version")]
    version: u8,
    records: Vec<T>,
}

fn version<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<u8, D::Error> {
    if Number::deserialize(deserializer)?.as_f64() == Some(1.) {
        Ok(1)
    } else {
        Err(serde::de::Error::custom("Invalid notice journal version"))
    }
}

type Messages = HashMap<Id, Vec<usize>>;

#[derive(Default)]
pub struct Snapshot {
    records: Vec<Record>,
    index: HashMap<Recipient, HashMap<Id, Messages>>,
}

impl Snapshot {
    pub(super) fn parse(bytes: Option<&[u8]>) -> Result<Self> {
        let Some(bytes) = bytes else {
            return Ok(Self::default());
        };
        let file: File<Record> =
            serde_json::from_slice(bytes).map_err(|_| StoreError::Refused(StoreFault::Changed))?;
        need(file.records.len() <= MAX_RECORDS, StoreFault::Changed)?;
        let mut snapshot = Self::default();
        for record in file.records {
            record.check()?;
            snapshot.push(record);
        }
        Ok(snapshot)
    }

    pub fn source(
        &self,
        recipient: &Recipient,
        room: &[u16],
        message: &[u16],
    ) -> impl DoubleEndedIterator<Item = &Record> {
        self.index
            .get(recipient)
            .and_then(|rooms| rooms.get(room))
            .and_then(|messages| messages.get(message))
            .into_iter()
            .flatten()
            .map(|&position| &self.records[position])
    }

    pub(super) fn duplicate(&self, record: &Record) -> Option<Record> {
        self.source(
            &record.recipient,
            &record.source.room_id.0,
            &record.source.message_id.0,
        )
        .next_back()
        .filter(|current| current.same_resolution(record))
        .cloned()
    }

    pub(super) fn appended(&self, record: &Record) -> Result<Vec<u8>> {
        need(self.records.len() < MAX_RECORDS, StoreFault::StoreBound)?;
        let records = self.records.iter().chain(std::iter::once(record)).collect();
        let mut bytes = serde_json::to_vec(&File {
            version: 1,
            records,
        })
        .map_err(|_| StoreError::Refused(StoreFault::Changed))?;
        bytes.push(b'\n');
        need(bytes.len() <= MAX_BYTES, StoreFault::StoreBound)?;
        Ok(bytes)
    }

    pub(super) fn push(&mut self, record: Record) {
        self.index
            .entry(record.recipient.clone())
            .or_default()
            .entry(record.source.room_id.clone())
            .or_default()
            .entry(record.source.message_id.clone())
            .or_default()
            .push(self.records.len());
        self.records.push(record);
    }
}
