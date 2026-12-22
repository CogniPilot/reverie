//! Transactional updates of the installed invited-human roster.
use super::{
    PEOPLE_LIMIT, Person, RawPeople, Role, account_path, parse_people, parse_person, present,
    read_people, read_person, roster_file,
};
use crate::error::{Result, StoreFault, need};
use crate::owner_account::{fields, invalid, read_account};
use crate::private_fs::Directory;
use reverie_contracts::js_json::{self, Object, Value};
use reverie_core::chat_message::trim;
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use std::{collections::HashSet, path::Path, time::Duration};
use uuid::Uuid;

const CURSOR_LIMIT: usize = 250;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invitation {
    name: Box<RawValue>,
    pub role: Role,
    rooms: Vec<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    #[serde(default, deserialize_with = "present")]
    name: Option<Box<RawValue>>,
    pub role: Option<Role>,
    rooms: Option<Vec<Box<RawValue>>>,
    pub disabled: Option<bool>,
    #[serde(default, deserialize_with = "present")]
    avatar: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Cursor {
    room_id: Box<RawValue>,
    at: Option<f64>,
}

impl Invitation {
    pub fn new(name: Box<RawValue>, role: Role, rooms: Vec<Box<RawValue>>) -> Self {
        Self { name, role, rooms }
    }

    pub fn room_grants(&self) -> &[Box<RawValue>] {
        &self.rooms
    }

    pub(super) fn public(&self, id: &str, username: &str) -> Option<PublicPerson> {
        Some(PublicPerson {
            id: id.to_owned(),
            username: username.to_owned(),
            name: normalized_name(&self.name)?,
            role: self.role,
            rooms: self.rooms.clone(),
            disabled: false,
            avatar: None,
        })
    }
}

#[derive(Serialize)]
pub struct PublicPerson {
    pub id: String,
    username: String,
    name: Box<RawValue>,
    role: Role,
    rooms: Vec<Box<RawValue>>,
    disabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar: Option<String>,
}

pub fn list_for_owner(root: &Path, scope: &str) -> Result<Option<Vec<PublicPerson>>> {
    let people = read_people(root)?;
    if scope != "owner"
        && find(&people, scope)?
            .is_none_or(|index| people[index].disabled || people[index].role != Role::Owner)
    {
        return Ok(None);
    }
    people
        .into_iter()
        .map(|person| public(root, person))
        .collect::<Result<_>>()
        .map(Some)
}

pub fn person(root: &Path, scope: &str) -> Result<Option<PublicPerson>> {
    let people = read_people(root)?;
    find(&people, scope)?
        .and_then(|index| people.into_iter().nth(index))
        .map(|person| public(root, person))
        .transpose()
}

fn public(root: &Path, person: Person) -> Result<PublicPerson> {
    #[derive(Deserialize)]
    struct Login {
        username: String,
    }
    let account = read_account(&account_path(root, &person.id))?;
    let username = account
        .existing()
        .map(serde_json::from_slice::<Login>)
        .transpose()
        .map_err(|_| invalid())?
        .map_or_else(String::new, |login| login.username);
    Ok(PublicPerson {
        id: person.id,
        username,
        name: name_json(&person.name)?,
        role: person.role,
        rooms: person.rooms,
        disabled: person.disabled,
        avatar: person.avatar,
    })
}

fn name_json(units: &[u16]) -> Result<Box<RawValue>> {
    let mut name = String::new();
    js_json::quote(&mut name, units);
    RawValue::from_string(name).map_err(|_| invalid())
}

pub enum RoomAccess {
    All,
    Granted(HashSet<String>),
}

pub fn room_access(root: &Path, scope: &str) -> Result<Option<RoomAccess>> {
    if scope == "owner" {
        return Ok(Some(RoomAccess::All));
    }
    Ok(read_person(root, scope)?.map(|person| match person.role {
        Role::Owner => RoomAccess::All,
        Role::Limited => RoomAccess::Granted(grants(&person).collect()),
    }))
}

#[derive(Serialize)]
pub struct Attendee {
    pub id: String,
    name: Box<RawValue>,
    role: Role,
    #[serde(skip_serializing_if = "Option::is_none")]
    avatar: Option<String>,
}

pub struct Attendance {
    pub owner: bool,
    pub people: Vec<Attendee>,
}

/// Resolve the caller and attendee identities from one roster document.
pub fn attendance(root: &Path, scope: &str, room: &str) -> Result<Option<Attendance>> {
    let people = read_people(root)?;
    let Some(owner) = room_role(&people, scope, room)? else {
        return Ok(None);
    };
    let mut attendees = Vec::new();
    if let Some(account) = super::read(root, "owner")? {
        let profile = super::primary_profile(root).unwrap_or_default();
        attendees.push(Attendee {
            id: "owner".into(),
            name: name_json(&profile.name.unwrap_or(account.name))?,
            role: Role::Owner,
            avatar: profile.avatar,
        });
    }
    for person in people.into_iter().filter(|person| allowed(person, room)) {
        attendees.push(Attendee {
            id: person.id,
            name: name_json(&person.name)?,
            role: person.role,
            avatar: person.avatar,
        });
    }
    Ok(Some(Attendance {
        owner,
        people: attendees,
    }))
}

pub fn can_access_room(root: &Path, scope: &str, room: &str) -> Result<bool> {
    Ok(room_role(&read_people(root)?, scope, room)?.is_some())
}

fn room_role(people: &[Person], scope: &str, room: &str) -> Result<Option<bool>> {
    if scope == "owner" {
        return Ok(Some(true));
    }
    Ok(find(people, scope)?
        .map(|at| &people[at])
        .filter(|person| allowed(person, room))
        .map(|person| person.role == Role::Owner))
}

fn allowed(person: &Person, room: &str) -> bool {
    !person.disabled
        && (person.role == Role::Owner || grants(person).any(|granted| granted == room))
}

fn grants(person: &Person) -> impl Iterator<Item = String> + '_ {
    person
        .rooms
        .iter()
        .filter_map(|raw| serde_json::from_str(raw.get()).ok())
}

