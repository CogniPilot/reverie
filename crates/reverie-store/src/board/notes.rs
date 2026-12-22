//! Check current targets through the committed company and chat stores.
use super::read_board;
use crate::{
    chat_database::office_rooms::board_poll, error::Result,
    owner_account::office_identity::primary_employee_exists,
};
use reverie_contracts::{
    board_issues::BoardError,
    board_state::{
        Author, State,
        notes::{self, Observed, Target},
    },
};
use std::path::Path;

/// The note at `target`, for an author who may read it.
pub fn read_note(
    root: &Path,
    target: &Target,
    author: &Author,
) -> Result<std::result::Result<String, BoardError>> {
    let state = read_board(root)?.unwrap_or_else(State::empty);
    Ok(observe(root, target)
        .and_then(|observed| notes::admit(target, author, &observed, false))
        .and_then(|()| state.read_note(target)))
}

/// What the company and the chat say about the target now. A target that is not there is
/// reported, not refused: who may learn that is the admission's decision.
pub(super) fn observe(root: &Path, target: &Target) -> std::result::Result<Observed, BoardError> {
    match target {
        Target::Focus(member) => Ok(Observed {
            target_exists: primary_employee_exists(root, member)
                .map_err(|_| BoardError::unavailable())?,
            ..Observed::default()
        }),
        Target::Poll { .. } => {
            let room = board_poll(root, target).map_err(|_| BoardError::unavailable())?;
            Ok(room.map_or_else(Observed::default, |room| Observed {
                target_exists: false,
                room_members: Some(room.members),
                poll: room.poll,
            }))
        }
    }
}
