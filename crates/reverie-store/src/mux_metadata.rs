//! Checked reads and writes of the terminal metadata document.
pub mod queue;
pub mod shell;

use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_document::Document,
    private_fs::{Directory, Stamp, owned_stamp, private_stamp},
};
use reverie_contracts::{
    js_json::{self, Value},
    terminal_api::ProviderHookBinding,
};
use reverie_core::{terminal_reconcile::local_name_fragment, terminal_registry::MuxRegistry};
use std::{
    collections::{HashMap, HashSet},
    fs::{DirBuilder, File},
    os::unix::fs::DirBuilderExt,
    path::Path,
    time::Duration,
};

const DOCUMENT: Document<'static> = Document {
    name: "mux-sessions.json",
    lock: ".mux-sessions.json.lock",
    temporary: ".mux-sessions-",
    bound: 16 * 1024 * 1024,
    stamp: metadata_stamp,
};
const RESTORED_PREFIX: &str = "restored-";
const MALFORMED: StoreError = StoreError::Refused(StoreFault::PrivateFile);

/// Replace the observation snapshot under the same private document lock used
/// by other native publishers. The observation confers no terminal authority.
pub fn publish(root: &Path, bytes: &[u8], current: impl Fn() -> bool) -> Result<()> {
    publish_revision(root, bytes, Revision::Any, current)
}

enum Revision<'a> {
    Any,
    Exact(Option<&'a [u8]>),
}

fn publish_revision(
    root: &Path,
    bytes: &[u8],
    revision: Revision<'_>,
    current: impl Fn() -> bool,
) -> Result<()> {
    need(root.is_absolute(), StoreFault::InvalidPath)?;
    need(bytes.len() <= DOCUMENT.bound, StoreFault::StoreBound)?;
    SavedMuxSessions::decode(bytes)?;
    need(current(), StoreFault::Changed)?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(root)
        .map_err(StoreError::io)?;
    let directory = Directory::open_owner_writable(root)?;
    DOCUMENT.transact(directory, Duration::ZERO, |dir, lock, attempted| {
        let before = DOCUMENT.load(dir)?;
        if let Revision::Exact(expected) = revision {
            need(before.existing() == expected, StoreFault::Changed)?;
        }
        DOCUMENT
            .publish_checked(dir, lock, &before, bytes, attempted, || {
                need(current(), StoreFault::Changed)
            })
            .map(|_| ())
    })
}

fn metadata_stamp(file: &File) -> Result<Stamp> {
    let stamp = owned_stamp(file)?;
    need(stamp.allows_owner_append(), StoreFault::PrivateFile)?;
    Ok(stamp)
}

/// A disk observation, suitable for restoring the registry's metadata.
/// The caller must independently establish authority over any terminal.
pub struct SavedMuxSessions {
    rows: MuxRegistry<js_json::Object>,
    duplicate_count: usize,
    ambiguous: HashSet<Vec<u16>>,
}

/// A persisted binding still needs to be checked against the live Office tmux socket.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavedPaneBinding {
    pub mux_name: String,
    pub pid: i32,
    pub remote: bool,
    pub(crate) owner: Option<Vec<u16>>,
}

impl SavedPaneBinding {
    pub fn owner(&self) -> Option<&[u16]> {
        self.owner.as_deref()
    }

    pub fn from_fields<'a>(field: impl Fn(&str) -> Option<&'a Value>) -> Option<Self> {
        if !matches!(field("discovered"), None | Some(Value::Bool(false))) {
            return None;
        }
        let (Some(Value::String(name)), Some(Value::Number(pid))) =
            (field("muxName"), field("pid"))
        else {
            return None;
        };
        let mux_name = String::from_utf16(name).ok()?;
        local_name_fragment(&mux_name)?;
        let pid = *pid as i32;
        let owner = match field("owner") {
            Some(Value::String(owner)) => Some(owner.clone()),
            None | Some(Value::Null) => None,
            _ => return None,
        };
        (pid > 0).then(|| Self {
            mux_name,
            pid,
            remote: !matches!(field("remote"), None | Some(Value::Null)),
            owner,
        })
    }
}

impl SavedMuxSessions {
    pub fn read(root: &Path) -> Result<Self> {
        Self::read_document(root, &DOCUMENT)
    }

    /// A hook publication is useful only from a private file and for a local Office pane.
    pub fn read_provider_hooks(
        root: &Path,
        id: &str,
    ) -> Result<Option<(SavedPaneBinding, ProviderHookBinding)>> {
        let document = Document {
            stamp: private_stamp,
            ..DOCUMENT
        };
        let sessions = Self::read_document(root, &document)?;
        Ok(sessions.provider_hooks(id))
    }

