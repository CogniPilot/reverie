//! Apply a checked decision command to the committed document.
use super::{Author, State, cards::Prepared};
use crate::{
    board_decisions::{self, Command},
    board_issues::{BoardError, valid_id},
    js_json::Value,
};

/// Whether `author` may make this decision change now. The service asks again after the audit.
pub fn admit(command: &Command, author: &Author) -> Result<(), BoardError> {
    author.bound()?;
    if command.chooses() {
        author.choosing()
    } else {
        author.deciding("update decision cards")
    }
}

impl State {
    pub fn exact_decision(&self, id: &str, owner: bool) -> Result<String, BoardError> {
        let Some(Value::Array(cards)) = self.normalized.get("decisions") else {
            return Err(BoardError::unavailable());
        };
        board_decisions::exact_cards(cards, id, self.rev() as f64, owner)
            .map_err(|error| BoardError::new(error.status, error.message))
    }

    pub fn prepare_decision(
        mut self,
        command: &Command,
        id: &str,
        author: &Author,
        at: u64,
        revision: u64,
    ) -> Result<Prepared, BoardError> {
        if !valid_id(id) {
            return Err(BoardError::new(
                400,
                "id: An id is 1-64 letters, digits or _ . : -",
            ));
        }
        admit(command, author)?;
        let Some(Value::Array(cards)) = self.normalized.get_mut("decisions") else {
            return Err(BoardError::unavailable());
        };
        let change = command
            .apply_as(cards, &author.decision_actor(id, at))
            .map_err(|error| BoardError::new(error.status, error.message))?;
        let item = Value::Object(change.item);
        if let Some(index) = change.index {
            cards[index] = item.clone();
        } else {
            cards.push(item.clone());
        }
        self.finish_change(
            item,
            command.action(),
            command.audit_detail(id),
            author,
            at,
            revision,
        )
    }
}
