//! Node adapter for typed Board decision requests and their stored card changes.
use napi_derive::napi;
use reverie_contracts::board_decisions::{self, Command, Problem};

#[napi]
pub fn office_board_decision(operation: String, body: String) -> OfficeBoardDecision {
    OfficeBoardDecision {
        command: Command::parse(&operation, &body),
    }
}

#[napi]
pub fn office_board_decision_keys(decisions: String) -> OfficeBoardDecisionResult {
    reply(board_decisions::keys(&decisions))
}

#[napi]
pub fn office_board_decision_exact(
    decisions: String,
    id: String,
    revision: f64,
    owner: bool,
) -> OfficeBoardDecisionResult {
    reply(board_decisions::exact(&decisions, &id, revision, owner))
}

#[napi]
pub fn office_board_card_note(
    current: String,
    note: String,
    actor: String,
) -> OfficeBoardDecisionResult {
    reply(board_decisions::apply_card_note(&current, &note, &actor))
}

#[napi]
pub struct OfficeBoardDecision {
    command: Result<Command, Problem>,
}

#[napi]
impl OfficeBoardDecision {
    #[napi]
    pub fn fields(&self) -> OfficeBoardDecisionResult {
        reply(
            self.command
                .as_ref()
                .map(Command::fields)
                .map_err(copy_problem),
        )
    }

    #[napi]
    pub fn apply(&self, decisions: String, actor: String) -> OfficeBoardDecisionResult {
        reply(
            self.command
                .as_ref()
                .map_err(copy_problem)
                .and_then(|command| command.apply(&decisions, &actor)),
        )
    }
}

#[napi(object)]
pub struct OfficeBoardDecisionResult {
    pub status: u32,
    pub body: String,
}

fn reply(result: Result<String, Problem>) -> OfficeBoardDecisionResult {
    match result {
        Ok(body) => OfficeBoardDecisionResult { status: 200, body },
        Err(error) => OfficeBoardDecisionResult {
            status: u32::from(error.status),
            body: error.message,
        },
    }
}

fn copy_problem(problem: &Problem) -> Problem {
    Problem {
        status: problem.status,
        message: problem.message.clone(),
    }
}
