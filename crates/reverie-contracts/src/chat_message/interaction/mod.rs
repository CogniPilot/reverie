//! Stored message interactions and the matching browser/CLI mutation responses.
mod audit;
mod poll;

use super::{InvalidMutation, decode, encode, is_text, marked, object, set, string, text, units};
use crate::js_json::{Object, Value};
use reverie_core::chat_interaction::{self, Reaction, Refusal};

pub(super) use audit::audited_interaction;

enum Failure {
    Invalid(InvalidMutation),
    Refused { code: &'static str, error: Value },
}

impl From<InvalidMutation> for Failure {
    fn from(value: InvalidMutation) -> Self {
        Self::Invalid(value)
    }
}

impl From<Refusal> for Failure {
    fn from(value: Refusal) -> Self {
        match value {
            Refusal::ReactionLimit => Self::conflict(&format!(
                "At most {} different reactions on a message",
                chat_interaction::MAX_REACTION_KINDS
            )),
            Refusal::PinLimit => Self::conflict(&format!(
                "At most {} pinned messages in a room: unpin one first",
                chat_interaction::MAX_PINS
            )),
            Refusal::ClosedPoll => Self::conflict("This poll is closed"),
            Refusal::UnknownOption(token) => {
                let mut error: Vec<_> = "Not an option of this poll: ".encode_utf16().collect();
                error.extend(token);
                Self::Refused {
                    code: "INVALID_INPUT",
                    error: Value::String(error),
                }
            }
            Refusal::MissingQuestion => Self::bad_input("A poll needs a question"),
            Refusal::LongQuestion => Self::bad_input(&format!(
                "The question is at most {} characters",
                chat_interaction::MAX_POLL_QUESTION,
            )),
            Refusal::OptionCount => Self::bad_input(&format!(
                "A poll has 2 to {} options",
                chat_interaction::MAX_POLL_OPTIONS
            )),
            Refusal::OptionLength => Self::bad_input(&format!(
                "Each option is 1 to {} characters",
                chat_interaction::MAX_POLL_LABEL
            )),
            Refusal::DuplicateOptions => Self::bad_input("Two options are the same"),
            Refusal::PastDeadline => Self::bad_input("The closing time is already past"),
            Refusal::SingleChoice => Self::bad_input("This poll takes one choice"),
            Refusal::SystemPin => Self::bad_input("A room notice cannot be pinned"),
        }
    }
}

impl Failure {
    fn conflict(error: &str) -> Self {
        Self::Refused {
            code: "CONFLICT",
            error: string(error),
        }
    }

    fn bad_input(error: &str) -> Self {
        Self::Refused {
            code: "INVALID_INPUT",
            error: string(error),
        }
    }

    fn encode(self) -> std::result::Result<String, InvalidMutation> {
        match self {
            Self::Invalid(error) => Err(error),
            Self::Refused { code, error } => {
                let mut response = Object::default();
                set(&mut response, "code", string(code));
                set(&mut response, "error", error);
                Ok(encode(response))
            }
        }
    }
}

type Result<T> = std::result::Result<T, Failure>;

pub fn execute(raw: &str) -> std::result::Result<String, InvalidMutation> {
    let input = decode(raw)?;
    match run(object(Some(&input))?) {
        Ok(value) => {
            let mut response = Object::default();
            set(&mut response, "value", value);
            Ok(encode(response))
        }
        Err(error) => error.encode(),
    }
}

fn run(request: &Object) -> Result<Value> {
    let op = request.get("op");
    if is_text(op, "createPoll") {
        return poll::create(request);
    }
    if is_text(op, "totals") {
        return poll::totals(object(request.get("poll"))?);
    }
    let message = object(request.get("message"))?;
    check_live(message)?;
    if is_text(op, "react") {
        return react(message, request);
    }
    if is_text(op, "vote") {
        return poll::vote(message, request);
    }
    Err(InvalidMutation.into())
}

fn react(message: &Object, request: &Object) -> Result<Value> {
    let emoji = text(request.get("emoji"))?;
    let actor = text(request.get("who"))?;
    let on = request
        .get("on")
        .map(|flag| boolean(Some(flag)))
        .transpose()?;
    let mut reactions = object(message.get("reactions"))
        .cloned()
        .unwrap_or_default();
    let prior = reactions
        .get_units(emoji)
        .map(|list| texts(Some(list)))
        .transpose()?;
    match chat_interaction::reaction(prior.as_deref(), actor, on, reactions.len())? {
        Reaction::Unchanged => {}
        Reaction::Keep(actors) => reactions.insert(emoji.to_vec(), list(&actors)),
        Reaction::Remove => {
            reactions.remove(emoji);
        }
    }
    Ok(if reactions.is_empty() {
        Value::Null
    } else {
        Value::Object(reactions)
    })
}

fn check_live(message: &Object) -> Result<()> {
    if marked(message, "deleted") {
        return Err(Failure::conflict("That message was deleted"));
    }
    Ok(())
}

fn list(values: &[&[u16]]) -> Value {
    Value::Array(values.iter().map(|value| units(value)).collect())
}

fn items(value: Option<&Value>) -> std::result::Result<&[Value], InvalidMutation> {
    match value {
        Some(Value::Array(values)) => Ok(values),
        _ => Err(InvalidMutation),
    }
}

fn texts(value: Option<&Value>) -> std::result::Result<Vec<&[u16]>, InvalidMutation> {
    items(value)?
        .iter()
        .map(|value| text(Some(value)))
        .collect()
}

fn boolean(value: Option<&Value>) -> std::result::Result<bool, InvalidMutation> {
    match value {
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(InvalidMutation),
    }
}

fn number(value: Option<&Value>) -> std::result::Result<f64, InvalidMutation> {
    match value {
        Some(Value::Number(value)) if value.is_finite() => Ok(*value),
        _ => Err(InvalidMutation),
    }
}

#[cfg(test)]
mod tests {
    use super::execute;

    #[test]
    fn prepares_and_resolves_poll_options_without_replacing_lone_surrogates() {
        let raw = r#"{"op":"createPoll","question":" \tShip\u00a0now? ","options":["one \ud800","ONE \ud801"],"recommended":" \ufeffone \ud801 ","now":1}"#;
        let output = r#"{"value":{"question":"Ship now?","options":[{"id":"o1","label":"one \ud800"},{"id":"o2","label":"ONE \ud801"}],"recommended":"o2","votes":{}}}"#;
        assert_eq!(execute(raw).unwrap(), output);
    }

    #[test]
    fn unknown_poll_option_errors_keep_the_original_utf16() {
        let raw = r#"{"op":"vote","message":{"poll":{"options":[{"id":"o1","label":"Y"}],"votes":{}}},"who":"user","tokens":[" \ud800 "],"now":1}"#;
        assert_eq!(
            execute(raw).unwrap(),
            r#"{"code":"INVALID_INPUT","error":"Not an option of this poll: \ud800"}"#,
        );
    }
}
