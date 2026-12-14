//! Audit and publish one Board command while holding the Board document lock.
use super::{DOCUMENT, MAX_BYTES, WAIT, check_requested_root, next_revision, read_state};
use crate::{
    audit_line,
    error::{Result, StoreError, StoreFault, need},
    private_document::Document,
    private_fs::{self, Directory},
};
use reverie_contracts::{
    board_decisions,
    board_issues::BoardError,
    board_state::{
        State,
        cards::{Command, Prepared},
    },
    js_json::{self, Value},
};
use std::path::Path;

type WriteResult = Result<std::result::Result<String, BoardError>>;
const AUDIT_FILE: &str = "chatrooms.json.audit.jsonl";

pub fn structured_decision_writes(root: &Path) -> bool {
    let settings = Document {
        name: "settings.json",
        lock: "settings.json.lock",
        temporary: ".settings-",
        bound: 16 * 1024 * 1024,
        stamp: private_fs::owned_stamp,
    };
    let Ok(snapshot) = Directory::open_owner_writable(root).and_then(|dir| settings.read_from(dir))
    else {
        return false;
    };
    let document = snapshot
        .existing()
        .and_then(|data| std::str::from_utf8(data).ok());
    let Some(Value::Object(settings)) = document.and_then(|wire| js_json::parse(wire, 128).ok())
    else {
        return false;
    };
    settings.get("structuredDecisionWrites") == Some(&Value::Bool(true))
}

pub enum OwnerChange<'a> {
    Card(&'a Command),
    Decision(&'a board_decisions::Command),
}

impl OwnerChange<'_> {
    pub fn needs_name(&self) -> bool {
        match self {
            Self::Card(command) => command.records_track(),
            Self::Decision(command) => command.records_recommendation(),
        }
    }

    fn expected_revision(&self) -> Option<u64> {
        match self {
            Self::Card(command) => command.expected_revision(),
            Self::Decision(command) => command.expected_revision(),
        }
    }

    fn prepare(
        &self,
        state: State,
        id: &str,
        name: &[u16],
        at: u64,
        revision: u64,
    ) -> std::result::Result<Prepared, BoardError> {
        match self {
            Self::Card(command) => state.prepare_owner_card(command, id, name, at, revision),
            Self::Decision(command) => {
                state.prepare_owner_decision(command, id, name, at, revision)
            }
        }
    }

    fn id(&self, target: Option<&str>) -> Result<String> {
        let (creates, prefix, custom) = match self {
            Self::Card(command) => (command.creates(), 'i', None),
            Self::Decision(command) => (command.creates(), 'd', command.requested_id()),
        };
        match (creates, target, custom) {
            (true, None, Some(id)) => Ok(id),
            (true, None, None) => {
                let [a, b, c, d, ..] = private_fs::random_bytes()?;
                Ok(format!("{prefix}-{:08x}", u32::from_be_bytes([a, b, c, d])))
            }
            (false, Some(id), None) => Ok(id.to_owned()),
            _ => Err(StoreError::Refused(StoreFault::InvalidPath)),
        }
    }
}

/// An authenticated application supplies a live credential guard before the audit and save.
pub fn write_owner_change<G>(
    root: &Path,
    change: OwnerChange<'_>,
    target: Option<&str>,
    name: &[u16],
    at: u64,
    admit: impl FnOnce() -> Option<G>,
    current_credential: impl Fn(&G) -> bool,
) -> WriteResult {
    let canonical = root.canonicalize().map_err(StoreError::io)?;
    let dir = Directory::open_owner_writable(&canonical)?;
    let id = change.id(target)?;
    DOCUMENT.transact(dir, WAIT, |dir, lock, attempted| {
        check_requested_root(root, &canonical)?;
        let current = DOCUMENT.load(dir)?;
        let state = match current.existing() {
            Some(raw) => read_state(raw)?,
            None => State::empty(),
        };
        let revision = match next_revision(state.rev(), change.expected_revision()) {
            Ok(revision) => revision,
            Err(error) => return Ok(Err(BoardError::new(409, error.to_string()))),
        };
        let prepared = match change.prepare(state, &id, name, at, revision) {
            Ok(prepared) => prepared,
            Err(error) => return Ok(Err(error)),
        };
        let bytes = prepared.draft.as_str().as_bytes();
        need(bytes.len() <= MAX_BYTES, StoreFault::StoreBound)?;
        let Some(credential) = admit().filter(&current_credential) else {
            return Ok(Err(sign_in()));
        };
        check_requested_root(root, &canonical)?;
        dir.check()?;
        let mut audit = prepared.audit;
        audit.push('\n');
        if audit_line::append(dir, AUDIT_FILE, audit.as_bytes()).is_err() {
            return Ok(Err(BoardError::new(
                500,
                "Could not write the audit line; nothing was changed",
            )));
        }
        if !current_credential(&credential) {
            return Ok(Err(sign_in()));
        }
        check_requested_root(root, &canonical)?;
        DOCUMENT.publish(dir, lock, &current, bytes, attempted)?;
        check_requested_root(root, &canonical)?;
        Ok(Ok(prepared.receipt))
    })
}

fn sign_in() -> BoardError {
    BoardError::new(401, "Sign in first")
}
