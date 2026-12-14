//! Audit and publish one Board command while holding the Board document lock.
use super::{DOCUMENT, MAX_BYTES, WAIT, check_requested_root, next_revision, read_state};
use crate::{
    audit_line,
    error::{Result, StoreError, StoreFault, need},
    private_fs::{self, Directory},
};
use reverie_contracts::{
    board_issues::BoardError,
    board_state::{State, cards::Command},
};
use std::path::Path;

type CardResult = Result<std::result::Result<String, BoardError>>;
const AUDIT_FILE: &str = "chatrooms.json.audit.jsonl";

/// An authenticated application supplies a live credential guard before the audit and save.
pub fn write_owner_card<G>(
    root: &Path,
    command: &Command,
    target: Option<&str>,
    name: &[u16],
    at: u64,
    admit: impl FnOnce() -> Option<G>,
    current_credential: impl Fn(&G) -> bool,
) -> CardResult {
    let canonical = root.canonicalize().map_err(StoreError::io)?;
    let dir = Directory::open_owner_writable(&canonical)?;
    let id = card_id(command, target)?;
    DOCUMENT.transact(dir, WAIT, |dir, lock, attempted| {
        check_requested_root(root, &canonical)?;
        let current = DOCUMENT.load(dir)?;
        let state = match current.existing() {
            Some(raw) => read_state(raw)?,
            None => State::empty(),
        };
        let revision = match next_revision(state.rev(), command.expected_revision()) {
            Ok(revision) => revision,
            Err(error) => return Ok(Err(BoardError::new(409, error.to_string()))),
        };
        let prepared = match state.prepare_owner_card(command, &id, name, at, revision) {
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

fn card_id(command: &Command, target: Option<&str>) -> Result<String> {
    match (command.creates(), target) {
        (true, None) => {
            let [a, b, c, d, ..] = private_fs::random_bytes()?;
            Ok(format!("i-{:08x}", u32::from_be_bytes([a, b, c, d])))
        }
        (false, Some(id)) => Ok(id.to_owned()),
        _ => Err(StoreError::Refused(crate::StoreFault::InvalidPath)),
    }
}
