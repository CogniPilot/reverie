//! The chat app's room list and room view for the primary owner, with the console's replies.
use super::{
    CurrentStatus, Office, Problem, Reply, RoomId, UNAVAILABLE, decode_id, live_session, now_ms,
    refusal, serialize_success,
};
use crate::office_http::headers;
use hyper::{Method, Uri};
use reverie_host::tmux_observation;
use reverie_store::{
    chat_database::office_rooms::{
        self, ConsoleHistory, ConsoleMoment, ConsoleWindow, HistoryPage,
    },
    chat_retired,
    owner_account::office_identity::{Role, roster},
};
use serde::Serialize;
use serde_json::value::RawValue;
use std::time::Duration;
use tokio::time::timeout;

const ROOMS: &str = "/api/chatrooms";
/// The message tail of a room view that asks for no limit.
const DEFAULT_MESSAGES: f64 = 200.;
const PRIMARY_ONLY: &str = "This Office shows the chat app's rooms to the primary owner only";
const SEARCH_ONLY: &str = "Verified owner browser required for channel search";
const PAGES: &str = "Expected page=around, older or newer";
const NO_MESSAGE: &str = "Message is no longer available";
/// Paths under the room list that the console serves as something other than a room.
const NOT_ROOMS: [&str; 10] = [
    "alert-mode",
    "attention",
    "delivery-status",
    "digest",
    "mentions",
    "phone-status",
    "public",
    "retired",
    "search",
    "turn-summary",
];

pub(in crate::office_http) enum View {
    List,
    Room(Option<RoomId>, ConsoleWindow),
    /// A page of a channel's stored history beside one message: the room, the message, the side.
    History(Option<RoomId>, Option<RoomId>, Option<HistoryPage>),
}

impl View {
    /// The room list shares its path with the agents' directory, so a browser's
    /// request is matched ahead of the worker routes. A reply lookup is an agent's.
    pub(super) fn list(method: &Method, uri: &Uri) -> Option<Self> {
        let listed = *method == Method::GET
            && uri.path() == ROOMS
            && headers::form_arguments(uri.query())
                .is_some_and(|query| !query.contains_key("replyTo"));
        listed.then_some(Self::List)
    }

    pub(super) fn at(method: &Method, uri: &Uri) -> Option<Self> {
        if *method != Method::GET {
            return None;
        }
        let tail = uri.path().strip_prefix(ROOMS)?.strip_prefix('/')?;
        let Some((room, rest)) = tail.split_once('/') else {
            return Self::room(tail, uri.query());
        };
        let message = rest.strip_prefix("history/")?;
        let named = !room.is_empty() && !message.is_empty() && !message.contains('/');
        named.then(|| Self::History(decode_id(room), decode_id(message), side(uri.query())))
    }

    fn room(id: &str, query: Option<&str>) -> Option<Self> {
        if id.is_empty() || NOT_ROOMS.contains(&id) {
            return None;
        }
        let query = headers::form_arguments(query).unwrap_or_default();
        let limit = headers::query_number(query.get("limit")).unwrap_or(DEFAULT_MESSAGES);
        Some(Self::Room(
            decode_id(id),
            ConsoleWindow {
                since: headers::query_number(query.get("since")),
                limit: Some(limit),
            },
        ))
    }
}

/// The one query a history page takes: which side of the message to show.
fn side(query: Option<&str>) -> Option<HistoryPage> {
    let query = headers::form_arguments(query)?;
    if query.len() != 1 {
        return None;
    }
    match query.get("page")?.as_str()? {
        "around" => Some(HistoryPage::Around),
        "older" => Some(HistoryPage::Older),
        "newer" => Some(HistoryPage::Newer),
        _ => None,
    }
}

/// What this Office serves of the chat app, so the page shows no control that does nothing.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Features {
    search: bool,
    polling_modes: [&'static str; 0],
    unread: bool,
    dms: bool,
    placement: bool,
    replies: bool,
    deletes: bool,
    reports: bool,
    topics: bool,
    edits: bool,
    pins: bool,
    order: bool,
    notify: bool,
    replace: bool,
}

/// Member replacement stays with the console, and the modes that poll chat are known only to its registry.
const FEATURES: Features = Features {
    search: true,
    polling_modes: [],
    unread: true,
    dms: true,
    placement: true,
    replies: true,
    deletes: true,
    reports: true,
    topics: true,
    edits: true,
    pins: true,
    order: true,
    notify: true,
    replace: false,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    /// The agent session that asked. A browser is none.
    #[serde(rename = "self")]
    caller: Option<&'static str>,
    features: Features,
    owner_names: Vec<Box<RawValue>>,
    retired: Vec<String>,
    rooms: Vec<Box<RawValue>>,
}