impl Patch {
    pub fn profile(name: Box<RawValue>, avatar: Box<RawValue>) -> Self {
        Self {
            name: Some(name),
            avatar: Some(avatar),
            role: None,
            rooms: None,
            disabled: None,
        }
    }

    pub fn has_avatar(&self) -> bool {
        self.avatar.is_some()
    }

    pub fn changes_access(&self) -> bool {
        self.role.is_some() || self.rooms.is_some() || self.disabled.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.name.is_none() && !self.changes_access() && self.avatar.is_none()
    }

    pub fn room_grants(&self) -> Option<&[Box<RawValue>]> {
        self.rooms.as_deref()
    }

    pub fn fields(&self) -> Vec<&'static str> {
        [
            ("name", self.name.is_some()),
            ("role", self.role.is_some()),
            ("rooms", self.rooms.is_some()),
            ("disabled", self.disabled.is_some()),
            ("avatar", self.avatar.is_some()),
        ]
        .into_iter()
        .filter_map(|(field, present)| present.then_some(field))
        .collect()
    }
}

pub enum Change {
    Invite {
        scope: String,
        input: Invitation,
    },
    Edit {
        scope: String,
        patch: Patch,
    },
    Advance {
        scope: String,
        cursor: Cursor,
        now: f64,
    },
}

#[derive(Debug, PartialEq)]
pub enum Receipt {
    Saved,
    Cursor(f64),
    Missing,
    Full,
    Duplicate,
    Refused,
    Invalid,
}

pub fn contains(root: &Path, scope: &str) -> Result<bool> {
    let snapshot = roster_file().read_from(Directory::open_owner_writable(root)?)?;
    let (_, people) = parse_people(snapshot.existing())?;
    Ok(find(&people, scope)?.is_some())
}

