//! Native room history and presence shared by standalone HTTP and the installed browser adapter.
use super::{Office, Problem, Reply, headers::BrowserHeaders, serialize_success};
use crate::{
    owner_identity::{self, CurrentStatus, Reader, now_ms},
    owner_sessions::SESSION_LOCK_WAIT,
};
use hyper::{Method, Uri};
use reverie_owner_sessions::OfficeSessions;
use reverie_store::{
    chat_database::office_rooms::{self, History, Member, Message, Room, Visibility},
    owner_account::office_identity::roster::{self, Attendee},
};
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use tokio::{sync::Mutex, time::timeout};

const PRESENCE: &str = "/api/office/presence";
const NOT_FOUND: Problem = Problem::new(404, "No such channel");
const UNAVAILABLE: Problem = Problem::new(503, "Office room data is unavailable");

#[derive(Deserialize)]
#[serde(try_from = "String")]
pub(super) struct RoomId(String);

impl TryFrom<String> for RoomId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        if (1..=100).contains(&id.encode_utf16().count()) && !id.contains('\0') {
            Ok(Self(id))
        } else {
            Err("Invalid Office room ID")
        }
    }
}

pub(super) enum Route {
    Detail(Option<RoomId>),
    Attendance(Option<RoomId>),
    Heartbeat,
}

impl Route {
    pub(super) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        match (method, uri.path()) {
            (&Method::POST, PRESENCE) => Some(Self::Heartbeat),
            (&Method::GET, PRESENCE) => Some(Self::Attendance(room_query(uri.query()))),
            (&Method::GET, path) => path
                .strip_prefix("/api/office/rooms/")
                .filter(|tail| !tail.contains('/'))
                .map(|tail| Self::Detail(decode_id(tail))),
            _ => None,
        }
    }
}

fn room_query(query: Option<&str>) -> Option<RoomId> {
    let mut ids = query?
        .split('&')
        .filter_map(|pair| pair.strip_prefix("roomId="));
    let id = ids.next()?;
    if ids.next().is_some() {
        return None;
    }
    decode_id(&id.replace('+', " "))
}

fn decode_id(raw: &str) -> Option<RoomId> {
    if raw.len() > 1200 {
        return None;
    }
    let mut bytes = raw.bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            u8::try_from(high * 16 + low).ok()?
        } else {
            byte
        };
        decoded.push(byte);
    }
    RoomId::try_from(String::from_utf8(decoded).ok()?).ok()
}

#[derive(Serialize)]
pub(super) struct Presence {
    present: bool,
}

#[derive(Serialize)]
pub(super) struct Attendance {
    people: Vec<Human>,
}

#[derive(Serialize)]
struct Human {
    #[serde(flatten)]
    attendee: Attendee,
    online: bool,
}

#[derive(Serialize)]
pub(super) struct Detail<A> {
    room: Room,
    people: Vec<Human>,
    agents: Vec<A>,
    messages: Vec<Message>,
}

#[derive(Serialize)]
struct Agent {
    name: Box<RawValue>,
}

impl Office {
    pub(super) async fn office_room(
        &self,
        route: Route,
        proof: BrowserHeaders<'_>,
    ) -> Result<Reply, Problem> {
        if matches!(route, Route::Heartbeat) && !proof.same_origin {
            return Err(Problem::ORIGIN);
        }
        let browser =
            owner_identity::mutation_status(&self.reader, &self.sessions, proof.token, &[]).await?;
        if browser.restricted {
            return Err(owner_identity::ReadRefusal::Restricted.into());
        }
        match route {
            Route::Detail(id) => {
                let detail = detail(&self.reader, &self.sessions, browser, id).await?;
                serialize_success(detail.public()?)
            }
            Route::Attendance(id) => {
                serialize_success(attendance(&self.reader, &self.sessions, browser, id).await?)
            }
            Route::Heartbeat => serialize_success(heartbeat(&self.sessions, browser).await?),
        }
    }
}

impl Detail<Member> {
    fn public(self) -> Result<Detail<Agent>, Problem> {
        let agents = self
            .agents
            .into_iter()
            .map(|member| {
                Ok(Agent {
                    name: match member.name {
                        Some(name) => name,
                        None => {
                            to_raw_value(&member.session_id.chars().take(8).collect::<String>())
                                .map_err(|_| UNAVAILABLE)?
                        }
                    },
                })
            })
            .collect::<Result<_, Problem>>()?;
        Ok(Detail {
            room: self.room,
            people: self.people,
            agents,
            messages: self.messages,
        })
    }
}

pub(super) async fn heartbeat(
    sessions: &Mutex<OfficeSessions>,
    browser: CurrentStatus,
) -> Result<Presence, Problem> {
    let mut sessions = timeout(SESSION_LOCK_WAIT, sessions.lock())
        .await
        .map_err(|_| UNAVAILABLE)?;
    if sessions.heartbeat(&browser.ticket, now_ms()) {
        Ok(Presence { present: true })
    } else {
        Err(owner_identity::ReadRefusal::SignIn.into())
    }
}

pub(super) async fn attendance(
    reader: &Reader,
    sessions: &Mutex<OfficeSessions>,
    browser: CurrentStatus,
    id: Option<RoomId>,
) -> Result<Attendance, Problem> {
    let id = id.ok_or(NOT_FOUND)?.0;
    let scope = browser.scope.clone();
    let attendees = reader
        .read_from(move |root| {
            let Some(attendance) = roster::attendance(root, &scope, &id).map_err(|_| ())? else {
                return Ok(None);
            };
            Ok(match office_rooms::visibility(root, &id).map_err(|_| ())? {
                Visibility::Ordinary => Some(attendance.people),
                Visibility::Unlisted if attendance.owner => Some(Vec::new()),
                _ => None,
            })
        })
        .await
        .map_err(|_| UNAVAILABLE)?
        .ok_or(NOT_FOUND)?;
    Ok(Attendance {
        people: present(sessions, &browser, attendees).await?,
    })
}

pub(super) async fn detail(
    reader: &Reader,
    sessions: &Mutex<OfficeSessions>,
    browser: CurrentStatus,
    id: Option<RoomId>,
) -> Result<Detail<Member>, Problem> {
    let id = id.ok_or(NOT_FOUND)?;
    let scope = browser.scope.clone();
    let (history, attendees) = reader
        .read_from(move |root| {
            let Some(attendance) = roster::attendance(root, &scope, &id.0).map_err(|_| ())? else {
                return Ok(None);
            };
            Ok(office_rooms::history(root, &id.0)
                .map_err(|_| ())?
                .map(|history| (history, attendance.people)))
        })
        .await
        .map_err(|_| UNAVAILABLE)?
        .ok_or(NOT_FOUND)?;
    let History {
        room,
        members,
        messages,
    } = history;
    Ok(Detail {
        room,
        agents: members,
        messages,
        people: present(sessions, &browser, attendees).await?,
    })
}

async fn present(
    sessions: &Mutex<OfficeSessions>,
    browser: &CurrentStatus,
    attendees: Vec<Attendee>,
) -> Result<Vec<Human>, Problem> {
    let sessions = timeout(SESSION_LOCK_WAIT, sessions.lock())
        .await
        .map_err(|_| UNAVAILABLE)?;
    let now = now_ms();
    if !sessions.browser_is_live(&browser.ticket, now) {
        return Err(owner_identity::ReadRefusal::SignIn.into());
    }
    Ok(attendees
        .into_iter()
        .map(|attendee| Human {
            online: sessions.present(&attendee.id, now),
            attendee,
        })
        .collect())
}