impl Office {
    pub(super) async fn console_view(
        &self,
        view: View,
        browser: CurrentStatus,
    ) -> Result<Reply, Problem> {
        if browser.scope != "owner" || browser.account.identity.role != Role::Owner {
            let reason = match view {
                View::History(..) => SEARCH_ONLY,
                _ => PRIMARY_ONLY,
            };
            return Ok(refusal(403, "FORBIDDEN", reason));
        }
        match view {
            View::List => self.console_rooms(browser).await,
            View::Room(Some(RoomId(id)), window) => self.console_room(id, window, browser).await,
            View::History(_, _, None) => Ok(refusal(400, "INVALID_INPUT", PAGES)),
            View::History(Some(RoomId(room)), Some(RoomId(message)), Some(page)) => {
                self.console_history(room, message, page, browser).await
            }
            View::Room(None, _) | View::History(None, ..) => Ok(unnamed()),
            View::History(_, None, _) => Ok(refusal(404, "NOT_FOUND", NO_MESSAGE)),
        }
    }

    async fn console_rooms(&self, browser: CurrentStatus) -> Result<Reply, Problem> {
        let panes = Observed::now().await;
        let listing = self
            .reader
            .read_from(move |root| {
                let directory =
                    office_rooms::console_rooms(root, panes.moment()).map_err(|_| ())?;
                Ok(Listing {
                    caller: None,
                    features: FEATURES,
                    owner_names: directory.owner_names,
                    retired: chat_retired::retired_sessions(root).map_err(|_| ())?,
                    rooms: directory.rooms,
                })
            })
            .await
            .map_err(|_| UNAVAILABLE)?;
        drop(live_session(&self.sessions, &browser).await?);
        serialize_success(listing)
    }

    async fn console_room(
        &self,
        id: String,
        window: ConsoleWindow,
        browser: CurrentStatus,
    ) -> Result<Reply, Problem> {
        let scope = browser.scope.clone();
        let room = id.clone();
        let panes = Observed::now().await;
        let view = self
            .reader
            .read_from(move |root| {
                if !roster::can_access_room(root, &scope, &room).map_err(|_| ())? {
                    return Ok(None);
                }
                office_rooms::console_room(root, &room, window, panes.moment()).map_err(|_| ())
            })
            .await
            .map_err(|_| UNAVAILABLE)?;
        drop(live_session(&self.sessions, &browser).await?);
        match view {
            Some(view) => serialize_success(view),
            None => Ok(missing(&id)),
        }
    }

    async fn console_history(
        &self,
        id: String,
        message: String,
        page: HistoryPage,
        browser: CurrentStatus,
    ) -> Result<Reply, Problem> {
        let scope = browser.scope.clone();
        let room = id.clone();
        let history = self
            .reader
            .read_from(move |root| {
                if !roster::can_access_room(root, &scope, &room).map_err(|_| ())? {
                    return Ok(ConsoleHistory::NoRoom);
                }
                office_rooms::console_history(root, &room, &message, page).map_err(|_| ())
            })
            .await
            .map_err(|_| UNAVAILABLE)?;
        drop(live_session(&self.sessions, &browser).await?);
        Ok(match history {
            ConsoleHistory::Page(page) => return serialize_success(page),
            ConsoleHistory::NoRoom => missing(&id),
            ConsoleHistory::Direct => refusal(404, "NOT_FOUND", "Channel not found"),
            ConsoleHistory::NoMessage => refusal(404, "NOT_FOUND", NO_MESSAGE),
            ConsoleHistory::TooLarge(reason) => refusal(400, "INVALID_INPUT", reason),
        })
    }
}

fn missing(id: &str) -> Reply {
    refusal(404, "NOT_FOUND", &format!("No chatroom {id}"))
}

/// The reply for a room ID that no room can have.
fn unnamed() -> Reply {
    refusal(404, "NOT_FOUND", "No such chatroom")
}

/// What the Office observed outside the store for one room read.
struct Observed {
    now: f64,
    panes: Option<String>,
}

impl Observed {
    /// The pane listing of the Office's tmux server settles whether a seat's session
    /// is running. A listing that cannot be read leaves that unsaid.
    async fn now() -> Self {
        let socket = tmux_observation::office_socket_name();
        let panes = timeout(Duration::from_secs(1), tmux_observation::liveness(&socket))
            .await
            .ok()
            .flatten();
        Self {
            now: now_ms() as f64,
            panes,
        }
    }

    fn moment(&self) -> ConsoleMoment<'_> {
        ConsoleMoment {
            now: self.now,
            panes: self.panes.as_deref(),
        }
    }
}