/// Consult the directory before preparing application effects. The callback is invoked under the
/// roster lock only after the submitted edit and its target have been validated.
pub fn write(
    root: &Path,
    wait: Duration,
    change: Change,
    before_publish: impl FnOnce(&[&str]) -> Result<bool>,
) -> Result<Receipt> {
    let file = roster_file();
    file.transact(
        Directory::open_owner_writable(root)?,
        wait,
        |dir, lock, attempted| {
            let before = file.load(dir)?;
            let (mut roster, people) = parse_people(before.existing())?;
            let (receipt, changed) = apply(&mut roster, &people, change)?;
            if !changed {
                return Ok(receipt);
            }
            let ids: Vec<_> = people.iter().map(|person| person.id.as_str()).collect();
            if !before_publish(&ids)? {
                return Ok(Receipt::Refused);
            }
            let bytes = serde_json::to_vec(&roster).map_err(|_| invalid())?;
            file.replace(dir, lock, &before, &bytes, attempted)?;
            Ok(receipt)
        },
    )
}

fn find(people: &[Person], scope: &str) -> Result<Option<usize>> {
    let mut matching = people
        .iter()
        .enumerate()
        .filter(|(_, person)| person.id == scope);
    let found = matching.next().map(|(index, _)| index);
    need(matching.next().is_none(), StoreFault::Changed)?;
    Ok(found)
}

fn apply(roster: &mut RawPeople, people: &[Person], change: Change) -> Result<(Receipt, bool)> {
    match change {
        Change::Invite { scope, input } => add(roster, people, scope, input),
        Change::Edit { scope, patch } => {
            let Some(position) = find(people, &scope)? else {
                return Ok((Receipt::Missing, false));
            };
            edit(&mut roster.people[position], patch)
        }
        Change::Advance { scope, cursor, now } => {
            let Some(position) = find(people, &scope)? else {
                return Ok((Receipt::Missing, false));
            };
            advance(&mut roster.people[position], &people[position], cursor, now)
        }
    }
}

fn add(
    roster: &mut RawPeople,
    people: &[Person],
    scope: String,
    input: Invitation,
) -> Result<(Receipt, bool)> {
    if people.len() >= PEOPLE_LIMIT {
        return Ok((Receipt::Full, false));
    }
    if find(people, &scope)?.is_some() {
        return Ok((Receipt::Duplicate, false));
    }
    let Some(name) = normalized_name(&input.name) else {
        return Ok((Receipt::Invalid, false));
    };
    if !unique_rooms(&input.rooms) {
        return Ok((Receipt::Invalid, false));
    }
    let mut fields = fields::Fields::new();
    fields::set(&mut fields, "id", &scope)?;
    fields.insert("name".to_owned(), name);
    fields::set(&mut fields, "role", &input.role)?;
    fields::set(&mut fields, "rooms", &input.rooms)?;
    fields::set(&mut fields, "disabled", &false)?;
    fields::set(&mut fields, "readAt", &serde_json::json!({}))?;
    let raw = to_raw_value(&fields).map_err(|_| invalid())?;
    if parse_person(&raw).is_err() {
        return Ok((Receipt::Invalid, false));
    }
    roster.people.push(raw);
    Ok((Receipt::Saved, true))
}

fn edit(record: &mut Box<RawValue>, patch: Patch) -> Result<(Receipt, bool)> {
    if patch.is_empty()
        || patch
            .rooms
            .as_deref()
            .is_some_and(|rooms| !unique_rooms(rooms))
    {
        return Ok((Receipt::Invalid, false));
    }
    let mut fields = fields::read_fields(record.get().as_bytes())?;
    if let Some(name) = patch.name {
        let Some(name) = normalized_name(&name) else {
            return Ok((Receipt::Invalid, false));
        };
        fields.insert("name".to_owned(), name);
    }
    if let Some(role) = patch.role {
        fields::set(&mut fields, "role", &role)?;
    }
    if let Some(rooms) = patch.rooms {
        fields::set(&mut fields, "rooms", &rooms)?;
    }
    if let Some(disabled) = patch.disabled {
        fields::set(&mut fields, "disabled", &disabled)?;
    }
    match patch.avatar {
        Some(avatar) if avatar.get() == "null" => {
            fields.shift_remove("avatar");
        }
        Some(avatar) => {
            fields.insert("avatar".to_owned(), avatar);
        }
        None => {}
    }
    let next = to_raw_value(&fields).map_err(|_| invalid())?;
    if parse_person(&next).is_err() {
        return Ok((Receipt::Invalid, false));
    }
    *record = next;
    Ok((Receipt::Saved, true))
}

