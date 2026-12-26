//! Complete the handoff a closed plan move still owes its current session.
use reverie_store::plan_move_handoffs::{Candidate, HandoffStore, Outstanding};
use std::future::Future;

pub struct Request {
    pub move_id: String,
    pub employee_id: String,
    pub session_id: String,
    pub now: u64,
}

pub enum Effect {
    Prepare,
    Submit(Vec<u16>),
}

pub enum Evidence {
    MissingTerminal,
    Busy,
    Ready(u64),
    Submitted(u64),
    Unconfirmed,
}

pub enum Outcome {
    Done(String),
    MissingHandoff,
    PriorSubmission,
    MissingTerminal,
    Busy,
    ClaimFailed,
    Unconfirmed,
}

impl Outcome {
    pub fn response(self) -> (&'static str, String) {
        let (outcome, detail) = match self {
            Self::Done(id) => return ("done", format!("handoff delivered {id}")),
            Self::MissingHandoff => ("refused", "no handoff is owed for this move"),
            Self::PriorSubmission => (
                "refused",
                "the handoff was typed before and not confirmed; it is never typed twice",
            ),
            Self::MissingTerminal => ("busy", "the office has no terminal for the session"),
            Self::Busy => ("busy", "the agent is not idle at an empty composer"),
            Self::ClaimFailed => (
                "refused",
                "the handoff could not be put on record, so it was not typed",
            ),
            Self::Unconfirmed => (
                "failed",
                "the handoff was typed and not confirmed; it is not typed again",
            ),
        };
        (outcome, detail.to_owned())
    }
}

pub async fn deliver<Error, Reply>(
    store: &HandoffStore,
    candidates: Vec<Candidate>,
    request: Request,
    mut effect: impl FnMut(Effect) -> Reply,
) -> Outcome
where
    Reply: Future<Output = Result<Evidence, Error>>,
{
    let candidate = match store.outstanding(
        candidates,
        &request.employee_id,
        &request.session_id,
        || Some(request.now),
    ) {
        Some(Outstanding::Owed(candidate)) if candidate.move_id == request.move_id => candidate,
        Some(Outstanding::Unconfirmed(id)) if id == request.move_id => {
            return Outcome::PriorSubmission;
        }
        _ => return Outcome::MissingHandoff,
    };
    let at = match effect(Effect::Prepare).await {
        Ok(Evidence::Ready(at)) => at,
        Ok(Evidence::MissingTerminal) => return Outcome::MissingTerminal,
        _ => return Outcome::Busy,
    };
    let Ok(issued) = store.claim(&candidate, at) else {
        return Outcome::ClaimFailed;
    };
    match effect(Effect::Submit(candidate.text)).await {
        Ok(Evidence::Submitted(at)) if issued.confirm(at).is_ok() => Outcome::Done(request.move_id),
        _ => Outcome::Unconfirmed,
    }
}
