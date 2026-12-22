use super::{BoardError, Object, Result, Target, Value, fields, js_json};
use reverie_core::chat_message::lowercase;

#[derive(PartialEq)]
pub struct PollOptions(Vec<Choice>);

#[derive(PartialEq)]
struct Choice {
    id: Vec<u16>,
    label: Vec<u16>,
}

impl PollOptions {
    pub fn parse(wire: &str) -> Result<Self> {
        let value = js_json::parse(wire, 8).map_err(|_| BoardError::unavailable())?;
        Self::decode(&value)
    }

    /// Verify the chat row identity and project only the fields that affect annotation.
    pub fn from_message(target: &Target, wire: &str) -> Result<Option<Self>> {
        let Target::Poll { room, message } = target else {
            return Err(BoardError::unavailable());
        };
        let value = js_json::parse(wire, 128).map_err(|_| BoardError::unavailable())?;
        let row = fields(&value).map_err(|_| BoardError::unavailable())?;
        if !matches!(row.get("id"), Some(Value::String(id)) if id.iter().copied().eq(message.encode_utf16()))
            || row.get("roomId").is_some_and(|value| {
                !matches!(value, Value::String(id) if id.iter().copied().eq(room.encode_utf16()))
            })
        {
            return Err(BoardError::unavailable());
        }
        if row.get("deleted").is_some_and(js_json::truthy) {
            return Ok(None);
        }
        match row.get("poll") {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Object(poll)) => poll
                .get("options")
                .map(Self::decode)
                .ok_or_else(BoardError::unavailable)?
                .map(Some),
            _ => Err(BoardError::unavailable()),
        }
    }

    pub fn verify(&self, observed: &Self) -> Result<()> {
        if self != observed {
            return Err(BoardError::new(
                409,
                "The poll options changed. Review the poll before saving.",
            ));
        }
        Ok(())
    }

    fn decode(value: &Value) -> Result<Self> {
        let Value::Array(options) = value else {
            return Err(BoardError::unavailable());
        };
        options
            .iter()
            .map(Choice::decode)
            .collect::<Result<_>>()
            .map(Self)
    }

    pub(super) fn check_recommendation(&self, note: &Object) -> Result<()> {
        if let Some((_, option)) = recommendation(note)
            && self.choice(option).is_none()
        {
            return Err(BoardError::new(
                400,
                format!(
                    "Not an option of this poll: {}",
                    String::from_utf16_lossy(&option[..option.len().min(40)])
                ),
            ));
        }
        Ok(())
    }

    pub(super) fn normalize(&self, note: &mut Object) {
        if let Some((recommendation, option)) = recommendation(note)
            && let Some(choice) = self.choice(option)
        {
            let mut recommendation = recommendation.clone();
            recommendation.set("option", Value::String(choice.id.clone()));
            note.set("recommendation", Value::Object(recommendation));
        }
    }

    fn choice(&self, option: &[u16]) -> Option<&Choice> {
        let label = lowercase(option);
        self.0
            .iter()
            .find(|choice| choice.id == option || lowercase(&choice.label) == label)
    }
}

impl Choice {
    fn decode(value: &Value) -> Result<Self> {
        let option = fields(value).map_err(|_| BoardError::unavailable())?;
        let (Some(Value::String(id)), Some(Value::String(label))) =
            (option.get("id"), option.get("label"))
        else {
            return Err(BoardError::unavailable());
        };
        Ok(Self {
            id: id.clone(),
            label: label.clone(),
        })
    }
}

fn recommendation(note: &Object) -> Option<(&Object, &[u16])> {
    let Value::Object(recommendation) = note.get("recommendation")? else {
        return None;
    };
    let Value::String(option) = recommendation.get("option")? else {
        return None;
    };
    Some((recommendation, option))
}
