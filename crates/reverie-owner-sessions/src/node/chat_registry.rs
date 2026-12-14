//! Own the live room index while the web transport still holds room projections.
mod exact;
mod page;

use super::chat_read::OfficeExactReadKey;
use super::chat_window::new_chat_id;
use indexmap::IndexMap;
use napi::bindgen_prelude::{
    Array, Either6, Env, Function, Null, Object, ObjectFinalize, ObjectRef, Utf16String,
};
use napi::{Error, Result};
use napi_derive::napi;
pub use page::OfficeChatHistoryRequest;
use reverie_contracts::chat_room::{Directory, DirectoryOutcome, directory_command};
use reverie_contracts::js_json::{Object as Record, Value};
use reverie_core::chat_room::{DirectoryKind, Room};
use std::collections::HashSet;

#[napi(custom_finalize)]
#[derive(Default)]
pub struct OfficeChatRegistry {
    rooms: IndexMap<Vec<u16>, ObjectRef>,
}

impl ObjectFinalize for OfficeChatRegistry {
    fn finalize(self, env: Env) -> Result<()> {
        release(&env, self.rooms.into_values())
    }
}

#[napi]
impl OfficeChatRegistry {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self::default()
    }

    #[napi]
    pub fn get<'env>(&self, env: &'env Env, id: Utf16String) -> Result<Option<Object<'env>>> {
        self.lookup(env, &id)
    }

    #[napi]
    pub fn exact<'env>(
        &self,
        env: &'env Env,
        key: OfficeExactReadKey,
        session: Option<Object<'env>>,
        history: Function<'env, (), Option<Object<'env>>>,
    ) -> Result<Object<'env>> {
        exact::read(env, self.lookup(env, &key.room_id)?, &key, session, history)
    }

    #[napi]
    pub fn history_page<'env>(
        &self,
        env: &'env Env,
        id: Utf16String,
        request: OfficeChatHistoryRequest,
    ) -> Result<Object<'env>> {
        page::read(env, &self.require(env, &id)?, request)
    }

    #[napi]
    pub fn values<'env>(&self, env: &'env Env) -> Result<Vec<Object<'env>>> {
        self.rooms
            .values()
            .map(|room| room.get_value(env))
            .collect()
    }

    #[napi]
    pub fn insert(&mut self, env: &Env, room: Object<'_>) -> Result<()> {
        let id = room_id(&room)?;
        self.insert_room(env, id, &room)
    }

    #[napi]
    pub fn remove(&mut self, env: &Env, id: Utf16String) -> Result<bool> {
        let removed = self.rooms.shift_remove(&*id);
        let found = removed.is_some();
        release(env, removed)?;
        Ok(found)
    }

    /// Reconcile membership and return the projections that need to be restored in place.
    #[napi]
    pub fn reconcile<'env>(
        &mut self,
        env: &'env Env,
        rooms: Vec<Object<'env>>,
    ) -> Result<Vec<[Object<'env>; 2]>> {
        let ids = rooms.iter().map(room_id).collect::<Result<Vec<_>>>()?;
        let wanted: HashSet<_> = ids.iter().map(Vec::as_slice).collect();
        release(
            env,
            self.rooms
                .extract_if(.., |id, _| !wanted.contains(id.as_slice()))
                .map(|(_, room)| room),
        )?;
        let mut restore = Vec::new();
        for (id, incoming) in ids.into_iter().zip(rooms) {
            if let Some(current) = self.lookup(env, &id)? {
                restore.push([current, incoming]);
            } else {
                self.insert_room(env, id, &incoming)?;
            }
        }
        Ok(restore)
    }

    #[napi]
    pub fn directory<'env>(&mut self, env: &'env Env, request: String) -> Result<Object<'env>> {
        let observed = self
            .rooms
            .values()
            .map(|room| room.get_value(env).map(|view| Projection::observe(&view)))
            .collect::<Result<Vec<_>>>()?;
        let rooms: Vec<_> = self
            .rooms
            .keys()
            .zip(&observed)
            .map(|(id, view)| view.room(id))
            .collect();
        let decision = directory_command(&request, &rooms, new_chat_id)
            .map_err(|error| Error::from_reason(error.to_string()))?;
        let mut output = Object::new(env)?;
        match decision {
            DirectoryOutcome::Applied(effect) => self.apply(env, &mut output, effect)?,
            DirectoryOutcome::Refused { code, message } => {
                output.set("code", code)?;
                output.set("error", message)?;
            }
        }
        Ok(output)
    }
}

