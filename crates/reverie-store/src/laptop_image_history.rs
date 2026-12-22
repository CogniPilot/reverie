//! The installed laptop image evidence, shared by the paired and standalone Office.
use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_document::{Document, Edit, Snapshot},
    private_fs::{Directory, Stamp, owned_stamp},
};
use reverie_contracts::worker_image_switch::WorkerImageId;
use reverie_core::operations::JournalDigest;
use serde::{Deserialize, Serialize};
use std::{
    cmp::Reverse,
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

pub const FILE_NAME: &str = "docker-laptop-images.json";
const PURPOSE: &str = "reverie-laptop-images-v1";
const GOOD_LIMIT: usize = 8;
const REFUTED_LIMIT: usize = 16;
const MAX_PENDING: usize = 32;
const CONFIRM_AGAIN_MS: u64 = 6 * 60 * 60_000;
const INVALID: StoreError = StoreError::Refused(StoreFault::PrivateFile);
const HISTORY: Document<'static> = Document {
    name: FILE_NAME,
    lock: ".docker-laptop-images.lock",
    temporary: ".docker-laptop-images-",
    bound: 64 * 1024,
    stamp: history_stamp,
};

fn history_stamp(file: &std::fs::File) -> Result<Stamp> {
    let stamp = owned_stamp(file)?;
    need(stamp.allows_owner_append(), StoreFault::PrivateFile)?;
    Ok(stamp)
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Confirmation {
    image_id: String,
    client_manifest_digest: String,
    tools_manifest_digest: String,
    confirmed_at: u64,
}

impl Confirmation {
    fn valid(&self) -> bool {
        WorkerImageId::parse(&self.image_id).is_ok()
            && JournalDigest::parse(&self.client_manifest_digest).is_ok()
            && JournalDigest::parse(&self.tools_manifest_digest).is_ok()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct History {
    version: u8,
    purpose: String,
    known_good: Vec<Confirmation>,
    refuted: Vec<String>,
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "optional_key",
        default
    )]
    told: Option<String>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            version: 1,
            purpose: PURPOSE.to_owned(),
            known_good: Vec::new(),
            refuted: Vec::new(),
            told: None,
        }
    }
}

impl History {
    pub fn read(root: &Path) -> Result<Self> {
        Self::observe(root)?.ok_or(INVALID)
    }

    /// Decode established history under file custody. A malformed owned file
    /// contributes no recorded observations and can be repaired by new evidence.
    pub fn observe(root: &Path) -> Result<Option<Self>> {
        let snapshot = HISTORY.read_from(Directory::open_owner_writable(root)?)?;
        Ok(Self::decode(&snapshot))
    }

    pub fn confirmed(&self) -> &[Confirmation] {
        &self.known_good
    }

    pub fn is_refuted(&self, image_id: &str) -> bool {
        self.refuted.iter().any(|image| image == image_id)
    }

    fn decode(snapshot: &Snapshot) -> Option<Self> {
        let Some(bytes) = snapshot.existing() else {
            return Some(Self::default());
        };
        let record: Self = serde_json::from_slice(bytes).ok()?;
        (record.version == 1
            && record.purpose == PURPOSE
            && record.known_good.len() <= GOOD_LIMIT
            && record.known_good.iter().all(Confirmation::valid)
            && record.refuted.len() <= REFUTED_LIMIT
            && record
                .refuted
                .iter()
                .all(|id| WorkerImageId::parse(id).is_ok())
            && record.told.as_deref().is_none_or(valid_key))
        .then_some(record)
    }

    fn change(&mut self, change: &Change) -> bool {
        match change {
            Change::Confirm { entry } => self.confirm(entry),
            Change::Refute { image_id } => self.refute(image_id),
            Change::Tell { key } if self.told != *key => {
                self.told.clone_from(key);
                true
            }
            Change::Tell { .. } => false,
        }
    }

