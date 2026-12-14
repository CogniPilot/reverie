//! Fresh identity observations from the installed owner and invited-account stores.
use super::{invalid, read_account};
use crate::error::{Result, StoreFault, need};
use crate::private_document::Document;
use crate::private_fs::{Directory, owned_stamp};
use reverie_contracts::js_json::{self, Value};
use reverie_core::chat_message::trim;
use serde::{Deserialize, Deserializer};
use serde_json::value::RawValue;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub mod signin;

const PEOPLE_LIMIT: usize = 24;
const PEOPLE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account {
    version: u8,
    account_id: Option<String>,
    username: String,
    epoch: u64,
    must_change: bool,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Owner,
    Limited,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Limited => "limited",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Person {
    id: String,
    #[serde(deserialize_with = "display_name")]
    name: Vec<u16>,
    role: Role,
    rooms: Vec<Box<RawValue>>,
    #[serde(default)]
    disabled: bool,
    #[serde(default, deserialize_with = "present")]
    read_at: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    avatar: Option<String>,
}

impl Person {
    fn valid(&self) -> bool {
        self.id.len() == 36
            && Uuid::parse_str(&self.id).is_ok()
            && self.rooms.len() <= 50
            && self.rooms.iter().all(|id| {
                matches!(js_json::parse(id.get(), 1), Ok(Value::String(units)) if (1..=100).contains(&units.len()))
            })
            && self.read_at.as_deref().is_none_or(valid_cursors)
            && self.avatar.as_deref().is_none_or(pack_avatar)
    }
}

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    de: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

fn display_name<'de, D: Deserializer<'de>>(de: D) -> std::result::Result<Vec<u16>, D::Error> {
    use serde::de::Error as _;
    let raw = Box::<RawValue>::deserialize(de)?;
    let Ok(Value::String(units)) = js_json::parse(raw.get(), 1) else {
        return Err(D::Error::custom("Invalid Office name"));
    };
    let trimmed = trim(&units);
    (1..=80)
        .contains(&trimmed.len())
        .then(|| trimmed.to_vec())
        .ok_or_else(|| D::Error::custom("Invalid Office name length"))
}

fn valid_cursors(raw: &RawValue) -> bool {
    let Ok(Value::Object(cursors)) = js_json::parse(raw.get(), 1) else {
        return false;
    };
    cursors.len() <= 250
        && cursors.entries().iter().all(
            |(_, at)| matches!(at, Value::Number(number) if number.is_finite() && *number >= 0.),
        )
}

fn pack_avatar(value: &str) -> bool {
    let Some(index) = value
        .strip_prefix("/assets/avatars/pack-")
        .and_then(|path| path.strip_suffix(".png"))
    else {
        return false;
    };
    (index.len() == 2 || (index.len() == 3 && !index.starts_with('0')))
        && index.bytes().all(|byte| byte.is_ascii_digit())
        && index
            .parse::<u8>()
            .is_ok_and(|number| (1..=151).contains(&number))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct People {
    version: u8,
    people: Vec<Person>,
}

pub struct OfficeIdentity {
    pub username: String,
    pub name: Vec<u16>,
    pub role: Role,
    pub avatar: Option<String>,
    pub account_id: Option<Uuid>,
    pub epoch: u64,
    pub must_change: bool,
}

fn read_people(root: &Path) -> Result<Vec<Person>> {
    let file = Document {
        name: "office-people.json",
        lock: "office-people.json.lock",
        temporary: ".office-people-",
        bound: PEOPLE_BYTES,
        stamp: owned_stamp,
    };
    let snapshot = file.read_from(Directory::open_owner_writable(root)?)?;
    let Some(bytes) = snapshot.existing() else {
        return Ok(Vec::new());
    };
    let roster: People = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    need(
        roster.version == 1
            && roster.people.len() <= PEOPLE_LIMIT
            && roster.people.iter().all(Person::valid),
        StoreFault::StoreBound,
    )?;
    Ok(roster.people)
}

fn read_person(root: &Path, scope: &str) -> Result<Option<Person>> {
    let mut matching = read_people(root)?
        .into_iter()
        .filter(|person| person.id == scope);
    let person = matching.next();
    need(matching.next().is_none(), StoreFault::Changed)?;
    Ok(person.filter(|person| !person.disabled))
}

fn account_path(root: &Path, scope: &str) -> PathBuf {
    let root = if scope == "owner" {
        root.to_owned()
    } else {
        root.join("people").join(scope)
    };
    root.join("owner-auth.json")
}

/// Read one already-resolved human scope. No lookup uses a browser-supplied path.
pub fn read(root: &Path, scope: &str) -> Result<Option<OfficeIdentity>> {
    let person = if scope == "owner" {
        None
    } else {
        need(
            scope.len() == 36 && Uuid::parse_str(scope).is_ok(),
            StoreFault::InvalidPath,
        )?;
        let Some(person) = read_person(root, scope)? else {
            return Ok(None);
        };
        Some(person)
    };
    let account = read_account(&account_path(root, scope))?;
    let Some(bytes) = account.existing() else {
        return Ok(None);
    };
    let account: Account = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    need(
        account.version == 1 && (1..=32).contains(&account.username.len()),
        StoreFault::StoreBound,
    )?;
    let account_id = account
        .account_id
        .as_deref()
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|_| invalid())?;
    let (name, role, avatar) = person.map_or_else(
        || (account.username.encode_utf16().collect(), Role::Owner, None),
        |person| (person.name, person.role, person.avatar),
    );
    Ok(Some(OfficeIdentity {
        name,
        role,
        avatar,
        username: account.username,
        account_id,
        epoch: account.epoch,
        must_change: account.must_change,
    }))
}
