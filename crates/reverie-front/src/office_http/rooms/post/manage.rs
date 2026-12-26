//! Channel management by the primary owner, with the installed console's replies.
mod body;

use super::super::{decode_id, refusal};
use super::{
    CurrentStatus, LiveChat, Office, Problem, Reply, Role, RoomId, UNAVAILABLE, Write,
    WritingAuthority, now_ms, office_identity, read_json_body, serialize_success,
};
use hyper::{
    Method, Request,
    body::{Bytes, Incoming},
};
use reverie_store::chat_database::office_rooms::{RoomChange, RoomManaged, RoomsOrdered};
use serde::Serialize;

const MAX_SETTING: usize = 8 * 1024;
const MAX_DIRECTORY: usize = 64 * 1024;
const ROOM_CHANGED: &str = "The channel changed. Read it before trying again";
const DIRECTORY_CHANGED: &str = "The channel list changed. Read it before trying again";
const JOIN: &str = "Only an agent joins a channel itself; the owner adds members";
const SEATS: &str = concat!(
    "This Office cannot seat members while it creates a channel yet. ",
    "Create the channel without members"
);
pub(super) const UNCONFIRMED: Problem = Problem::new(
    503,
    "The channel change is unconfirmed. Check the channel before trying again",
);

#[derive(Clone, Copy)]
enum Action {
    Create,
    Order,
    Edit,
    Archive,
    Place,
    Wake,
    Visibility,
    Notify,
    Join,
    Read,
}

pub(in crate::office_http) struct Management {
    room: Option<RoomId>,
    member: Option<RoomId>,
    action: Action,
}

impl Management {
    pub(in crate::office_http::rooms) fn at(method: &Method, path: &str) -> Option<Self> {
        let directory = match (method, path) {
            (&Method::POST, "/api/chatrooms") => Some(Action::Create),
            (&Method::PUT, "/api/chatrooms/order") => Some(Action::Order),
            _ => None,
        };
        if let Some(action) = directory {
            return Some(Self {
                room: None,
                member: None,
                action,
            });
        }
        let tail = path.strip_prefix("/api/chatrooms/")?;
        let (room, action, member) = match (method, tail.split_once('/')) {
            (&Method::PUT, None) => (tail, Action::Edit, None),
            (&Method::PUT, Some((room, "archive"))) => (room, Action::Archive, None),
            (&Method::PUT, Some((room, "placement"))) => (room, Action::Place, None),
            (&Method::PUT, Some((room, "wake"))) => (room, Action::Wake, None),
            (&Method::PUT, Some((room, "visibility"))) => (room, Action::Visibility, None),
            (&Method::POST, Some((room, "join"))) => (room, Action::Join, None),
            (&Method::POST, Some((room, "read"))) => (room, Action::Read, None),
            (&Method::PUT, Some((room, seat))) => {
                let member = seat.strip_prefix("members/")?.strip_suffix("/notify")?;
                (room, Action::Notify, Some(member))
            }
            _ => return None,
        };
        if room.is_empty() || member.is_some_and(|member| member.is_empty() || member.contains('/'))
        {
            return None;
        }
        Some(Self {
            room: decode_id(room),
            member: member.and_then(decode_id),
            action,
        })
    }
}

/// A refusal decided from the request alone: status, error code and wording.
type Refused = (u16, &'static str, &'static str);

pub(super) enum Change {
    Create(String),
    Order(Vec<String>),
    Setting(RoomChange),
    /// The audit record names the owner, who is read under the writer's authority.
    Visibility(bool),
}

impl Action {
    /// The installed console's refusal for a caller other than the owner.
    fn owner_only(self) -> &'static str {
        match self {
            Self::Create => "Only the user or a coordinator can create chatrooms; ask the user",
            Self::Edit => "Only the user can rename a chatroom",
            Self::Archive => "Only the user archives chatrooms",
            Self::Order | Self::Place => "Only the user arranges chatrooms",
            Self::Wake => "Only the user sets how a chatroom wakes its members",
            Self::Visibility => concat!(
                "Only the user or someone with room settings rights ",
                "makes a chatroom public or private"
            ),
            Self::Notify | Self::Join => "Verified owner or live agent session required",
            Self::Read => "Only the user marks a chatroom read",
        }
    }

    fn names_room(self) -> bool {
        !matches!(self, Self::Create | Self::Order)
    }

    /// The largest request body, or none for an action that takes no body.
    fn limit(self) -> Option<usize> {
        match self {
            Self::Join => None,
            Self::Create | Self::Order => Some(MAX_DIRECTORY),
            _ => Some(MAX_SETTING),
        }
    }
}