    fn confirm(&mut self, entry: &Confirmation) -> bool {
        if self.is_refuted(&entry.image_id)
            || self.known_good.iter().any(|existing| {
                existing.image_id == entry.image_id
                    && existing.client_manifest_digest == entry.client_manifest_digest
                    && existing.tools_manifest_digest == entry.tools_manifest_digest
                    && entry.confirmed_at.saturating_sub(existing.confirmed_at) < CONFIRM_AGAIN_MS
            })
        {
            return false;
        }
        self.known_good
            .retain(|existing| existing.image_id != entry.image_id);
        self.known_good.insert(0, entry.clone());
        self.known_good
            .sort_by_key(|existing| Reverse(existing.confirmed_at));
        self.known_good.truncate(GOOD_LIMIT);
        true
    }

    fn refute(&mut self, image_id: &str) -> bool {
        if self.is_refuted(image_id)
            && !self
                .known_good
                .iter()
                .any(|entry| entry.image_id == image_id)
        {
            return false;
        }
        self.known_good.retain(|entry| entry.image_id != image_id);
        self.refuted.retain(|id| id != image_id);
        self.refuted.insert(0, image_id.to_owned());
        self.refuted.truncate(REFUTED_LIMIT);
        true
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Change {
    Confirm { entry: Confirmation },
    Refute { image_id: String },
    Tell { key: Option<String> },
}

impl Change {
    fn valid(&self) -> bool {
        match self {
            Self::Confirm { entry } => entry.valid(),
            Self::Refute { image_id } => WorkerImageId::parse(image_id).is_ok(),
            Self::Tell { key } => key.as_deref().is_none_or(valid_key),
        }
    }

    fn image(&self) -> Option<&str> {
        match self {
            Self::Confirm { entry } => Some(&entry.image_id),
            Self::Refute { image_id } => Some(image_id),
            Self::Tell { .. } => None,
        }
    }
}

pub struct Store {
    root: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    history: History,
    pending: VecDeque<Change>,
}

impl Store {
    /// The paired Office retains its best local observations if the private file
    /// is temporarily unreadable. Invalid files never acquire filesystem authority.
    pub fn open(root: PathBuf) -> (Self, bool) {
        let loaded = History::read(&root);
        let readable = loaded.is_ok();
        let state = State {
            history: loaded.unwrap_or_default(),
            pending: VecDeque::new(),
        };
        (
            Self {
                root,
                state: Mutex::new(state),
            },
            readable,
        )
    }

    pub fn snapshot(&self) -> Result<History> {
        self.state
            .lock()
            .map(|state| state.history.clone())
            .map_err(|_| INVALID)
    }

    pub fn update(&self, change: Change) -> Result<()> {
        if !change.valid() {
            return Ok(());
        }
        let mut state = self.state.lock().map_err(|_| INVALID)?;
        if state.history.change(&change) {
            state
                .pending
                .retain(|previous| previous.image() != change.image());
            state.pending.push_back(change);
            let excess = state.pending.len().saturating_sub(MAX_PENDING);
            state.pending.drain(..excess);
        }
        if state.pending.is_empty() {
            return Ok(());
        }
        let dir = Directory::open_owner_writable(&self.root)?;
        let history = HISTORY.update_from(dir, Duration::ZERO, |snapshot| state.merge(snapshot))?;
        state.history = history;
        state.pending.clear();
        Ok(())
    }
}

impl State {
    fn merge(&self, snapshot: &Snapshot) -> Result<Edit<History>> {
        let mut history = History::decode(snapshot).unwrap_or_default();
        let before = history.clone();
        for change in &self.pending {
            history.change(change);
        }
        if history == before {
            return Ok(Edit::Confirm(history));
        }
        let mut bytes = serde_json::to_vec(&history).map_err(|_| INVALID)?;
        bytes.push(b'\n');
        Ok(Edit::Replace(bytes, history))
    }
}

fn optional_key<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

fn valid_key(key: &str) -> bool {
    key.encode_utf16().count() <= 256
}

#[cfg(test)]
mod tests;
