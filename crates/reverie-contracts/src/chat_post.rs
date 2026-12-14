//! The message written by a successful chat post, in the existing ECMAScript wire format.
use crate::js_json::{self, Object, Value};
use reverie_core::chat_post::{self, Author, Draft, Post, Refusal, ReplyEvidence, Room};
use std::fmt;

#[derive(Debug)]
pub struct InvalidPost;

impl fmt::Display for InvalidPost {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Invalid chat post input")
    }
}

impl std::error::Error for InvalidPost {}

#[derive(Debug)]
pub enum Error<E> {
    Wire(InvalidPost),
    Effect(E),
}

impl<E> From<InvalidPost> for Error<E> {
    fn from(error: InvalidPost) -> Self {
        Self::Wire(error)
    }
}

/// The body crosses the transport as UTF-16; the envelope retains its JSON field order.
pub enum PreparedPost {
    Message { envelope: String, text: Vec<u16> },
    Refused(String),
}

/// Decode an observation returned by the live/durable message reader.
pub fn reply_evidence(raw: &str) -> Result<ReplyEvidence, InvalidPost> {
    let value = decode(raw)?;
    let row = object(Some(&value))?;
    Ok(ReplyEvidence {
        id: units(row.get("id"))?.to_vec(),
        room_id: units(row.get("roomId"))?.to_vec(),
        deleted: boolean(row.get("deleted"))?,
    })
}

/// Plan and construct a message. The caller supplies only the reply read and
/// the identity generator. Both run synchronously, before any message is stored.
pub fn compose<E>(
    raw: &str,
    text: &[u16],
    observe: impl FnMut(&[u16]) -> Result<Option<ReplyEvidence>, E>,
    next_id: impl FnOnce() -> Result<String, E>,
) -> Result<PreparedPost, Error<E>> {
    let value = decode(raw)?;
    let input = object(Some(&value))?;
    let facts = RoomFacts::decode(input.get("room"))?;
    let sender = object(input.get("from"))?;
    let extra = object(input.get("extra"))?;
    let addresses = read_addresses(input.get("to"))?;
    let also_answers = optional_strings(extra.get("alsoAnswers"))?;
    let draft = Draft {
        author: author(sender)?,
        text,
        attachments: attachments(extra).is_some_and(|list| !list.is_empty()),
        reply_to: optional_text(extra.get("replyTo"))?,
        also_answers: also_answers.as_deref(),
        addresses: addresses.as_deref(),
        now: number(input.get("now"))?,
    };
    match chat_post::prepare(&facts.room(), &draft, observe) {
        Ok(post) => {
            let id = next_id().map_err(Error::Effect)?;
            let text = post.text.to_vec();
            let envelope = success(&id, facts.id, sender, extra, draft.author, post);
            Ok(PreparedPost::Message { envelope, text })
        }
        Err(chat_post::Error::Refused(error)) => Ok(PreparedPost::Refused(refused(error))),
        Err(chat_post::Error::Observation(error)) => Err(Error::Effect(error)),
    }
}

struct RoomFacts<'a> {
    id: &'a [u16],
    archived: bool,
    members: Vec<Vec<u16>>,
    participants: Option<Vec<Vec<u16>>>,
    last_at: Option<f64>,
}

impl<'a> RoomFacts<'a> {
    fn decode(value: Option<&'a Value>) -> Result<Self, InvalidPost> {
        let value = object(value)?;
        Ok(Self {
            id: units(value.get("id"))?,
            archived: boolean(value.get("archived"))?,
            members: strings(value.get("members"))?,
            participants: optional_strings(value.get("participants"))?,
            last_at: match value.get("lastAt") {
                None => None,
                at => Some(number(at)?),
            },
        })
    }

    fn room(&self) -> Room<'_> {
        Room {
            id: self.id,
            archived: self.archived,
            participants: self.participants.as_deref(),
            members: &self.members,
            last_at: self.last_at,
        }
    }
}

fn author(sender: &Object) -> Result<Author<'_>, InvalidPost> {
    let kind = units(sender.get("kind"))?;
    if same(kind, "agent") {
        Ok(Author::Agent(units(sender.get("sessionId"))?))
    } else if same(kind, "user") {
        Ok(Author::User)
    } else if same(kind, "bot") {
        Ok(Author::Bot)
    } else if same(kind, "system") {
        Ok(Author::System)
    } else if same(kind, "external") {
        Ok(Author::External)
    } else {
        Ok(Author::Other)
    }
}

