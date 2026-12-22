//! Preserve authorship of legacy messages after a plan or session move.
mod pending;

use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_document::{Document, Snapshot},
    private_fs::{Directory, private_stamp},
};
pub(crate) use pending::{Draft, with_lock};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::office_access::employee::Caller;
use serde::Deserialize;
use std::{
    cell::OnceCell,
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
};

const RETIRED: Document<'static> = Document {
    name: "chatrooms.json.retired.json",
    lock: ".retired-senders.lock",
    temporary: ".retired-senders-",
    bound: 4 * 1024 * 1024,
    stamp: private_stamp,
};

/// Read the unchanged bytes that a later publication must still observe.
pub fn read_wire(path: &Path) -> Result<Option<String>> {
    let (root, document) = retirement_document(path)?;
    let observed = document.read_from(Directory::open_owner_writable(root)?)?;
    wire_from(observed)
}

fn wire_from(observed: Snapshot) -> Result<Option<String>> {
    if observed.existing().is_none() {
        return Ok(None);
    }
    let wire = String::from_utf8(observed.bytes)
        .map_err(|_| StoreError::Refused(StoreFault::PrivateFile))?;
    require_ledger(&wire)?;
    Ok(Some(wire))
}

/// Publish the installed retirement ledger once, or confirm its exact bytes
/// if a previous publication reached disk before an acknowledgement was lost.
pub fn publish(path: &Path, expected: Option<&str>, wire: &str) -> Result<()> {
    with_lock(path, |mut ledger| ledger.publish(expected, wire))
}

fn require_ledger(wire: &str) -> Result<()> {
    need(
        matches!(js_json::parse_unique(wire, 128), Ok(Value::Array(_))),
        StoreFault::PrivateFile,
    )
}

fn retirement_document(path: &Path) -> Result<(&Path, Document<'_>)> {
    let root = path
        .parent()
        .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.ends_with(".retired.json"))
        .ok_or(StoreError::Refused(StoreFault::InvalidPath))?;
    Ok((root, Document { name, ..RETIRED }))
}

pub(crate) struct RetiredSenders {
    root: PathBuf,
    read: OnceCell<RetiredSnapshot>,
}

struct RetiredSnapshot {
    snapshot: Snapshot,
    rows: HashMap<String, Option<Retired>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Retired {
    session_id: String,
    successor_id: Option<String>,
    owner: Option<String>,
    rooms: Option<Vec<serde::de::IgnoredAny>>,
    at: Option<f64>,
}

/// The retired sessions of the primary Office, the most recently retired first.
pub fn retired_sessions(root: &Path) -> Result<Vec<String>> {
    let snapshot =
        Directory::open_owner_writable(root).and_then(|directory| RETIRED.read_from(directory))?;
    let mut retired: Vec<_> = records(&snapshot)?
        .into_iter()
        .filter(|row| row.rooms.is_some() && row.owner.is_none())
        .collect();
    retired.sort_by(|left, right| right.at.unwrap_or(0.).total_cmp(&left.at.unwrap_or(0.)));
    Ok(retired.into_iter().map(|row| row.session_id).collect())
}

fn records(snapshot: &Snapshot) -> Result<Vec<Retired>> {
    Ok(snapshot
        .existing()
        .map(serde_json::from_slice)
        .transpose()
        .map_err(|error| StoreError::io(io::Error::other(error)))?
        .unwrap_or_default())
}

impl RetiredSenders {
    pub(crate) fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            read: OnceCell::new(),
        }
    }

    pub(crate) fn current(&self) -> bool {
        self.read.get().is_none_or(|file| file.current(&self.root))
    }

    pub(crate) fn own_predecessor(&self, from: &Object, actor: &Caller) -> Result<bool> {
        let text = |value: &Value| match value {
            Value::String(units) => String::from_utf16(units).ok(),
            _ => None,
        };
        if from.get("kind").and_then(text).as_deref() != Some("agent")
            || matches!(from.get("employeeId"), Some(Value::String(id)) if !id.is_empty())
        {
            return Ok(false);
        }
        let Some(start) = from.get("sessionId").and_then(text) else {
            return Ok(false);
        };
        self.predecessor(&start, actor)
    }

    pub(crate) fn predecessor(&self, start: &str, actor: &Caller) -> Result<bool> {
        if self.read.get().is_none() {
            let _ = self.read.set(RetiredSnapshot::open(&self.root)?);
        }
        Ok(self
            .read
            .get()
            .is_some_and(|file| file.successor(start, actor)))
    }
}

