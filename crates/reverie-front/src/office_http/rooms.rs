//! Native room history and presence shared by standalone HTTP and the installed browser adapter.
use super::{Office, Problem, Reply, headers::BrowserHeaders, serialize_success};
use crate::{
    owner_identity::{self, CurrentStatus, Reader, now_ms},
    owner_sessions::SESSION_LOCK_WAIT,
};
use hyper::{Method, Uri};
use hyper::{Request, body::Incoming};
use reverie_owner_sessions::OfficeSessions;
use reverie_store::{
    chat_database::office_rooms::{self, Audience, History, Member, Message, Room, Visibility},
    owner_account::office_identity::roster::{self, Attendee},
};
use serde::{Deserialize, Serialize};
use serde_json::value::{RawValue, to_raw_value};
use std::time::Duration;
use tokio::{
    sync::{Mutex, mpsc},
    time::timeout,
};

mod files;
mod post;
mod search;
pub(super) use files::chat_files;
mod view;

const PRESENCE: &str = "/api/office/presence";
const RETIRED: &str = "/api/chatrooms/retired";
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
    Pins(Option<RoomId>),
    Attendance(Option<RoomId>),
    Heartbeat,
    OpenDirect,
    Manage(post::Management),
    Write(Option<RoomId>, post::Kind),
    /// The owner's list of retired sessions.
    Retired,
    /// The primary owner's channel search, with its raw query.
    Search(Option<String>),
    /// The owner's phone status, or the owner's choice for themselves or an employee.
    Phone(post::Phone),
    /// The primary owner edits, deletes or restores one message: the room, the message, the change.
    Change(Option<RoomId>, Option<RoomId>, post::MessageChange),
    /// A room's attachments and emotes.
    Files(files::Route),
    /// The primary owner's chat app reads its rooms.
    View(view::View),
}

impl Route {
    pub(super) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        if *method == Method::GET && uri.path() == RETIRED {
            return Some(Self::Retired);
        }
        if *method == Method::GET && uri.path() == search::PATH {
            return Some(Self::Search(uri.query().map(str::to_owned)));
        }
        if let Some(phone) = post::Phone::at(method, uri.path()) {
            return Some(Self::Phone(phone));
        }
        if let Some((room, message, kind)) = post::message_path(method, uri.path()) {
            return Some(Self::Change(decode_id(room), decode_id(message), kind));
        }
        if let Some(target) = post::Management::at(method, uri.path()) {
            return Some(Self::Manage(target));
        }
        if let Some(route) = files::Route::at(method, uri.path()) {
            return Some(Self::Files(route));
        }
        if let Some(view) = view::View::at(method, uri) {
            return Some(Self::View(view));
        }
        match (method, uri.path()) {
            (&Method::POST, PRESENCE) => Some(Self::Heartbeat),
            (&Method::POST, "/api/chatrooms/dms") => Some(Self::OpenDirect),
            (&Method::GET, PRESENCE) => Some(Self::Attendance(room_query(uri.query()))),
            (&Method::POST, path) => {
                post::room_path(path).map(|(raw, kind)| Self::Write(decode_id(raw), kind))
            }
            (&Method::GET, path) => {
                let tail = path.strip_prefix("/api/office/rooms/")?;
                Self::pin_path(tail, uri.query())
                    .or_else(|| (!tail.contains('/')).then(|| Self::Detail(decode_id(tail))))
            }
            _ => None,
        }
    }

    /// A browser's read on a path the agents' chat routes also serve.
    pub(super) fn browser_read_alias(method: &Method, uri: &Uri) -> Option<Self> {
        if *method != Method::GET {
            return None;
        }
        if let Some(view) = view::View::list(method, uri) {
            return Some(Self::View(view));
        }
        Self::pin_path(uri.path().strip_prefix("/api/chatrooms/")?, uri.query())
    }

    fn pin_path(tail: &str, query: Option<&str>) -> Option<Self> {
        let id = tail.strip_suffix("/pins").filter(|id| !id.contains('/'))?;
        Some(Self::Pins(
            query
                .is_none_or(str::is_empty)
                .then(|| decode_id(id))
                .flatten(),
        ))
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
    RoomId::try_from(super::headers::path_component(raw, 1200)?).ok()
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
#[serde(rename_all = "camelCase")]
pub(super) struct Detail<A> {
    room: Room,
    people: Vec<Human>,
    agents: Vec<A>,
    messages: Vec<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    history_after: Option<i64>,
}

#[derive(Serialize)]
struct Agent {
    name: Box<RawValue>,
}

impl Office {
    async fn room_browser(
        &self,
        route: &Route,
        proof: BrowserHeaders<'_>,
    ) -> Result<CurrentStatus, Problem> {
        let writes = match route {
            Route::Heartbeat
            | Route::Write(..)
            | Route::Change(..)
            | Route::OpenDirect
            | Route::Manage(..) => true,
            Route::Phone(phone) => phone.writes(),
            Route::Files(files) => files.writes(),
            Route::Detail(_)
            | Route::Pins(_)
            | Route::Attendance(_)
            | Route::Search(_)
            | Route::Retired
            | Route::View(_) => false,
        };
        if writes && !proof.same_origin {
            return Err(Problem::ORIGIN);
        }
        let browser =
            owner_identity::mutation_status(&self.reader, &self.sessions, proof.token, &[]).await?;
        if browser.restricted {
            return Err(owner_identity::ReadRefusal::Restricted.into());
        }
        Ok(browser)
    }

    pub(super) async fn office_room(
        &self,
        route: Route,
        request: Request<Incoming>,
        long_response: &mpsc::Sender<Duration>,
    ) -> Result<Reply, Problem> {
        let browser = self
            .room_browser(&route, self.site.admit(request.headers())?)
            .await?;
        match route {
            Route::Detail(id) => {
                let detail = detail(&self.reader, &self.sessions, browser, id).await?;
                serialize_success(detail.public()?)
            }
            Route::Pins(id) => {
                let pins = pins(&self.reader, &self.sessions, browser, id).await?;
                serialize_success(pins)
            }
            Route::Attendance(id) => {
                serialize_success(attendance(&self.reader, &self.sessions, browser, id).await?)
            }
            Route::Heartbeat => serialize_success(heartbeat(&self.sessions, browser).await?),
            Route::OpenDirect => self.open_direct(browser, request).await,
            Route::Manage(target) => self.manage_room(target, browser, request).await,
            Route::Phone(phone) => self.phone(phone, browser, request).await,
            Route::Search(query) => self.search_channels(query, browser).await,
            Route::Retired => self.retired_sessions(browser).await,
            Route::View(view) => self.console_view(view, browser).await,
            Route::Write(id, kind) => self.write_room(id, kind, browser, request).await,
            Route::Change(id, message, kind) => {
                self.change_message((id, message, kind), browser, request)
                    .await
            }
            Route::Files(route) => {
                self.room_files(route, browser, request, long_response)
                    .await
            }
        }
    }
}

impl Office {
    async fn retired_sessions(&self, browser: CurrentStatus) -> Result<Reply, Problem> {
        use reverie_store::owner_account::office_identity::Role;
        if browser.scope != "owner" || browser.account.identity.role != Role::Owner {
            return Err(Problem::new(403, "Only the user sees retired sessions"));
        }
        let root = self.root.clone();
        let view =
            tokio::task::spawn_blocking(move || reverie_store::chat_retired::owner_view(&root))
                .await
                .map_err(|_| UNAVAILABLE)?
                .map_err(|_| UNAVAILABLE)?;
        serialize_success(view)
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
            history_after: self.history_after,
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
            let audience = if scope == "owner" {
                Audience::PrimaryOwner
            } else {
                Audience::Shared
            };
            Ok(office_rooms::history(root, &id.0, audience)
                .map_err(|_| ())?
                .map(|history| {
                    let people = if history.room.kind.is_some() {
                        Vec::new()
                    } else {
                        attendance.people
                    };
                    (history, people)
                }))
        })
        .await
        .map_err(|_| UNAVAILABLE)?
        .ok_or(NOT_FOUND)?;
    let History {
        room,
        members,
        messages,
        history_after,
    } = history;
    Ok(Detail {
        room,
        agents: members,
        messages,
        history_after,
        people: present(sessions, &browser, attendees).await?,
    })
}

