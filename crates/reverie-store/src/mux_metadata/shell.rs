//! Merge one confirmed shell pane into the existing metadata document.
use super::{DOCUMENT, MALFORMED, Revision, SavedMuxSessions, publish_revision};
use crate::{
    error::{Result, StoreError, StoreFault, need},
    private_fs::Directory,
};
use reverie_contracts::js_json::{self, Object, Value};
use std::path::Path;

const CHANGED: StoreError = StoreError::Refused(StoreFault::Changed);

pub struct ShellSnapshot {
    before: Option<Vec<u8>>,
    rows: Vec<Value>,
    selected: Option<usize>,
    pid: Option<i32>,
    id: String,
    mux_name: String,
    owner: Option<Vec<u16>>,
}

impl ShellSnapshot {
    pub fn read(root: &Path, id: &str, mux_name: &str, owner: Option<&[u16]>) -> Result<Self> {
        let document = DOCUMENT.read_from(Directory::open_owner_writable(root)?)?;
        let before = document.existing().is_some().then_some(document.bytes);
        let saved = before
            .as_deref()
            .map(SavedMuxSessions::decode)
            .transpose()?;
        let rows = rows(before.as_deref())?;
        let selected = select(&rows, id, mux_name)?;
        let pid = selected
            .map(|_| existing(saved.as_ref(), id, mux_name, owner))
            .transpose()?;
        Ok(Self {
            before,
            rows,
            selected,
            pid,
            id: id.into(),
            mux_name: mux_name.into(),
            owner: owner.map(<[u16]>::to_vec),
        })
    }

    pub fn pid(&self) -> Option<i32> {
        self.pid
    }

    pub fn current(&self, root: &Path) -> bool {
        Directory::open_owner_writable(root)
            .and_then(|dir| DOCUMENT.read_from(dir))
            .is_ok_and(|document| document.existing() == self.before.as_deref())
    }

    pub fn render(&self, pid: i32, workspace: &str, created_at: u64) -> Result<String> {
        need(pid > 0, StoreFault::Changed)?;
        let mut rows = self.rows.clone();
        let row = if let Some(index) = self.selected {
            let Value::Object(row) = &mut rows[index] else {
                return Err(MALFORMED);
            };
            row
        } else {
            rows.push(Value::Object(Object::default()));
            let Some(Value::Object(row)) = rows.last_mut() else {
                return Err(MALFORMED);
            };
            row.set("createdAt", Value::Number(created_at as f64));
            row
        };
        row.set("sessionId", text(&self.id));
        row.set("muxName", text(&self.mux_name));
        row.set("pid", Value::Number(f64::from(pid)));
        row.set("workingDir", text(workspace));
        row.set("mode", text("shell"));
        row.set("attached", Value::Bool(false));
        if let Some(owner) = &self.owner {
            row.set("owner", Value::String(owner.clone()));
        }
        row.remove_named("localProviderHooks");
        let mut output = String::new();
        js_json::stringify(&Value::Array(rows), &mut output);
        Ok(output)
    }

    pub fn publish(&self, root: &Path, bytes: &[u8], current: impl Fn() -> bool) -> Result<()> {
        publish_revision(
            root,
            bytes,
            Revision::Exact(self.before.as_deref()),
            current,
        )
    }
}

fn rows(bytes: Option<&[u8]>) -> Result<Vec<Value>> {
    let Some(bytes) = bytes else {
        return Ok(Vec::new());
    };
    let text = std::str::from_utf8(bytes).map_err(|_| MALFORMED)?;
    match js_json::parse(text, 80).map_err(|_| MALFORMED)? {
        Value::Array(rows) => Ok(rows),
        _ => Err(MALFORMED),
    }
}

fn select(rows: &[Value], id: &str, mux_name: &str) -> Result<Option<usize>> {
    let mut selected = None;
    let id = text(id);
    let name = text(mux_name);
    for (index, value) in rows.iter().enumerate() {
        let Value::Object(row) = value else {
            return Err(MALFORMED);
        };
        let same_id = row.get("sessionId") == Some(&id);
        let same_name = row.get("muxName") == Some(&name);
        if same_id || same_name {
            need(
                same_id && same_name && selected.replace(index).is_none(),
                StoreFault::Changed,
            )?;
            need(
                matches!(row.get("docker"), None | Some(Value::Null)),
                StoreFault::Changed,
            )?;
            need(row.get("mode") == Some(&text("shell")), StoreFault::Changed)?;
        }
    }
    Ok(selected)
}

fn existing(
    saved: Option<&SavedMuxSessions>,
    id: &str,
    mux_name: &str,
    owner: Option<&[u16]>,
) -> Result<i32> {
    let pane = saved
        .and_then(|saved| saved.pane_binding(id))
        .ok_or(CHANGED)?;
    need(
        !pane.remote && pane.owner() == owner && pane.mux_name == mux_name,
        StoreFault::Changed,
    )?;
    Ok(pane.pid)
}

fn text(text: &str) -> Value {
    Value::String(text.encode_utf16().collect())
}