impl RetiredSnapshot {
    fn open(root: &Path) -> Result<Self> {
        let snapshot = Directory::open_owner_writable(root)
            .and_then(|directory| RETIRED.read_from(directory))?;
        let mut rows = HashMap::new();
        for row in records(&snapshot)?
            .into_iter()
            .filter(|row| row.rooms.is_some())
        {
            rows.entry(row.session_id.clone())
                .and_modify(|row| *row = None)
                .or_insert(Some(row));
        }
        Ok(Self { snapshot, rows })
    }

    fn current(&self, root: &Path) -> bool {
        (|| {
            let dir = Directory::open_owner_writable(root)?;
            let stamp = dir.stamp(RETIRED.name)?;
            dir.close()?;
            Ok::<_, crate::error::StoreError>(stamp.as_ref() == self.snapshot.stamp())
        })()
        .unwrap_or(false)
    }

    fn successor<'a>(&'a self, mut session: &'a str, actor: &Caller) -> bool {
        let mut visited = HashSet::new();
        while visited.len() < 256 && visited.insert(session) {
            let Some(link) = self.rows.get(session) else {
                return session == actor.session();
            };
            let Some(row) = link.as_ref() else {
                return false;
            };
            if row.owner.as_deref() != actor.owner() {
                return false;
            }
            let Some(next) = row.successor_id.as_deref().filter(|id| !id.is_empty()) else {
                return false;
            };
            session = next;
        }
        false
    }
}

/// The owner's list of retired sessions, newest first. A session is restorable while the office still saves it.
pub fn owner_view(root: &Path) -> Result<serde_json::Value> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Room {
        room_id: String,
        room_name: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Row {
        session_id: String,
        name: String,
        successor_id: String,
        at: f64,
        rooms: Vec<Room>,
    }
    let invalid = || StoreError::Refused(StoreFault::PrivateFile);
    let mut rows: Vec<Row> = match read_wire(&root.join(RETIRED.name))? {
        Some(wire) => serde_json::from_str(&wire).map_err(|_| invalid())?,
        None => Vec::new(),
    };
    let saved = crate::main_state::sessions(root)?.unwrap_or_default();
    rows.sort_by(|a, b| b.at.total_cmp(&a.at));
    let retired = rows
        .into_iter()
        .map(|row| {
            let restorable = saved.get(&row.session_id).is_some();
            serde_json::json!({
                "sessionId": row.session_id,
                "name": row.name,
                "successorId": row.successor_id,
                "at": row.at,
                "rooms": row.rooms.into_iter().map(|room| serde_json::json!({"id": room.room_id, "name": room.room_name})).collect::<Vec<_>>(),
                "restorable": restorable,
            })
        })
        .collect::<Vec<_>>();
    Ok(serde_json::json!({ "retired": retired }))
}

/// The sessions the ledger holds as retired.
pub(crate) fn retired_ids(root: &Path) -> Result<HashSet<String>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Row {
        session_id: String,
    }
    let Some(wire) = read_wire(&root.join(RETIRED.name))? else {
        return Ok(HashSet::new());
    };
    let rows: Vec<Row> =
        serde_json::from_str(&wire).map_err(|_| StoreError::Refused(StoreFault::PrivateFile))?;
    Ok(rows.into_iter().map(|row| row.session_id).collect())
}
