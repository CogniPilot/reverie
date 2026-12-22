use super::{Failure, Result, items, list, number, texts};
use crate::chat_message::{InvalidMutation, equal, marked, object, set, text, units};
use crate::js_json::{Object, Value};
use reverie_core::chat_interaction::{self, OptionLabel, PollInput};
use std::collections::HashSet;

pub(super) fn create(request: &Object) -> Result<Value> {
    let labels = texts(request.get("options"))?;
    let expires = request
        .get("closesAt")
        .map(|value| number(Some(value)))
        .transpose()?;
    let draft = chat_interaction::draft(PollInput {
        labels: &labels,
        expires,
        now: number(request.get("now"))?,
        question: text(request.get("question"))?,
        recommended: request
            .get("recommended")
            .map(|value| text(Some(value)))
            .transpose()?,
    })?;
    let mut poll = Object::default();
    set(&mut poll, "question", Value::String(draft.question));
    set(
        &mut poll,
        "options",
        Value::Array(draft.options.into_iter().map(encode_option).collect()),
    );
    if matches!(request.get("multi"), Some(Value::Bool(true))) {
        set(&mut poll, "multi", Value::Bool(true));
    }
    if let Some(expires) = expires {
        set(&mut poll, "closesAt", Value::Number(expires));
    }
    if let Some(recommended) = draft.recommended {
        set(&mut poll, "recommended", Value::String(recommended));
    }
    set(&mut poll, "votes", Value::Object(Object::default()));
    Ok(Value::Object(poll))
}

fn encode_option(option: OptionLabel) -> Value {
    let mut encoded = Object::default();
    set(&mut encoded, "id", Value::String(option.id));
    set(&mut encoded, "label", Value::String(option.label));
    Value::Object(encoded)
}

pub(super) fn read(message: &Object) -> Result<&Object> {
    object(message.get("poll")).map_err(|_| Failure::bad_input("That message is not a poll"))
}

pub(super) fn open(poll: &Object, now: f64) -> bool {
    chat_interaction::poll_open(
        marked(poll, "closed"),
        number(poll.get("closesAt")).ok(),
        now,
    )
}

pub(super) fn vote(message: &Object, request: &Object) -> Result<Value> {
    let poll = read(message)?;
    let who = text(request.get("who"))?;
    if !equal(who, "user") && !texts(request.get("members"))?.contains(&who) {
        return Err(Failure::bad_input("Only members of the room vote"));
    }
    let now = number(request.get("now"))?;
    let options = options(poll)?;
    let tokens = texts(request.get("tokens"))?;
    let multi = matches!(poll.get("multi"), Some(Value::Bool(true)));
    let chosen = chat_interaction::choices(&options, &tokens, open(poll, now), multi)?;
    let mut votes = object(poll.get("votes"))?.clone();
    let before = votes
        .get_units(who)
        .cloned()
        .unwrap_or(Value::Array(Vec::new()));
    if chosen.is_empty() {
        votes.remove(who);
    } else {
        votes.insert(who.to_vec(), list(&chosen));
    }
    let mut output = Object::default();
    set(&mut output, "before", before);
    set(&mut output, "votes", Value::Object(votes));
    Ok(Value::Object(output))
}

fn options(poll: &Object) -> std::result::Result<Vec<OptionLabel>, InvalidMutation> {
    items(poll.get("options"))?
        .iter()
        .map(|option| {
            let option = object(Some(option))?;
            Ok(OptionLabel {
                id: text(option.get("id"))?.to_vec(),
                label: text(option.get("label"))?.to_vec(),
            })
        })
        .collect()
}

pub(super) fn totals(poll: &Object) -> Result<Value> {
    let options = options(poll)?;
    let votes = object(poll.get("votes"))?;
    let selections: Vec<_> = votes
        .entries()
        .iter()
        .map(|(_, vote)| Ok(texts(Some(vote))?.into_iter().collect::<HashSet<_>>()))
        .collect::<Result<_>>()?;
    let counts = chat_interaction::tally_votes(selections.into_iter().flatten());
    Ok(Value::Array(
        options
            .into_iter()
            .map(|option| {
                Value::Number(
                    counts
                        .get(option.id.as_slice())
                        .copied()
                        .unwrap_or_default() as f64,
                )
            })
            .collect(),
    ))
}

pub(super) fn close(poll: &Object, at: f64, actor: &[u16]) -> Value {
    let mut poll = poll.clone();
    let mut closed = Object::default();
    set(&mut closed, "at", Value::Number(at));
    set(&mut closed, "by", units(actor));
    set(&mut poll, "closed", Value::Object(closed));
    Value::Object(poll)
}
