//! The public Board read contract over one committed revision and the listener's observations.
mod access;
mod live;
mod primary;

use crate::{
    board_attention::{self, RoomObservation},
    board_decisions,
    board_issues::{BoardError, Snapshot},
    board_state::Author,
    js_json::{self, Object, Value},
};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::borrow::Borrow;

pub(crate) use primary::view as primary_view;
pub const PATH: &str = "/api/board";
pub const CAPABILITIES_PATH: &str = "/api/board/capabilities";
pub const INVALID_KNOWN: &str = "known: Expected a string of at most 80 characters";

type Result<T> = std::result::Result<T, BoardError>;

/// An optional refresh key, checked in the same UTF-16 units as the web API.
pub struct Known(Option<Vec<u16>>);

impl Known {
    pub fn query(wire: &str) -> Result<Self> {
        Self::read(&decode_object(wire)?)
    }

    fn read(source: &Object) -> Result<Self> {
        match source.get("known") {
            None => Ok(Self(None)),
            Some(Value::String(key)) if key.len() <= 80 => Ok(Self(Some(key.clone()))),
            _ => Err(BoardError::new(400, INVALID_KNOWN)),
        }
    }

    fn units(&self) -> Option<&[u16]> {
        self.0.as_deref()
    }
}

/// The verified owner name for the standalone identity endpoint.
pub fn primary_identity(name: Option<Vec<u16>>) -> String {
    encode(access::identity_document(access::primary_identity(name)))
}

/// The identity reply for an agent the native service resolved itself.
pub fn agent_identity(author: &Author) -> Result<String> {
    let mut caller = Object::default();
    caller.set("kind", string("agent"));
    if let Some(session) = &author.session {
        caller.set("sessionId", string(session));
    }
    if let Some(member) = &author.member {
        caller.set("employeeId", string(member));
    }
    caller.set("name", Value::String(author.name.clone()));
    Ok(encode(access::identity_document(access::identity(
        &caller,
    )?)))
}

/// Identity-only reads never open the Board document.
pub fn identity(caller: &str) -> Result<String> {
    let caller = decode_object(caller)?;
    Ok(encode(access::identity_document(access::identity(
        &caller,
    )?)))
}

/// Report the currently admitted grants independently of Board data.
pub fn capabilities(observation: &str) -> Result<String> {
    let observation = decode_object(observation)?;
    capabilities_document(&observation, true)
}

pub fn primary_capabilities(name: Option<Vec<u16>>, at: f64, structured: bool) -> Result<String> {
    let name = name.map(Value::String);
    let observation = access::primary(name.as_ref(), at, structured);
    capabilities_document(&observation, false)
}

fn capabilities_document(observation: &Object, prepared_updates: bool) -> Result<String> {
    let mut response = Object::default();
    response.set(
        "capabilities",
        access::capabilities(observation, prepared_updates)?,
    );
    Ok(encode(response))
}

/// The stored document is requested only for readers that need a full view.
pub fn view(
    snapshot: &Snapshot,
    observation: &str,
    rooms: &str,
    read_stored: impl FnOnce() -> Result<String>,
    read_messages: impl FnMut(usize) -> Result<String>,
) -> Result<String> {
    let mut observation = decode_object(observation)?;
    let known = Known::read(&observation)?;
    let rooms: Rooms<'_> = serde_json::from_str(rooms).map_err(|_| BoardError::unavailable())?;
    live::observe_coordinators(&mut observation, &rooms.rooms)?;
    view_document(
        snapshot,
        &observation,
        &known,
        true,
        |caller, at| project_rooms(rooms, caller, at, read_messages),
        |_| decode_object(&read_stored()?),
    )
}

fn view_document<S: Borrow<Snapshot>>(
    snapshot: S,
    observation: &Object,
    known: &Known,
    prepared_updates: bool,
    read_rooms: impl FnOnce(&Object, f64) -> Result<String>,
    read_stored: impl FnOnce(S) -> Result<Object>,
) -> Result<String> {
    let access = object(observation.get("access"))?;
    let at = number(access.get("checkedAt"))?;
    let roster = array(observation.get("employees"))?;
    let projection = snapshot.borrow().projection_for(roster, at)?;
    let caller = object(access.get("caller"))?;
    let room_projection = read_rooms(caller, at)?;
    let mut current = live::compose(
        observation,
        access,
        &room_projection,
        &projection,
        roster,
        prepared_updates,
    )?;
    current.set("pace", projection.pace);
    if let Some(known) = known.units() {
        current.set("stateKey", string(&projection.key));
        if known.iter().copied().eq(projection.key.encode_utf16()) {
            current.set("unchanged", Value::Bool(true));
            return Ok(encode(current));
        }
    }
    let mut stored = read_stored(snapshot)?;
    if stored.get("rev") != Some(&Value::Number(projection.rev as f64)) {
        return Err(BoardError::unavailable());
    }
    if known.units().is_some() && access::owner(caller) {
        let cards = array(stored.get("decisions"))?;
        let keys = board_decisions::key_fields(cards)
            .map_err(|error| BoardError::new(error.status, error.message))?;
        current.set("decisionKeys", keys);
    }
    current.set("ownerIds", Value::Object(projection.owners));
    for (name, value) in current.into_entries() {
        stored.insert(name, value);
    }
    Ok(encode(stored))
}

#[derive(Deserialize)]
struct Rooms<'a> {
    rooms: Vec<RoomObservation>,
    #[serde(borrow)]
    notes: &'a RawValue,
}

fn project_rooms(
    source: Rooms<'_>,
    caller: &Object,
    at: f64,
    read_messages: impl FnMut(usize) -> Result<String>,
) -> Result<String> {
    let session = if access::owner(caller) {
        None
    } else {
        let Some(Value::String(session)) = caller.get("sessionId") else {
            return Err(BoardError::unavailable());
        };
        Some(String::from_utf16(session).map_err(|_| BoardError::unavailable())?)
    };
    let session = session.as_deref();
    let rooms = board_attention::visible_rooms(source.rooms, session, read_messages)?;
    board_attention::room_projection_from_rooms(&rooms, source.notes.get(), session, at)
}

fn decode_object(raw: &str) -> Result<Object> {
    match js_json::parse(raw, 128) {
        Ok(Value::Object(value)) => Ok(value),
        _ => Err(BoardError::unavailable()),
    }
}

fn encode(value: Object) -> String {
    let mut wire = String::new();
    js_json::stringify(&Value::Object(value), &mut wire);
    wire
}

fn object(value: Option<&Value>) -> Result<&Object> {
    match value {
        Some(Value::Object(value)) => Ok(value),
        _ => Err(BoardError::unavailable()),
    }
}

fn array(value: Option<&Value>) -> Result<&[Value]> {
    match value {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(BoardError::unavailable()),
    }
}

fn number(value: Option<&Value>) -> Result<f64> {
    match value {
        Some(Value::Number(value)) if value.is_finite() => Ok(*value),
        _ => Err(BoardError::unavailable()),
    }
}

fn truthy(value: Option<&Value>) -> bool {
    value.is_some_and(js_json::truthy)
}

fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

fn copy(target: &mut Object, source: &Object, fields: &[&str]) {
    for name in fields {
        if let Some(value) = source.get(name) {
            target.set(name, value.clone());
        }
    }
}
