//! Request bodies with the bounds of the installed console's schemas.
use reverie_core::chat_message::trim;
use reverie_store::chat_database::office_rooms::{RoomChange, RoomWake};
use serde::{Deserialize, Deserializer};

const MAX_NAME: usize = 80;
const MAX_TOPIC: usize = 500;
const MAX_PLACEMENT: usize = 40;
const MAX_ID: usize = 100;
const MAX_ORDER: usize = 200;
const MAX_MEMBERS: usize = 50;
const MAX_ICON: usize = 16;

/// An optional field may be left out. A null is not a value.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

fn units(value: &str) -> usize {
    value.encode_utf16().count()
}

/// Trim as the console's schema does and bound the result in UTF-16 units.
fn trimmed(value: &str, least: usize, most: usize) -> Option<String> {
    let units = value.encode_utf16().collect::<Vec<_>>();
    let kept = trim(&units);
    ((least..=most).contains(&kept.len()))
        .then(|| String::from_utf16(kept).ok())
        .flatten()
}

pub(super) fn edit(body: &[u8]) -> Result<RoomChange, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Edit {
        #[serde(default, deserialize_with = "present")]
        name: Option<String>,
        #[serde(default, deserialize_with = "present")]
        topic: Option<String>,
    }
    const SHAPE: &str = "Give a name of 1 to 80 characters, a topic of at most 500, or both";
    let edit: Edit = serde_json::from_slice(body).map_err(|_| SHAPE)?;
    let name = edit
        .name
        .map(|name| trimmed(&name, 1, MAX_NAME).ok_or(SHAPE))
        .transpose()?;
    if edit
        .topic
        .as_ref()
        .is_some_and(|topic| units(topic) > MAX_TOPIC)
    {
        return Err(SHAPE);
    }
    if name.is_none() && edit.topic.is_none() {
        return Err("Give a name, a topic, or both");
    }
    Ok(RoomChange::Edit {
        name,
        topic: edit.topic,
    })
}

pub(super) fn archive(body: &[u8]) -> Result<RoomChange, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Archive {
        archived: bool,
    }
    serde_json::from_slice(body)
        .map(|body: Archive| RoomChange::Archive(body.archived))
        .map_err(|_| "Give archived as true or false")
}

pub(super) fn wake(body: &[u8]) -> Result<RoomChange, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "lowercase")]
    enum Mode {
        All,
        Mentions,
        Default,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Wake {
        mode: Mode,
    }
    let wake: Wake =
        serde_json::from_slice(body).map_err(|_| "Give mode as all, mentions or default")?;
    Ok(RoomChange::Wake(match wake.mode {
        Mode::All => RoomWake::All,
        Mode::Mentions => RoomWake::Mentions,
        Mode::Default => RoomWake::Default,
    }))
}

pub(super) fn place(body: &[u8]) -> Result<RoomChange, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Place {
        #[serde(default, deserialize_with = "present")]
        workspace: Option<String>,
        #[serde(default, deserialize_with = "present")]
        category: Option<String>,
    }
    const SHAPE: &str = "Give a workspace or a category of at most 40 characters";
    let place: Place = serde_json::from_slice(body).map_err(|_| SHAPE)?;
    let bounded = |value: Option<String>| {
        value
            .map(|value| trimmed(&value, 0, MAX_PLACEMENT).ok_or(SHAPE))
            .transpose()
    };
    Ok(RoomChange::Place {
        workspace: bounded(place.workspace)?,
        category: bounded(place.category)?,
    })
}

pub(super) struct NewRoom {
    pub(super) name: String,
    /// The request also seats members or a coordinator.
    pub(super) seated: bool,
}

pub(super) fn create(body: &[u8]) -> Result<NewRoom, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Member {
        session_id: String,
        #[serde(default, deserialize_with = "present")]
        goal: Option<String>,
        #[serde(default, deserialize_with = "present")]
        icon: Option<String>,
        #[serde(default, rename = "voice", deserialize_with = "present")]
        _voice: Option<bool>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields, rename_all = "camelCase")]
    struct Create {
        name: String,
        #[serde(default, deserialize_with = "present")]
        members: Option<Vec<Member>>,
        #[serde(default, deserialize_with = "present")]
        coordinator_session_id: Option<String>,
    }
    const SHAPE: &str = "Give a name of 1 to 80 characters, with at most 50 members";
    let create: Create = serde_json::from_slice(body).map_err(|_| SHAPE)?;
    let members = create.members.unwrap_or_default();
    let session = |id: &String| trimmed(id, 1, MAX_ID).is_some();
    let valid = members.len() <= MAX_MEMBERS
        && create.coordinator_session_id.as_ref().is_none_or(session)
        && members.iter().all(|member| {
            session(&member.session_id)
                && member
                    .goal
                    .as_ref()
                    .is_none_or(|goal| units(goal) <= MAX_TOPIC)
                && member
                    .icon
                    .as_ref()
                    .is_none_or(|icon| units(icon) <= MAX_ICON)
        });
    if !valid {
        return Err(SHAPE);
    }
    Ok(NewRoom {
        name: trimmed(&create.name, 1, MAX_NAME).ok_or(SHAPE)?,
        seated: !members.is_empty() || create.coordinator_session_id.is_some(),
    })
}

pub(super) fn order(body: &[u8]) -> Result<Vec<String>, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Order {
        ids: Vec<String>,
    }
    const SHAPE: &str = "Give at most 200 channel ids";
    let order: Order = serde_json::from_slice(body).map_err(|_| SHAPE)?;
    let valid = order.ids.len() <= MAX_ORDER
        && order.ids.iter().all(|id| (1..=MAX_ID).contains(&units(id)));
    valid.then_some(order.ids).ok_or(SHAPE)
}

/// Whether the channel becomes public.
pub(super) fn visibility(body: &[u8]) -> Result<bool, &'static str> {
    #[derive(Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Choice {
        Public,
        Private,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Visibility {
        visibility: Choice,
    }
    serde_json::from_slice(body)
        .map(|body: Visibility| matches!(body.visibility, Choice::Public))
        .map_err(|_| "Give visibility as public or private")
}

/// Whether the member is woken only by what is meant for it.
pub(super) fn notify(body: &[u8]) -> Result<bool, &'static str> {
    #[derive(Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Mode {
        All,
        Mentions,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Notify {
        mode: Mode,
    }
    serde_json::from_slice(body)
        .map(|body: Notify| matches!(body.mode, Mode::Mentions))
        .map_err(|_| "Give mode as all or mentions")
}

/// The time the owner has read up to, or nothing for the newest message.
pub(super) fn read(body: &[u8]) -> Result<RoomChange, &'static str> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Read {
        #[serde(default, deserialize_with = "present")]
        at: Option<f64>,
    }
    const SHAPE: &str = "Give at as a time that is not negative, or leave it out";
    let read: Read = serde_json::from_slice(body).map_err(|_| SHAPE)?;
    if read.at.is_some_and(|at| !at.is_finite() || at < 0.) {
        return Err(SHAPE);
    }
    Ok(RoomChange::Read { at: read.at })
}