    fn read_document(root: &Path, document: &Document<'_>) -> Result<Self> {
        let snapshot = document.read_from(Directory::open_owner_writable(root)?)?;
        let Some(raw) = snapshot.existing() else {
            return Self::restore(Vec::new());
        };
        Self::decode(raw)
    }

    fn decode(raw: &[u8]) -> Result<Self> {
        let text = std::str::from_utf8(raw).map_err(|_| MALFORMED)?;
        let Value::Array(rows) = js_json::parse(text, 80).map_err(|_| MALFORMED)? else {
            return Err(MALFORMED);
        };
        Self::restore(rows)
    }

    fn provider_hooks(&self, id: &str) -> Option<(SavedPaneBinding, ProviderHookBinding)> {
        let pane = self.pane_binding(id)?;
        if pane.remote {
            return None;
        }
        let row = self.rows.get(&id.encode_utf16().collect::<Vec<_>>())?;
        if !matches!(row.get("docker"), None | Some(Value::Null)) {
            return None;
        }
        let Value::Object(record) = row.get("localProviderHooks")? else {
            return None;
        };
        if record.len() != 2 {
            return None;
        }
        let digest = |name| match record.get(name)? {
            Value::String(text) => String::from_utf16(text).ok(),
            _ => None,
        };
        Some((
            pane,
            ProviderHookBinding::new(digest("pane")?, digest("generation")?)?,
        ))
    }

    fn restore(rows: Vec<Value>) -> Result<Self> {
        let mut saved = Self {
            rows: MuxRegistry::default(),
            duplicate_count: 0,
            ambiguous: HashSet::new(),
        };
        let mut by_name = HashMap::new();
        let mut seen = HashSet::new();
        for value in rows {
            let Value::Object(mut row) = value else {
                return Err(MALFORMED);
            };
            let Some(Value::String(id)) = row.get("sessionId") else {
                return Err(MALFORMED);
            };
            validate_saved_pid(row.get("pid"))?;
            let id = id.clone();
            let name = match row.get("muxName") {
                Some(Value::String(name)) if !name.is_empty() => Some(name.clone()),
                _ => None,
            };
            if !seen.insert(id.clone()) {
                saved.ambiguous.insert(id.clone());
            }
            if !saved.accept(&mut by_name, &id, name) {
                continue;
            }
            row.remove_named("tmuxSocket");
            saved.rows.insert(id, row);
        }
        Ok(saved)
    }

    fn accept(
        &mut self,
        by_name: &mut HashMap<Vec<u16>, Vec<u16>>,
        id: &[u16],
        name: Option<Vec<u16>>,
    ) -> bool {
        let Some(name) = name else {
            return true;
        };
        if let Some(prior) = by_name.get(&name) {
            self.duplicate_count += 1;
            if !is_restored_id(id) && !is_restored_id(prior) {
                self.ambiguous.extend([id.to_vec(), prior.clone()]);
            }
            if is_restored_id(id) || !is_restored_id(prior) {
                return false;
            }
            self.rows.remove(prior);
        }
        by_name.insert(name, id.to_vec());
        true
    }

    pub fn duplicate_count(&self) -> usize {
        self.duplicate_count
    }

    pub fn pane_binding(&self, session_id: &str) -> Option<SavedPaneBinding> {
        let id: Vec<_> = session_id.encode_utf16().collect();
        if is_restored_id(&id) || self.ambiguous.contains(&id) {
            return None;
        }
        let row = self.rows.get(&id)?;
        SavedPaneBinding::from_fields(|key| row.get(key))
    }

    pub fn into_json(self) -> String {
        let mut json = String::new();
        js_json::stringify(
            &Value::Array(self.into_rows().map(Value::Object).collect()),
            &mut json,
        );
        json
    }

    pub(crate) fn row(&self, session_id: &str) -> Option<&js_json::Object> {
        self.rows
            .get(&session_id.encode_utf16().collect::<Vec<_>>())
    }

    /// Every accepted row with its session ID, in registry order.
    pub fn rows(&self) -> impl Iterator<Item = (&[u16], &js_json::Object)> {
        self.rows.iter()
    }

    pub fn into_rows(self) -> impl Iterator<Item = js_json::Object> {
        self.rows.into_rows()
    }
}

fn validate_saved_pid(value: Option<&Value>) -> Result<()> {
    match value {
        None | Some(Value::Null) => Ok(()),
        Some(Value::Number(pid))
            if pid.fract() == 0.0 && (0.0..=f64::from(i32::MAX)).contains(pid) =>
        {
            Ok(())
        }
        _ => Err(MALFORMED),
    }
}

fn is_restored_id(id: &[u16]) -> bool {
    id.iter()
        .copied()
        .take(RESTORED_PREFIX.len())
        .eq(RESTORED_PREFIX.encode_utf16())
}
