use super::{Failure, Result, boolean, check_live, number, poll};
use crate::chat_message::{
    Audited, Identity, InvalidMutation, Pending, audited, equal, is_text, marked, object, set,
    string, text, units,
};
use crate::js_json::{Object, Value};
use reverie_core::chat_interaction;

pub(in crate::chat_message) fn audited_interaction(
    input: &Object,
    action: &Object,
) -> std::result::Result<Option<Pending>, InvalidMutation> {
    let kind = action.get("kind");
    let result = if is_text(kind, "pin") {
        pin(input, action)
    } else if is_text(kind, "closePoll") {
        close(input, action)
    } else {
        return Ok(None);
    };
    match result {
        Ok(Some(change)) => Ok(Some(Pending::Append(change))),
        Ok(None) => Ok(Some(Pending::Complete(r#"{"unchanged":true}"#.to_owned()))),
        Err(error) => Ok(Some(Pending::Complete(error.encode()?))),
    }
}

fn pin(input: &Object, action: &Object) -> Result<Option<Audited>> {
    if boolean(action.get("direct"))? {
        return Err(Failure::bad_input("Pins are for channels"));
    }
    let message = object(input.get("message"))?;
    check_live(message)?;
    let at = number(input.get("at"))?;
    let actor = text(action.get("by"))?;
    let actor_kind = text(action.get("byKind"))?;
    if !equal(actor_kind, "user") && !equal(actor_kind, "agent") {
        return Err(InvalidMutation.into());
    }
    let on = boolean(action.get("on"))?;
    let count = number(action.get("count"))? as usize;
    let current = marked(message, "pinned");
    let system = is_text(object(message.get("from"))?.get("kind"), "system");
    if !chat_interaction::pin_change(current, on, system, count)? {
        return Ok(None);
    }
    let key = Identity::read(message)?;
    let mut next = message.clone();
    if on {
        set(&mut next, "pinned", pin_record(at, actor, actor_kind));
    } else {
        next.remove(&"pinned".encode_utf16().collect::<Vec<_>>());
    }
    let mut audit = audit_header(at, if on { "pin" } else { "unpin" }, key.room);
    set(&mut audit, "by", units(actor));
    set(&mut audit, "byKind", units(actor_kind));
    set(&mut audit, "messageId", units(key.message));
    Ok(Some(audited(audit, next)))
}

fn pin_record(at: f64, actor: &[u16], actor_kind: &[u16]) -> Value {
    let mut pin = Object::default();
    set(&mut pin, "at", Value::Number(at));
    set(&mut pin, "by", units(actor));
    set(&mut pin, "kind", units(actor_kind));
    Value::Object(pin)
}

fn close(input: &Object, action: &Object) -> Result<Option<Audited>> {
    let message = object(input.get("message"))?;
    let actor = text(action.get("by"))?;
    let role = close_role(message, actor, action)?;
    let at = number(input.get("at"))?;
    check_live(message)?;
    let poll = poll::read(message)?;
    if !poll::open(poll, at) {
        return Err(Failure::conflict("This poll is already closed"));
    }
    let key = Identity::read(message)?;
    let mut audit = audit_header(at, "poll-close", key.room);
    set(&mut audit, "messageId", units(key.message));
    set(&mut audit, "by", units(actor));
    set(&mut audit, "as", string(role));
    set(&mut audit, "question", units(text(poll.get("question"))?));
    let mut next = message.clone();
    set(&mut next, "poll", poll::close(poll, at, actor));
    Ok(Some(audited(audit, next)))
}

fn close_role(message: &Object, actor: &[u16], action: &Object) -> Result<&'static str> {
    if equal(actor, "user") {
        return Ok("user");
    }
    let sender = object(message.get("from"))?;
    if is_text(sender.get("kind"), "agent") {
        if text(sender.get("sessionId"))? == actor {
            return Ok("author");
        }
        if boolean(action.get("coordinator"))? || boolean(action.get("closesOthers"))? {
            return Ok("coordinator");
        }
    }
    Err(Failure::bad_input(
        "Only the user, the poll's author or the room's coordinator closes a poll",
    ))
}

fn audit_header(at: f64, action: &str, room: &[u16]) -> Object {
    let mut audit = Object::default();
    set(&mut audit, "at", Value::Number(at));
    set(&mut audit, "action", string(action));
    set(&mut audit, "roomId", units(room));
    audit
}
