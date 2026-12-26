//! The mux registry as it crosses the lanes and as the owner publishes it.
//!
//! A saved row belongs to the console's own shape: its properties and their order are what
//! `mux-sessions.json` holds, and the owner neither names nor reorders them. A row therefore
//! crosses as one JSON object in the order the console wrote it.
use super::{Registration, SessionId};
use reverie_core::revision::Generation;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

/// One JSON object, kept as the text its writer gave.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(try_from = "Box<RawValue>", into = "Box<RawValue>")]
pub struct Document(Box<RawValue>);

impl Document {
    /// `text` as a document, when it is one JSON object.
    pub fn parse(text: String) -> Option<Self> {
        RawValue::from_string(text)
            .ok()
            .and_then(|raw| Self::try_from(raw).ok())
    }

    pub fn get(&self) -> &str {
        self.0.get()
    }
}

impl TryFrom<Box<RawValue>> for Document {
    type Error = &'static str;

    fn try_from(raw: Box<RawValue>) -> Result<Self, Self::Error> {
        if raw.get().starts_with('{') {
            Ok(Self(raw))
        } else {
            Err("terminal lane document")
        }
    }
}

impl From<Document> for Box<RawValue> {
    fn from(document: Document) -> Self {
        document.0
    }
}

impl PartialEq for Document {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

/// The exclusive claim one create or respawn holds on a session id while it runs.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Mutation {
    pub session_id: SessionId,
    pub serial: u64,
}

/// One registered session as the owner publishes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Published {
    pub registration: Registration,
    /// The generation at which this row was registered. A respawn advances the registration
    /// and keeps `born`, so the console keeps one object for the row across respawns.
    pub born: Generation,
    pub row: Document,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PublishedWire {
    session_id: SessionId,
    generation: u64,
    born: u64,
    row: Document,
}

impl Serialize for Published {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        PublishedWire {
            session_id: self.registration.session_id.clone(),
            generation: self.registration.generation.get(),
            born: self.born.get(),
            row: self.row.clone(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Published {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = PublishedWire::deserialize(deserializer)?;
        let generation = |value| {
            Generation::try_new(value)
                .map_err(|_| serde::de::Error::custom("terminal lane generation"))
        };
        let published = Self {
            registration: Registration {
                session_id: wire.session_id,
                generation: generation(wire.generation)?,
            },
            born: generation(wire.born)?,
            row: wire.row,
        };
        if published.born.get() > published.registration.generation.get() {
            return Err(serde::de::Error::custom("terminal lane registration"));
        }
        Ok(published)
    }
}

/// The exit tmux reported for a pane, and how many reads in a row agreed on it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Exit {
    pub mux_name: String,
    pub status: Option<f64>,
    pub signal: Option<f64>,
    pub at: f64,
    pub reads: u32,
}

/// The publication of `mux-sessions.json`: its grant selector and the writer's status.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Metadata {
    pub resource_id: String,
    pub status: Document,
}

/// Everything the console reads about the mux registry without asking.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Mux {
    pub sessions: Vec<Published>,
    /// The claims that are still good. A claim the registry revoked is absent.
    pub mutations: Vec<Mutation>,
    pub exits: Vec<Exit>,
    /// The registrations the owner ended on its own account, most recent last and at most a
    /// few dozen. A row the console holds that vanished under one of these was ended, not lost.
    pub ended: Vec<Registration>,
    pub metadata: Metadata,
}

/// What a registry reconciliation found.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reconciled {
    pub alive: Vec<SessionId>,
    pub dead: Vec<SessionId>,
    pub discovered: Vec<SessionId>,
}

/// How a flush of the saved file ended.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Flushed {
    Saved,
    /// The write failed before it replaced the file and is tried again automatically.
    Deferred,
    /// The outcome of a write is unknown; an incident is open.
    Unconfirmed,
}

/// How the repair of a publication incident ended.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Repaired {
    Reconciled { receipt: Document },
    Changed,
    Busy,
    Unconfirmed,
}