fn normalized_name(name: &RawValue) -> Option<Box<RawValue>> {
    let Value::String(units) = js_json::parse(name.get(), 1).ok()? else {
        return None;
    };
    let trimmed = trim(&units);
    if !(1..=80).contains(&trimmed.len()) {
        return None;
    }
    let mut encoded = String::new();
    js_json::quote(&mut encoded, trimmed);
    RawValue::from_string(encoded).ok()
}

fn unique_rooms(rooms: &[Box<RawValue>]) -> bool {
    let mut seen = HashSet::with_capacity(rooms.len());
    rooms.iter().all(|room| {
        let Ok(Value::String(id)) = js_json::parse(room.get(), 1) else {
            return false;
        };
        seen.insert(id)
    })
}

fn advance(
    record: &mut Box<RawValue>,
    person: &Person,
    cursor: Cursor,
    now: f64,
) -> Result<(Receipt, bool)> {
    let Ok(Value::String(room)) = js_json::parse(cursor.room_id.get(), 1) else {
        return Ok((Receipt::Invalid, false));
    };
    if !(1..=100).contains(&room.len()) || !now.is_finite() || now < 0. {
        return Ok((Receipt::Invalid, false));
    }
    if person.disabled || (person.role == Role::Limited && !person.rooms.iter().any(|id| {
        matches!(js_json::parse(id.get(), 1), Ok(Value::String(value)) if value == room)
    })) {
        return Ok((Receipt::Refused, false));
    }
    let next = cursor.at.unwrap_or(now);
    if !next.is_finite() || next < 0. {
        return Ok((Receipt::Invalid, false));
    }
    let mut cursors = cursor_object(person)?;
    let previous = cursors.get_units(&room);
    let at = next.min(now).max(previous.map_or(0., cursor_number));
    if previous.is_some_and(|value| cursor_number(value) == at) {
        return Ok((Receipt::Cursor(at), false));
    }
    if previous.is_none() && cursors.len() == CURSOR_LIMIT {
        let oldest = oldest_room(&cursors).ok_or_else(invalid)?.to_vec();
        cursors.remove(&oldest);
    }
    cursors.insert(room, Value::Number(at));
    let mut encoded = String::new();
    js_json::stringify(&Value::Object(cursors), &mut encoded);
    let mut fields = fields::read_fields(record.get().as_bytes())?;
    fields.insert(
        "readAt".to_owned(),
        RawValue::from_string(encoded).map_err(|_| invalid())?,
    );
    *record = to_raw_value(&fields).map_err(|_| invalid())?;
    Ok((Receipt::Cursor(at), true))
}

fn cursor_object(person: &Person) -> Result<Object> {
    let Some(raw) = &person.read_at else {
        return Ok(Object::default());
    };
    match js_json::parse(raw.get(), 1) {
        Ok(Value::Object(cursors)) => Ok(cursors),
        _ => Err(invalid()),
    }
}

fn cursor_number(value: &Value) -> f64 {
    match value {
        Value::Number(at) => *at,
        _ => 0.,
    }
}

fn oldest_room(cursors: &Object) -> Option<&[u16]> {
    cursors
        .entries()
        .iter()
        .min_by(|(left, a), (right, b)| {
            cursor_number(a).total_cmp(&cursor_number(b)).then_with(|| {
                js_json::array_index(left)
                    .unwrap_or(u32::MAX)
                    .cmp(&js_json::array_index(right).unwrap_or(u32::MAX))
            })
        })
        .map(|(key, _)| key.as_slice())
}

pub fn scope_valid(scope: &str) -> bool {
    scope.len() == 36 && Uuid::parse_str(scope).is_ok()
}