impl OfficeChatRegistry {
    fn lookup<'env>(&self, env: &'env Env, id: &[u16]) -> Result<Option<Object<'env>>> {
        self.rooms
            .get(id)
            .map(|room| room.get_value(env))
            .transpose()
    }

    fn require<'env>(&self, env: &'env Env, id: &[u16]) -> Result<Object<'env>> {
        self.lookup(env, id)?
            .ok_or_else(|| Error::from_reason("Room directory refers to a missing room"))
    }

    fn insert_room(&mut self, env: &Env, id: Vec<u16>, room: &Object<'_>) -> Result<()> {
        let previous = self.rooms.insert(id, room.create_ref()?);
        release(env, previous)
    }

    fn create_room<'env>(&mut self, env: &'env Env, record: &Record) -> Result<Object<'env>> {
        let room = project_record(env, record)?;
        self.insert_room(env, room_id(&room)?, &room)?;
        Ok(room)
    }

    fn apply(&mut self, env: &Env, output: &mut Object<'_>, effect: Directory) -> Result<()> {
        match effect {
            Directory::Created(record) => output.set("value", self.create_room(env, &record)?),
            Directory::DirectCreated(record) => output.set(
                "value",
                direct_result(env, self.create_room(env, &record)?, true)?,
            ),
            Directory::DirectExisting(id) => {
                output.set("value", direct_result(env, self.require(env, &id)?, false)?)
            }
            Directory::Found(id) => {
                output.set("value", id.map(|id| self.require(env, &id)).transpose()?)
            }
            Directory::Positioned(ids) => {
                let placed = ids
                    .iter()
                    .enumerate()
                    .map(|(index, id)| {
                        let mut room = self.require(env, id)?;
                        room.set("position", (index + 1) as f64)?;
                        Ok(room)
                    })
                    .collect::<Result<Vec<_>>>()?;
                output.set("value", placed)
            }
        }
    }
}

fn release(env: &Env, rooms: impl IntoIterator<Item = ObjectRef>) -> Result<()> {
    let mut result = Ok(());
    for room in rooms {
        result = result.and(room.unref(env));
    }
    result
}

fn room_id(room: &Object<'_>) -> Result<Vec<u16>> {
    room.get::<Utf16String>("id")?
        .map(|id| id.to_vec())
        .ok_or_else(|| Error::from_reason("Chat room has no ID"))
}

fn direct_result<'env>(env: &'env Env, room: Object<'env>, created: bool) -> Result<Object<'env>> {
    let mut output = Object::new(env)?;
    output.set("room", room)?;
    output.set("created", created)?;
    Ok(output)
}

struct Projection {
    created_at: f64,
    kind: ObservedKind,
}

enum ObservedKind {
    Channel,
    Pair([Utf16String; 2]),
    Direct,
}

impl Projection {
    fn observe(room: &Object<'_>) -> Self {
        // Keep the directory comparison used when these fields crossed JSON.
        Self {
            created_at: room
                .get::<f64>("createdAt")
                .ok()
                .flatten()
                .filter(|value| value.is_finite())
                .map(|value| value + 0.0)
                .unwrap_or(f64::NAN),
            kind: observe_kind(room),
        }
    }

    fn room<'a>(&'a self, id: &'a [u16]) -> Room<'a> {
        let kind = match &self.kind {
            ObservedKind::Channel => DirectoryKind::Channel,
            ObservedKind::Pair([left, right]) => DirectoryKind::Direct(Some([left, right])),
            ObservedKind::Direct => DirectoryKind::Direct(None),
        };
        Room {
            id,
            created_at: self.created_at,
            kind,
        }
    }
}

fn observe_kind(room: &Object<'_>) -> ObservedKind {
    let Some(dm) = direct_members(room) else {
        return ObservedKind::Channel;
    };
    if dm.len() == 2 {
        return pair(&dm).map_or(ObservedKind::Direct, ObservedKind::Pair);
    }
    ObservedKind::Direct
}

fn direct_members<'env>(room: &Object<'env>) -> Option<Array<'env>> {
    let kind = room.get::<Utf16String>("kind").ok()??;
    if !kind.iter().copied().eq("dm".encode_utf16()) {
        return None;
    }
    room.get::<Array<'env>>("dm")
        .ok()?
        .filter(|dm| dm.len() >= 2)
}

fn pair(dm: &Array<'_>) -> Option<[Utf16String; 2]> {
    Some([dm.get(0).ok()??, dm.get(1).ok()??])
}

// Generated room data has canonical field names and may contain lone UTF-16 surrogates in values.
type JsRecordValue<'env> = Either6<Null, bool, f64, Utf16String, Array<'env>, Object<'env>>;

fn project_record<'env>(env: &'env Env, record: &Record) -> Result<Object<'env>> {
    let mut output = Object::new(env)?;
    for (key, value) in record.entries() {
        let key = String::from_utf16(key).map_err(|error| Error::from_reason(error.to_string()))?;
        output.set(key, project_value(env, value)?)?;
    }
    Ok(output)
}

fn project_value<'env>(env: &'env Env, value: &Value) -> Result<JsRecordValue<'env>> {
    Ok(match value {
        Value::Null => Either6::A(Null),
        Value::Bool(value) => Either6::B(*value),
        Value::Number(value) => Either6::C(*value),
        Value::String(value) => Either6::D(Utf16String::from(value.clone())),
        Value::Array(values) => {
            let values = values
                .iter()
                .map(|value| project_value(env, value))
                .collect::<Result<Vec<_>>>()?;
            Either6::E(Array::from_vec(env, values)?)
        }
        Value::Object(record) => Either6::F(project_record(env, record)?),
    })
}