async fn present(
    sessions: &Mutex<OfficeSessions>,
    browser: &CurrentStatus,
    attendees: Vec<Attendee>,
) -> Result<Vec<Human>, Problem> {
    let (sessions, now) = live_session(sessions, browser).await?;
    Ok(attendees
        .into_iter()
        .map(|attendee| Human {
            online: sessions.present(&attendee.id, now),
            attendee,
        })
        .collect())
}

async fn live_session<'a>(
    sessions: &'a Mutex<OfficeSessions>,
    browser: &CurrentStatus,
) -> Result<(tokio::sync::MutexGuard<'a, OfficeSessions>, u64), Problem> {
    let sessions = timeout(SESSION_LOCK_WAIT, sessions.lock())
        .await
        .map_err(|_| UNAVAILABLE)?;
    let now = now_ms();
    if sessions.browser_is_live(&browser.ticket, now) {
        Ok((sessions, now))
    } else {
        Err(owner_identity::ReadRefusal::SignIn.into())
    }
}

async fn pins(
    reader: &Reader,
    sessions: &Mutex<OfficeSessions>,
    browser: CurrentStatus,
    id: Option<RoomId>,
) -> Result<Box<RawValue>, Problem> {
    let id = id.ok_or(NOT_FOUND)?.0;
    let scope = browser.scope.clone();
    let payload = reader
        .read_from(move |root| {
            let audience = if scope == "owner" {
                Audience::PrimaryOwner
            } else {
                Audience::Shared
            };
            if roster::attendance(root, &scope, &id)
                .map_err(|_| ())?
                .is_none()
            {
                return Ok(None);
            }
            let Some(pins) = office_rooms::office_pins(root, &id, audience).map_err(|_| ())? else {
                return Ok(None);
            };
            let payload = pins.finish(root, || true).map_err(|_| ())?.ok_or(())?;
            Ok(roster::attendance(root, &scope, &id)
                .map_err(|_| ())?
                .map(|_| payload))
        })
        .await
        .map_err(|_| UNAVAILABLE)?
        .ok_or(NOT_FOUND)?;
    drop(live_session(sessions, &browser).await?);
    Ok(payload)
}

/// A refusal in the installed console's error envelope.
pub(super) fn refusal(status: u16, code: &str, error: &str) -> Reply {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Refusal<'a> {
        success: bool,
        error: &'a str,
        error_code: &'a str,
    }
    super::json_reply(
        status,
        &Refusal {
            success: false,
            error,
            error_code: code,
        },
    )
}