fn success(
    id: &str,
    room: &[u16],
    sender: &Object,
    extra: &Object,
    author: Author<'_>,
    post: Post<'_>,
) -> String {
    let mut message = Object::default();
    set(&mut message, "id", string(id));
    set(&mut message, "roomId", Value::String(room.to_vec()));
    set(&mut message, "at", Value::Number(post.at));
    set(
        &mut message,
        "from",
        Value::Object(sanitize_sender(sender, author)),
    );
    let addresses = post.addresses.map_or_else(
        || string("all"),
        |ids| {
            Value::Array(
                ids.into_iter()
                    .map(|id| Value::String(id.to_vec()))
                    .collect(),
            )
        },
    );
    set(&mut message, "to", addresses);
    set(&mut message, "text", Value::String(Vec::new()));
    for (key, value) in extra.entries() {
        if copy_extra(key, value) {
            message.insert(key.clone(), value.clone());
        }
    }
    let mut result = Object::default();
    set(&mut result, "message", Value::Object(message));
    encode(result)
}

fn sanitize_sender(sender: &Object, author: Author<'_>) -> Object {
    if sender.get("mark").is_none() {
        return sender.clone();
    }
    let mut result = Object::default();
    for (key, value) in sender
        .entries()
        .iter()
        .filter(|(key, _)| !same(key, "mark"))
    {
        result.insert(key.clone(), value.clone());
    }
    if let Some(Value::String(mark)) = sender.get("mark")
        && chat_post::keep_owner_mark(author, mark)
    {
        set(&mut result, "mark", Value::String(mark.clone()));
    }
    result
}

fn copy_extra(key: &[u16], value: &Value) -> bool {
    let reserved = ["id", "roomId", "at", "from", "to", "text"]
        .iter()
        .any(|name| same(key, name));
    let empty_attachments =
        same(key, "attachments") && matches!(value, Value::Array(items) if items.is_empty());
    !reserved && !empty_attachments
}

fn refused(refusal: Refusal<'_>) -> String {
    use Refusal::*;
    let (code, message) = match refusal {
        Archived => ("CONFLICT", "This room is archived"),
        ExternalDm => (
            "INVALID_INPUT",
            "External channels cannot link direct messages",
        ),
        BotDm => ("INVALID_INPUT", "A bot cannot post in a direct message"),
        ParticipantLeft => (
            "CONFLICT",
            "The other participant has left this direct message",
        ),
        OutsideDm => (
            "INVALID_INPUT",
            "Only its participants post in a direct message",
        ),
        Empty => ("INVALID_INPUT", "Empty message"),
        InvalidReplyLinks => (
            "INVALID_INPUT",
            "Expected distinct reply targets for one agent reply",
        ),
        MissingReply => (
            "INVALID_INPUT",
            "The message being replied to is not in this room",
        ),
        OutsideRoom(_) => ("INVALID_INPUT", "Recipient "),
        EmptyAddresses => ("INVALID_INPUT", "No recipients"),
        InvalidTimestamp => ("INVALID_INPUT", "Invalid chat timestamp"),
    };
    let mut message: Vec<_> = message.encode_utf16().collect();
    if let OutsideRoom(id) = refusal {
        message.extend_from_slice(id);
        message.extend(" is not in this room".encode_utf16());
    }
    let mut result = Object::default();
    set(&mut result, "code", string(code));
    set(&mut result, "error", Value::String(message));
    encode(result)
}

fn decode(raw: &str) -> Result<Value, InvalidPost> {
    js_json::parse(raw, crate::settings_v1::MAX_DEPTH).map_err(|_| InvalidPost)
}

fn encode(object: Object) -> String {
    let mut output = String::new();
    js_json::stringify(&Value::Object(object), &mut output);
    output
}

fn object(value: Option<&Value>) -> Result<&Object, InvalidPost> {
    match value {
        Some(Value::Object(value)) => Ok(value),
        _ => Err(InvalidPost),
    }
}

fn units(value: Option<&Value>) -> Result<&[u16], InvalidPost> {
    match value {
        Some(Value::String(value)) => Ok(value),
        _ => Err(InvalidPost),
    }
}

fn optional_text(value: Option<&Value>) -> Result<Option<&[u16]>, InvalidPost> {
    value
        .filter(|value| !matches!(value, Value::Null))
        .map(|value| units(Some(value)))
        .transpose()
}

fn strings(value: Option<&Value>) -> Result<Vec<Vec<u16>>, InvalidPost> {
    match value {
        Some(Value::Array(values)) => values
            .iter()
            .map(|value| units(Some(value)).map(<[u16]>::to_vec))
            .collect(),
        _ => Err(InvalidPost),
    }
}

