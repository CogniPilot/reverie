//! Fixed employee journal operations. The caller comes from authenticated Office observations.
mod mutation;
pub use mutation::{AgentJournalWrite, JournalWriteKind};

use super::{
    Error, ImportRequest, Journal, SaveReply, SaveRequest, VisibleMessage, draft, payload,
    timestamp, write::Refused,
};
use crate::chat_database::office_rooms::{AgentMessages, ChatProof};
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::{chat_message::trim, office_access::employee::Caller};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::value::RawValue;
use std::path::Path;

pub struct AgentRequest(Operation);

#[derive(Deserialize)]
#[serde(tag = "operation", content = "input", rename_all = "camelCase")]
enum Operation {
    Save(Save),
    Import(Import),
    Recall(Recall),
    Map(Map),
    Receipt(Receipt),
    Source(Source),
    Brief(Empty),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Save {
    room_id: String,
    turn_id: String,
    #[serde(default)]
    draft: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    project: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    items: Box<RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Recall {
    q: String,
    #[serde(default, deserialize_with = "present")]
    room_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    project: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Map {
    #[serde(default, deserialize_with = "present")]
    q: Option<String>,
    #[serde(default, deserialize_with = "present")]
    room_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    project: Option<String>,
    #[serde(default, deserialize_with = "present")]
    before: Option<Cursor>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Cursor {
    Number(f64),
    Query(String),
}

impl Cursor {
    fn number(&self) -> Option<f64> {
        let value = match self {
            Self::Number(value) => *value,
            Self::Query(text) => query_number(text)?,
        };
        draft::positive_id(&Value::Number(value)).map(|_| value)
    }
}

fn query_number(text: &str) -> Option<f64> {
    let units: Vec<_> = text.encode_utf16().collect();
    let trimmed = String::from_utf16(trim(&units)).ok()?;
    for (prefixes, radix) in [(["0x", "0X"], 16), (["0o", "0O"], 8), (["0b", "0B"], 2)] {
        if let Some(digits) = prefixes
            .iter()
            .find_map(|prefix| trimmed.strip_prefix(prefix))
        {
            if !digits.chars().all(|digit| digit.is_digit(radix)) {
                return None;
            }
            return u64::from_str_radix(digits, radix)
                .ok()
                .map(|value| value as f64);
        }
    }
    trimmed.parse().ok()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    turn_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Source {
    room_id: String,
    message_id: String,
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

pub struct AgentReply {
    pub status: u16,
    pub body: String,
}

pub struct ScopedAgentRead {
    pub reply: AgentReply,
    pub(super) proof: ChatProof,
}

impl ScopedAgentRead {
    pub fn current(&self, root: &Path) -> bool {
        self.proof.current(root)
    }
}

#[derive(Serialize)]
struct Success<T> {
    success: bool,
    data: T,
}

impl AgentReply {
    pub(super) fn success(data: impl Serialize) -> Result<Self, Error> {
        Ok(Self {
            status: 200,
            body: serde_json::to_string(&Success {
                success: true,
                data,
            })?,
        })
    }
}

impl AgentRequest {
    pub fn decode(wire: &str) -> Result<Self, Refused> {
        let operation: Operation = serde_json::from_str(wire).map_err(|_| invalid())?;
        operation.validate()?;
        Ok(Self(operation))
    }

    pub(super) fn is_brief(&self) -> bool {
        matches!(self.0, Operation::Brief(_))
    }
}

impl Operation {
    fn validate(&self) -> Result<(), Refused> {
        match self {
            Self::Receipt(input) if !name(&input.turn_id, false) => {
                return Err(Refused::invalid("turn message id required"));
            }
            Self::Save(input)
                if !name(&input.turn_id, false)
                    || !name(&input.room_id, false)
                    || !project(input.project.as_deref()) =>
            {
                return Err(invalid());
            }
            Self::Recall(input)
                if !query(&input.q)
                    || !room(input.room_id.as_deref())
                    || !project(input.project.as_deref()) =>
            {
                return Err(invalid());
            }
            Self::Map(input)
                if !input.q.as_deref().is_none_or(query)
                    || !room(input.room_id.as_deref())
                    || !project(input.project.as_deref())
                    || input
                        .before
                        .as_ref()
                        .is_some_and(|cursor| cursor.number().is_none()) =>
            {
                return Err(invalid());
            }
            Self::Source(input)
                if !name(&input.room_id, false) || !name(&input.message_id, false) =>
            {
                return Err(invalid());
            }
            Self::Import(input) if !super::import::valid_batch(input.items.get()) => {
                return Err(invalid());
            }
            _ => {}
        }
        Ok(())
    }
}

fn invalid() -> Refused {
    Refused::invalid("invalid journal request")
}

fn name(text: &str, project: bool) -> bool {
    draft::name(&text.encode_utf16().collect::<Vec<_>>(), project)
}

fn room(text: Option<&str>) -> bool {
    text.is_none_or(|name_| name(name_, false))
}

fn project(text: Option<&str>) -> bool {
    text.is_none_or(|name_| name(name_, true))
}

fn query(text: &str) -> bool {
    (1..=300).contains(&text.encode_utf16().count())
}

impl Journal {
    /// Agent receipts are independent of current chat visibility and can be
    /// read without initializing or upgrading the on-disk journal.
    pub fn agent_receipt(
        path: &Path,
        actor: &Caller,
        turn_id: String,
        now: i64,
    ) -> Result<AgentReply, Error> {
        let operation = Operation::Receipt(Receipt { turn_id });
        if let Err(refusal) = operation.validate() {
            return refusal.agent_reply();
        }
        let journal = Self::for_employee_read(path)?;
        journal.agent_read(actor, &operation, now, |_, _| Ok(None))
    }

    /// Read employee journal data and citations through the authenticated worker's room scope.
    pub fn agent_query(
        root: &Path,
        actor: &Caller,
        request: &AgentRequest,
        now: i64,
    ) -> Result<ScopedAgentRead, Error> {
        let path = root.join("employee-journal.db");
        let (reply, proof) = match &request.0 {
            Operation::Map(_) => (
                Self::for_employee_read(&path)?.agent_read(actor, &request.0, now, |_, _| Ok(None)),
                ChatProof::default(),
            ),
            Operation::Recall(_) => {
                let journal = Self::for_employee_read(&path)?;
                AgentMessages::observe(root, actor, |messages| {
                    let citation = |room: &str, id: &str| Ok(messages.visible(room, id));
                    journal.agent_read(actor, &request.0, now, citation)
                })
            }
            Operation::Source(input) => AgentMessages::observe(root, actor, |messages| {
                source(input, &mut |room, id| Ok(messages.visible(room, id)))
            }),
            _ => (invalid().agent_reply(), ChatProof::default()),
        };
        Ok(ScopedAgentRead {
            reply: reply?,
            proof,
        })
    }

    pub fn agent(
        &self,
        actor: &Caller,
        request: &AgentRequest,
        now: i64,
        mut observe: impl FnMut(&str, &str) -> Result<Option<String>, Error>,
    ) -> Result<AgentReply, Error> {
        match &request.0 {
            Operation::Source(input) => source(input, &mut observe),
            Operation::Save(input) => {
                save_reply(self.save(input.request(actor, now)?, |room, id| {
                    observe_message(actor, room, id, &mut observe)
                })?)
            }
            Operation::Import(input) => {
                import_reply(self.import_legacy(input.request(actor, now)?)?)
            }
            operation => self.agent_read(actor, operation, now, observe),
        }
    }

    fn agent_read(
        &self,
        actor: &Caller,
        operation: &Operation,
        now: i64,
        mut observe: impl FnMut(&str, &str) -> Result<Option<String>, Error>,
    ) -> Result<AgentReply, Error> {
        let mut request = super::read::ReadRequest {
            scope: super::read::ReadScope::employee(actor),
            now,
            query: read_query(operation)?,
        };
        if let Operation::Recall(Recall {
            room_id, project, ..
        })
        | Operation::Map(Map {
            room_id, project, ..
        }) = operation
        {
            request.scope.room_id.clone_from(room_id);
            request.scope.project.clone_from(project);
        }
        let result = self.read(request, |room, id| {
            observe_message(actor, room, id, &mut observe)
        });
        let page = match result {
            Ok(page) => RawValue::from_string(page)?,
            Err(Error::InvalidRead(error)) => return Refused::invalid(error).agent_reply(),
            Err(error) => return Err(error),
        };
        if matches!(operation, Operation::Recall(_)) {
            AgentReply::success(Recalled { entries: page })
        } else {
            AgentReply::success(page)
        }
    }
}

impl Save {
    fn request(&self, actor: &Caller, now: i64) -> Result<SaveRequest, Error> {
        Ok(SaveRequest {
            owner: actor.owner().unwrap_or_default().to_owned(),
            employee_id: actor.employee().to_owned(),
            now,
            room_id: self.room_id.clone(),
            turn_id: self.turn_id.clone(),
            project: self.project.clone(),
            draft: cloned_raw(self.draft.as_deref())?,
        })
    }
}

impl Import {
    fn request(&self, actor: &Caller, now: i64) -> Result<ImportRequest, Error> {
        Ok(ImportRequest::new(
            actor.owner().unwrap_or_default(),
            actor.employee(),
            now,
            cloned_raw(Some(&self.items))?,
        ))
    }
}

fn save_reply(reply: SaveReply) -> Result<AgentReply, Error> {
    match reply {
        SaveReply::Committed(data) => AgentReply::success(data),
        SaveReply::Refused(refusal) => refusal.agent_reply(),
    }
}

fn import_reply(reply: super::ImportReply) -> Result<AgentReply, Error> {
    match reply {
        super::ImportReply::Imported { results } => AgentReply::success(Imported { results }),
        super::ImportReply::Refused(refusal) => refusal.agent_reply(),
    }
}

#[derive(Serialize)]
struct Recalled {
    entries: Box<RawValue>,
}

#[derive(Serialize)]
struct Imported {
    results: Vec<super::ImportOutcome>,
}

fn read_query(operation: &Operation) -> Result<super::read::ReadQuery, Error> {
    use super::read::ReadQuery;
    match operation {
        Operation::Recall(input) => Ok(ReadQuery::Recall {
            query: input.q.clone(),
        }),
        Operation::Map(input) => Ok(ReadQuery::Map {
            query: input.q.clone(),
            before: input.before.as_ref().and_then(Cursor::number),
        }),
        Operation::Receipt(input) => Ok(ReadQuery::Receipt {
            turn_id: input.turn_id.clone(),
        }),
        _ => Err(Error::InvalidRead("invalid journal read")),
    }
}

fn cloned_raw(raw: Option<&RawValue>) -> Result<Box<RawValue>, Error> {
    Ok(RawValue::from_string(
        raw.map_or("null", RawValue::get).to_owned(),
    )?)
}

fn observe_message(
    actor: &Caller,
    room: &str,
    id: &str,
    observe: &mut impl FnMut(&str, &str) -> Result<Option<String>, Error>,
) -> Result<Option<VisibleMessage>, Error> {
    let Some(wire) = observe(room, id)? else {
        return Ok(None);
    };
    let message = Message::decode(&wire, room, id)?;
    let from_self = message.written_by(actor);
    Ok(Some(message.visible(room, id, from_self)))
}

struct Message {
    at: f64,
    text: Vec<u16>,
    from: Object,
}

impl Message {
    fn visible(self, room: &str, id: &str, from_self: bool) -> VisibleMessage {
        VisibleMessage {
            id: id.to_owned(),
            room_id: room.to_owned(),
            at: self.at,
            text: self.text,
            from_self,
        }
    }

    fn decode(wire: &str, room: &str, id: &str) -> Result<Self, Error> {
        let value = js_json::parse(wire, 32).map_err(|_| Error::InvalidObservation)?;
        let message = payload::object(&value).ok_or(Error::InvalidObservation)?;
        if !matches_text(message, "roomId", room) || !matches_text(message, "id", id) {
            return Err(Error::InvalidObservation);
        }
        let at = match message.get("at") {
            Some(Value::Number(at)) if at.is_finite() => *at,
            _ => return Err(Error::InvalidObservation),
        };
        let text = message
            .get("text")
            .and_then(draft::units)
            .ok_or(Error::InvalidObservation)?
            .to_vec();
        let from = message
            .get("from")
            .and_then(payload::object)
            .ok_or(Error::InvalidObservation)?
            .clone();
        Ok(Self { at, text, from })
    }

    fn written_by(&self, actor: &Caller) -> bool {
        matches_text(&self.from, "kind", "agent")
            && (matches_text(&self.from, "sessionId", actor.session())
                || matches_text(&self.from, "employeeId", actor.employee()))
    }
}

fn matches_text(value: &Object, key: &str, expected: &str) -> bool {
    value
        .get(key)
        .and_then(draft::units)
        .is_some_and(|units| units.iter().copied().eq(expected.encode_utf16()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceView<'a> {
    id: &'a str,
    room_id: &'a str,
    at: String,
    from: Box<RawValue>,
    text: Box<RawValue>,
    truncated: bool,
}

fn source(
    input: &Source,
    observe: &mut impl FnMut(&str, &str) -> Result<Option<String>, Error>,
) -> Result<AgentReply, Error> {
    let Some(wire) = observe(&input.room_id, &input.message_id)? else {
        return Refused::new(
            404,
            "message unavailable to this employee",
            "JOURNAL_SOURCE_UNAVAILABLE",
        )
        .agent_reply();
    };
    let message = Message::decode(&wire, &input.room_id, &input.message_id)?;
    let from = message.from.get("name").ok_or(Error::InvalidObservation)?;
    let (text, truncated) = bounded_text(message.text, 4096);
    AgentReply::success(SourceView {
        id: &input.message_id,
        room_id: &input.room_id,
        at: timestamp(message.at as i64)?,
        from: payload::raw(from)?,
        text: payload::raw(&Value::String(text))?,
        truncated,
    })
}

fn bounded_text(original: Vec<u16>, max: usize) -> (Vec<u16>, bool) {
    let bytes = String::from_utf16_lossy(&original);
    if bytes.len() <= max {
        (original, false)
    } else {
        let shorter = String::from_utf8_lossy(&bytes.as_bytes()[..max]);
        (
            shorter
                .trim_end_matches(char::REPLACEMENT_CHARACTER)
                .encode_utf16()
                .collect(),
            true,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_javascript_utf8_truncation_with_unpaired_surrogates() {
        let mut text = vec![u16::from(b'x'); 4093];
        text.extend([0xd800, 0x0061]);
        let (limited, truncated) = bounded_text(text, 4096);
        assert!(truncated);
        assert_eq!(limited.len(), 4093);
        assert_eq!(bounded_text(vec![0xd800], 4096), (vec![0xd800], false));
    }
}
