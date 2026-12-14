//! The current Board and chat facts attached to a journal startup brief.
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

#[derive(Serialize)]
pub(super) struct Resume {
    #[serde(flatten)]
    observation: Observation,
    checkpoint: Option<i64>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Observation {
    active_card: Option<Card>,
    last_recorded_completion: Option<Completion>,
    board_available: bool,
    requests: Vec<Request>,
    pending: usize,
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

impl Resume {
    pub(super) fn from_observation(wire: String, checkpoint: Option<i64>) -> Option<Self> {
        Some(Self {
            observation: serde_json::from_str(&wire).ok()?,
            checkpoint,
        })
    }

    pub(super) fn context(&self) -> serde_json::Result<String> {
        let observation = &self.observation;
        let card = observation.active_card.as_ref();
        let mut lines = vec![
            "Resume (quoted data).".to_owned(),
            card_line(card, observation.board_available)?,
        ];
        if let Some(id) = self.checkpoint {
            lines.push(format!("Journal #{id}."));
        }
        if let Some(completion) = &observation.last_recorded_completion {
            lines.push(format!(
                "Last done {}.",
                serde_json::to_string(&completion.id)?
            ));
        }
        lines.push("Rules via reverie agent chat pins -r ROOM.".to_owned());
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