fn optional_strings(value: Option<&Value>) -> Result<Option<Vec<Vec<u16>>>, InvalidPost> {
    value
        .filter(|value| !matches!(value, Value::Null))
        .map(|value| strings(Some(value)))
        .transpose()
}

fn read_addresses(value: Option<&Value>) -> Result<Option<Vec<Vec<u16>>>, InvalidPost> {
    if matches!(value, Some(Value::String(text)) if same(text, "all")) {
        Ok(None)
    } else {
        strings(value).map(Some)
    }
}

fn attachments(extra: &Object) -> Option<&[Value]> {
    match extra.get("attachments") {
        Some(Value::Array(items)) => Some(items),
        _ => None,
    }
}

fn boolean(value: Option<&Value>) -> Result<bool, InvalidPost> {
    match value {
        Some(Value::Bool(value)) => Ok(*value),
        _ => Err(InvalidPost),
    }
}

fn number(value: Option<&Value>) -> Result<f64, InvalidPost> {
    match value {
        Some(Value::Number(value)) => Ok(*value),
        _ => Err(InvalidPost),
    }
}

fn same(units: &[u16], literal: &str) -> bool {
    units.iter().copied().eq(literal.encode_utf16())
}

fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn set(object: &mut Object, key: &str, value: Value) {
    object.insert(key.encode_utf16().collect(), value);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observe(raw: &str) -> Result<Option<ReplyEvidence>, InvalidPost> {
        reply_evidence(raw).map(Some)
    }

    #[test]
    fn appends_a_strict_timestamp_and_preserves_original_utf16_and_message_shape() {
        let input = r#"{
          "room":{"id":"r","archived":false,"members":["agent"],"lastAt":4},
          "from":{"kind":"agent","name":"Agent","mark":"owner_typed","sessionId":"agent"},
          "to":["agent","user","agent"],"now":3,
          "extra":{"attachments":[],"replyTo":"a","alsoAnswers":["b"],"id":"forged","spoken":true}
        }"#;
        let body = [
            0xfeff,
            b' ' as u16,
            b'h' as u16,
            b'i' as u16,
            b' ' as u16,
            0xd800,
            b' ' as u16,
        ];
        let mut reads = Vec::new();
        let result = compose(
            input,
            &body,
            |target| {
                let target = String::from_utf16_lossy(target);
                let evidence = observe(&format!(
                    r#"{{"id":"{target}","roomId":"r","deleted":false}}"#
                ));
                reads.push(target);
                evidence
            },
            || Ok("generated".into()),
        )
        .unwrap();
        assert_eq!(reads, ["a", "b"]);
        let PreparedPost::Message { envelope, text } = result else {
            panic!("expected an accepted post");
        };
        assert_eq!(text.as_slice(), &body[2..6]);
        assert_eq!(
            envelope,
            r#"{"message":{"id":"generated","roomId":"r","at":5,"from":{"kind":"agent","name":"Agent","sessionId":"agent"},"to":["agent","user"],"text":"","replyTo":"a","alsoAnswers":["b"],"spoken":true}}"#,
        );
    }

    #[test]
    fn rejects_a_foreign_reply_or_tombstone_before_allocating_an_identity() {
        let input = r#"{
          "room":{"id":"r","archived":false,"members":[]},
          "from":{"kind":"user","name":"Owner","mark":"owner_spoken"},
          "to":"all","now":4,"extra":{"replyTo":"a"}
        }"#;
        let body: Vec<_> = "hello".encode_utf16().collect();
        for row in [
            r#"{"id":"a","roomId":"other","deleted":false}"#,
            r#"{"id":"a","roomId":"r","deleted":true}"#,
            r#"{"id":"another","roomId":"r","deleted":false}"#,
        ] {
            let result = compose(
                input,
                &body,
                |_| observe(row),
                || panic!("a refused draft has no identity"),
            )
            .unwrap();
            let PreparedPost::Refused(envelope) = result else {
                panic!("expected a refused reply");
            };
            assert_eq!(
                envelope,
                r#"{"code":"INVALID_INPUT","error":"The message being replied to is not in this room"}"#
            );
        }
        let result = compose(
            input,
            &body,
            |_| observe(r#"{"id":"a","roomId":"r","deleted":false}"#),
            || Ok("generated".into()),
        )
        .unwrap();
        let PreparedPost::Message { envelope, .. } = result else {
            panic!("expected an accepted post");
        };
        assert!(envelope.contains(r#""mark":"owner_spoken""#));
    }
}