impl Management {
    fn read(&self, body: &[u8]) -> Result<Change, Refused> {
        let invalid = |reason| (400, "INVALID_INPUT", reason);
        Ok(match self.action {
            Action::Create => {
                let room = body::create(body).map_err(invalid)?;
                if room.seated {
                    return Err((501, "OPERATION_FAILED", SEATS));
                }
                Change::Create(room.name)
            }
            Action::Order => Change::Order(body::order(body).map_err(invalid)?),
            Action::Edit => Change::Setting(body::edit(body).map_err(invalid)?),
            Action::Archive => Change::Setting(body::archive(body).map_err(invalid)?),
            Action::Place => Change::Setting(body::place(body).map_err(invalid)?),
            Action::Wake => Change::Setting(body::wake(body).map_err(invalid)?),
            Action::Visibility => Change::Visibility(body::visibility(body).map_err(invalid)?),
            Action::Notify => {
                let mentions = body::notify(body).map_err(invalid)?;
                let Some(RoomId(member)) = &self.member else {
                    return Err((404, "NOT_FOUND", "No such member"));
                };
                Change::Setting(RoomChange::Notify {
                    member: member.clone(),
                    mentions,
                })
            }
            Action::Read => Change::Setting(body::read(body).map_err(invalid)?),
            // The owner seats members. Only an agent session joins by itself.
            Action::Join => return Err((403, "FORBIDDEN", JOIN)),
        })
    }
}

impl Office {
    pub(in crate::office_http::rooms) async fn manage_room(
        &self,
        target: Management,
        browser: CurrentStatus,
        request: Request<Incoming>,
    ) -> Result<Reply, Problem> {
        let action = target.action;
        if browser.scope != "owner" || browser.account.identity.role != Role::Owner {
            return Ok(refusal(403, "FORBIDDEN", action.owner_only()));
        }
        let body = match action.limit() {
            Some(limit) => read_json_body(request, limit).await?,
            None => Bytes::new(),
        };
        let change = match target.read(&body) {
            Ok(change) => change,
            Err((status, code, reason)) => return Ok(refusal(status, code, reason)),
        };
        let id = match target.room {
            Some(RoomId(id)) => id,
            None if action.names_room() => {
                return Ok(refusal(404, "NOT_FOUND", "No such chatroom"));
            }
            None => String::new(),
        };
        self.execute_chat_write(id, browser, Write::Manage(change))
            .await
    }
}

impl WritingAuthority<'_> {
    pub(super) fn manage(&self, writer: &mut LiveChat, change: Change) -> Result<Reply, Problem> {
        let at = now_ms() as i64;
        match change {
            Change::Create(name) => {
                let outcome = writer
                    .create_room(
                        &name,
                        at,
                        |root| self.admit(root),
                        |root, guard| self.current(root, guard),
                    )
                    .map_err(|_| UNAVAILABLE)?;
                managed_reply(self.target, outcome, DIRECTORY_CHANGED)
            }
            Change::Order(ids) => {
                let outcome = writer
                    .order_rooms(
                        &ids,
                        at,
                        |root| self.admit(root),
                        |root, guard| self.current(root, guard),
                    )
                    .map_err(|_| UNAVAILABLE)?;
                ordered_reply(outcome)
            }
            Change::Setting(change) => self.change_room(writer, &change, at),
            Change::Visibility(public) => {
                let profile = office_identity::primary_profile(writer.root())
                    .map_err(|_| UNAVAILABLE)?
                    .name;
                let by = profile.unwrap_or_else(|| self.browser.account.identity.name.clone());
                self.change_room(writer, &RoomChange::Visibility { public, by }, at)
            }
        }
    }

    fn change_room(
        &self,
        writer: &mut LiveChat,
        change: &RoomChange,
        at: i64,
    ) -> Result<Reply, Problem> {
        let outcome = writer
            .change_room(
                self.target,
                change,
                at,
                |root| self.admit(root),
                |root, guard| self.current(root, guard),
            )
            .map_err(|_| UNAVAILABLE)?;
        managed_reply(self.target, outcome, ROOM_CHANGED)
    }
}

fn ordered_reply(outcome: RoomsOrdered) -> Result<Reply, Problem> {
    #[derive(Serialize)]
    struct Ordered {
        placed: usize,
    }
    match outcome {
        RoomsOrdered::Placed(placed) => serialize_success(Ordered { placed }),
        RoomsOrdered::Changed => Ok(refusal(409, "CONFLICT", DIRECTORY_CHANGED)),
        RoomsOrdered::Held => Err(UNCONFIRMED),
    }
}

fn managed_reply(
    room: &str,
    outcome: RoomManaged,
    changed: &'static str,
) -> Result<Reply, Problem> {
    Ok(match outcome {
        RoomManaged::Saved(view) => return serialize_success(view),
        RoomManaged::Missing => refusal(404, "NOT_FOUND", &format!("No chatroom {room}")),
        RoomManaged::Refused { code, message } => {
            let status = match code.as_str() {
                "NOT_FOUND" => 404,
                "CONFLICT" => 409,
                _ => 400,
            };
            refusal(status, &code, &message)
        }
        RoomManaged::Changed => refusal(409, "CONFLICT", changed),
        RoomManaged::Held => return Err(UNCONFIRMED),
    })
}
