//! The current Board and chat facts attached to a journal startup brief.
use crate::chat_database::office_rooms::{ChatProof, RulesHint, RulesObservation, startup_unread};
use crate::employee_journal::STARTUP_POINTERS;
use reverie_core::office_access::employee::Caller;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::path::Path;

#[derive(Serialize)]
pub(super) struct Resume {
    #[serde(flatten)]
    observation: Observation,
    checkpoint: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Observation {
    active_card: Option<Card>,
    last_recorded_completion: Option<Completion>,
    board_available: bool,
    requests: Vec<Request>,
    pending: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    requests_coverage: Option<Coverage>,
    #[serde(flatten)]
    rules: Option<RulesHint>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Assignment {
    active_card: Option<Card>,
    last_recorded_completion: Option<Completion>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Coverage {
    RecentUnread,
    Bounded,
    Unavailable,
}

#[derive(Deserialize, Serialize)]
struct Card {
    id: String,
    title: Box<RawValue>,
    status: String,
}

#[derive(Deserialize, Serialize)]
struct Completion {
    id: String,
    at: f64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    room_id: String,
    message_id: String,
    state: String,
}

#[derive(Deserialize)]
struct LiveObservation {
    board: Option<Assignment>,
    summary: Summary,
}

#[derive(Deserialize)]
struct Summary {
    total: usize,
    messages: Vec<Pointer>,
}

#[derive(Deserialize)]
struct Pointer {
    #[serde(flatten)]
    request: Request,
    transport: Option<String>,
}

impl Observation {
    fn new(
        board: Option<Assignment>,
        requests: Vec<Request>,
        pending: usize,
        requests_coverage: Option<Coverage>,
    ) -> Self {
        let board_available = board.is_some();
        let board = board.unwrap_or_default();
        Self {
            active_card: board.active_card,
            last_recorded_completion: board.last_recorded_completion,
            board_available,
            requests,
            pending,
            requests_coverage,
            rules: None,
        }
    }
}

impl Resume {
    pub(super) fn from_observation(wire: String, checkpoint: Option<i64>) -> Option<Self> {
        let live: LiveObservation = serde_json::from_str(&wire).ok()?;
        let requests = live
            .summary
            .messages
            .into_iter()
            .filter(|message| message.transport.as_deref() != Some("unknown"))
            .take(STARTUP_POINTERS)
            .map(|message| message.request)
            .collect();
        Some(Self {
            observation: Observation::new(live.board, requests, live.summary.total, None),
            checkpoint,
        })
    }

    pub(super) fn durable(
        root: &Path,
        actor: &Caller,
        name: &[u16],
        now: i64,
        checkpoint: Option<i64>,
    ) -> (Self, ChatProof) {
        let board = crate::board::agent_assignment(root, actor.employee())
            .ok()
            .and_then(|wire| serde_json::from_str::<Assignment>(&wire).ok());
        let (requests, pending, requests_coverage, mut proof) =
            match startup_unread(root, actor, name, now) {
                Ok(chat) => (
                    chat.requests
                        .into_iter()
                        .map(|request| Request {
                            room_id: request.room_id,
                            message_id: request.message_id,
                            state: request.state.to_owned(),
                        })
                        .collect(),
                    chat.total,
                    if chat.bounded {
                        Coverage::Bounded
                    } else {
                        Coverage::RecentUnread
                    },
                    chat.proof,
                ),
                Err(_) => (Vec::new(), 0, Coverage::Unavailable, ChatProof::default()),
            };
        let observation = Observation::new(board, requests, pending, Some(requests_coverage));
        let mut resume = Self {
            observation,
            checkpoint,
        };
        resume.include_rules(root, actor, &mut proof);
        (resume, proof)
    }

    pub(super) fn include_rules(&mut self, root: &Path, actor: &Caller, proof: &mut ChatProof) {
        if let Some(rules) = RulesObservation::read(root, actor) {
            self.observation.rules = Some(rules.hint());
            proof.rules(rules);
        }
    }

    pub(super) fn drop_rules(&mut self) {
        self.observation.rules = None;
    }

    pub(super) fn context(&self) -> serde_json::Result<String> {
        let observation = &self.observation;
        let card = observation.active_card.as_ref();
        let mut lines = vec![
            "Resume (quoted data).".to_owned(),
            card_line(card, observation.board_available)?,
        ];
        if let Some(line) = observation.rules.as_ref().and_then(RulesHint::line) {
            lines.push(line);
        }
        if let Some(id) = self.checkpoint {
            lines.push(format!("Journal #{id}."));
        }
        if let Some(completion) = &observation.last_recorded_completion {
            lines.push(format!(
                "Last done {}.",
                serde_json::to_string(&completion.id)?
            ));
        }
        if matches!(observation.requests_coverage, Some(Coverage::Unavailable)) {
            lines.push("Unread requests unavailable.".to_owned());
        }
        if matches!(observation.requests_coverage, Some(Coverage::Bounded)) {
            lines.push("Unread requests are from a partial recent scan.".to_owned());
        }
        for request in &observation.requests {
            let location = serde_json::to_string(&[&request.room_id, &request.message_id])?;
            lines.push(format!("{} room/message {location}", request.state));
        }
        if let Some(card) = card {
            lines.push(card.title.get().to_owned());
        }
        Ok(lines.join("\n"))
    }
}

fn card_line(card: Option<&Card>, available: bool) -> serde_json::Result<String> {
    let Some(card) = card else {
        return Ok(if available {
            "No active card."
        } else {
            "Board unavailable."
        }
        .into());
    };
    let reference = serde_json::to_string(&[&card.id, &card.status])?;
    Ok(format!(
        "Card {reference}. Follow coordinator order. If waiting, check for permitted independent work."
    ))
}
