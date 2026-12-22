//! An agent's Board authority, from the committed company and chat records.
use crate::{
    chat_database::office_rooms::board_coordinator,
    error::{Result, StoreError, StoreFault},
    owner_account::office_identity::{BoardSeat, primary_board_seat},
};
use reverie_contracts::board_state::Author;
use reverie_core::office_access::relations::{BoardFlags, board_permissions};
use std::path::Path;

/// Who the agent session `session` is on the Board now.
///
/// `live` says the transport still holds that session's live terminal. The session is its
/// employee's current one when the company binds exactly one employee to it and that employee
/// to nothing else. Only then do the owner's grants on the record apply, with the coordinator
/// seat of an owner-made room standing in for a grant the owner left unset.
pub fn agent_author(root: &Path, session: &str, live: bool) -> Result<Author> {
    let BoardSeat {
        member,
        single,
        name,
        grants: [edit_issues, manage_board, manage_decisions],
    } = primary_board_seat(root, session)?;
    let coordinator = board_coordinator(root, session)
        .map_err(|_| StoreError::Refused(StoreFault::PrivateFile))?;
    let current = live && single && member.is_some();
    let flags = current.then_some(BoardFlags {
        edit_issues,
        manage_board,
        manage_decisions,
    });
    let granted = board_permissions(flags, coordinator);
    let by = member.clone().unwrap_or_else(|| session.to_owned());
    Ok(Author {
        owner: false,
        name: name.unwrap_or_else(|| by.encode_utf16().collect()),
        by,
        session: Some(session.to_owned()),
        member,
        current,
        may_edit: granted.edit_issues,
        may_plan: granted.manage_board,
        may_decide: granted.manage_decisions,
    })
}
