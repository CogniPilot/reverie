//! Shared chat read workflow for the native CLI and existing agent transports.
mod delivery;
mod discovery;
pub mod notice;
mod presentation;
mod protocol;
mod send;
#[cfg(test)]
mod tests;
mod wire;

use clap::Args;
pub(super) use delivery::report as delivery_report;
pub use presentation::render;
pub use protocol::{pins_protocol_entry, protocol_entry};
use reverie_contracts::js_json::{self, Object, Value};
pub(super) use send::{Say, clear_history, open_direct, say};
use std::fmt::Write as _;
pub use wire::output_json;

const PART_UNITS: usize = 2400;

pub(super) fn room_id(data: &Object, selector: &str) -> Option<String> {
    discovery::resolve(data, Some(selector))
        .ok()
        .map(|room| room.id)
}

#[derive(Args, serde::Deserialize)]
#[serde(default)]
pub struct Options {
    /// Channel name or ID.
    #[arg(value_name = "ROOM", conflicts_with = "room")]
    pub target: Option<String>,
    /// Channel name or ID, or the room last addressed to this employee.
    #[arg(short = 'r', long, value_name = "ROOM")]
    pub room: Option<String>,
    /// Read the next unread page. The server advances your own room cursor.
    #[arg(long, conflicts_with = "message")]
    pub unread: bool,
    /// Use the shared human Office channels and their recent history.
    #[arg(long, conflicts_with_all = ["unread", "message"])]
    pub shared_office: bool,
    #[arg(skip)]
    #[serde(skip)]
    pub pins: bool,
    /// Maximum number of messages in a history page.
    #[arg(short = 'n', long, default_value_t = 30, value_parser = clap::value_parser!(u32).range(1..))]
    pub limit: u32,
    /// Read one exact message ID, including archived history.
    #[arg(long, value_name = "ID")]
    pub message: Option<String>,
    /// Print a numbered part of an exact read, with whole Unicode code points.
    #[arg(long, requires = "message", value_parser = clap::value_parser!(u32).range(1..))]
    pub part: Option<u32>,
    /// Acknowledge delivery after receiving the exact response.
    #[arg(long, requires = "message")]
    pub acknowledge: bool,
    #[arg(skip)]
    pub json: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            target: None,
            room: None,
            unread: false,
            shared_office: false,
            pins: false,
            limit: 30,
            message: None,
            part: None,
            acknowledge: false,
            json: false,
        }
    }
}

#[derive(Args)]
pub struct PinOptions {
    /// Channel name or ID.
    #[arg(value_name = "ROOM", conflicts_with = "room")]
    target: Option<String>,
    /// Channel name or ID, or the room last addressed to this employee.
    #[arg(short = 'r', long, value_name = "ROOM")]
    room: Option<String>,
}

impl PinOptions {
    pub(super) fn read(self, human: bool) -> Options {
        Options {
            target: self.target,
            room: self.room,
            pins: true,
            shared_office: human,
            ..Options::default()
        }
    }
}

impl Options {
    fn selector(&self) -> Option<&str> {
        self.room
            .as_deref()
            .or(self.target.as_deref())
            .filter(|value| !value.is_empty())
    }
}

pub struct Request {
    pub path: String,
    pub query: Vec<(&'static str, String)>,
    pub body: Option<String>,
}

impl Request {
    pub fn suffix(&self) -> String {
        let mut path = self.path.clone();
        for (index, (key, value)) in self.query.iter().enumerate() {
            let delimiter = if index == 0 { '?' } else { '&' };
            let _ = write!(path, "{delimiter}{key}={}", escape_component(value));
        }
        path
    }
}

pub struct View {
    pub room: String,
    pub members: Value,
    pub data: Value,
    pub exact: bool,
    pub pins: bool,
    pub part: Option<u32>,
}

pub enum Event {
    Request(Request),
    Display(View),
    Done {
        error: Option<String>,
        acknowledged: bool,
    },
}

enum Phase {
    Directory,
    History(discovery::Room),
    Displayed(Option<Acknowledgement>),
    Acknowledging(String),
    Finished,
}

struct Acknowledgement {
    path: String,
    id: String,
    token: String,
}

pub struct ReadFlow {
    options: Options,
    phase: Phase,
}

impl ReadFlow {
    pub fn start(options: Options) -> (Self, Event) {
        let invalid_segment = options
            .message
            .as_deref()
            .is_some_and(|id| !segment_allowed(id));
        let message = options.message.is_some();
        let error = if options.pins
            && (options.unread || message || options.acknowledge || options.part.is_some())
        {
            Some("Pins are a separate read of the selected channel")
        } else if options.shared_office && (options.unread || message) {
            Some("Shared Office reads show recent channel history")
        } else if options.unread && message {
            Some("Choose either --unread or --message")
        } else if options.acknowledge && !message {
            Some("--acknowledge requires --message")
        } else if options.part.is_some() && !message {
            Some("--part requires --message")
        } else if options.part.is_some() && options.json {
            Some("--part cannot be combined with --json")
        } else if options.part == Some(0) || options.limit == 0 || invalid_segment {
            Some("Use a positive limit and part, and a valid exact message ID")
        } else {
            None
        };
        let (phase, event) = if let Some(error) = error {
            (Phase::Finished, failed(error))
        } else {
            (
                Phase::Directory,
                Event::Request(directory_request(options.shared_office, options.selector())),
            )
        };
        (Self { options, phase }, event)
    }

    pub fn received(&mut self, status: u16, wire: &str) -> Event {
        let prior = std::mem::replace(&mut self.phase, Phase::Finished);
        let data = wire::successful_data(status, wire);
        match prior {
            Phase::Directory => {
                match data.and_then(|data| discovery::resolve(&data, self.options.selector())) {
                    Ok(room) => self.request_history(room),
                    Err(error) => failed(error),
                }
            }
            Phase::History(room) => match data {
                Ok(data) if self.options.pins => self.pins(room, data),
                Ok(data) if self.options.shared_office => self.shared_history(room, data),
                Ok(data) if self.options.message.is_some() => self.exact(room, data),
                Ok(data) if wire::messages(&data).is_some() => self.display(room, data, None),
                Ok(_) => failed("Unrecognized chat history response"),
                Err(error) => failed(error),
            },
            Phase::Acknowledging(id) => {
                if data.is_ok_and(|data| {
                    wire::text(&data, "acknowledged").as_deref() == Some(id.as_str())
                }) {
                    Event::Done {
                        error: None,
                        acknowledged: true,
                    }
                } else {
                    failed(
                        "Acknowledgement unconfirmed. Run reverie chat delivery-status before retrying.",
                    )
                }
            }
            _ => failed("Unexpected Office chat response"),
        }
    }

    fn request_history(&mut self, room: discovery::Room) -> Event {
        let id = escape_component(&room.id);
        let request = if self.options.pins {
            let root = if self.options.shared_office {
                "/api/office/rooms"
            } else {
                "/api/v1/chatrooms"
            };
            Request {
                path: format!("{root}/{id}/pins"),
                query: Vec::new(),
                body: None,
            }
        } else if self.options.shared_office {
            Request {
                path: format!("/api/office/rooms/{id}"),
                query: Vec::new(),
                body: None,
            }
        } else if let Some(message) = self.options.message.as_deref() {
            exact_request(&room.id, message)
        } else {
            Request {
                path: format!(
                    "/api/v1/chatrooms/{id}/{}",
                    if self.options.unread {
                        "unread"
                    } else {
                        "messages"
                    }
                ),
                query: vec![("limit", self.options.limit.to_string())],
                body: None,
            }
        };
        self.phase = Phase::History(room);
        Event::Request(request)
    }

    fn pins(&mut self, room: discovery::Room, data: Object) -> Event {
        if wire::pins_match(&data, &room.id) {
            self.display(room, data, None)
        } else {
            failed("The pinned-message response did not match the selected channel")
        }
    }

    fn shared_history(&mut self, room: discovery::Room, mut data: Object) -> Event {
        if wire::object(data.get("room"))
            .and_then(|record| wire::text(record, "id"))
            .as_deref()
            != Some(&room.id)
        {
            return failed("The shared Office response did not match the selected channel");
        }
        let key: Vec<_> = "messages".encode_utf16().collect();
        let Some(Value::Array(mut messages)) = data.remove(&key) else {
            return failed("Unrecognized chat history response");
        };
        let omit = messages.len().saturating_sub(self.options.limit as usize);
        messages.drain(..omit);
        data.insert(key, Value::Array(messages));
        self.display(room, data, None)
    }

    fn exact(&mut self, room: discovery::Room, mut data: Object) -> Event {
        let Some(message_id) = self.options.message.as_deref() else {
            return failed("No exact message requested");
        };
        let Some((message, token)) = wire::exact_message(&data, &room.id, message_id) else {
            return failed("Unrecognized exact-message response; nothing acknowledged");
        };
        let parts = char::decode_utf16(message.iter().copied())
            .count()
            .div_ceil(PART_UNITS)
            .max(1);
        if self.options.part.is_some_and(|part| part as usize > parts) {
            return failed(format!("--part must be between 1 and {parts}"));
        }
        let acknowledgement = self.options.acknowledge.then(|| Acknowledgement {
            path: format!(
                "/api/v1/chatrooms/{}/messages/{}/read-ack",
                escape_component(&room.id),
                escape_component(message_id)
            ),
            id: message_id.to_owned(),
            token,
        });
        data.remove(&"readToken".encode_utf16().collect::<Vec<_>>());
        self.display(room, data, acknowledgement)
    }

    fn display(
        &mut self,
        room: discovery::Room,
        data: Object,
        acknowledgement: Option<Acknowledgement>,
    ) -> Event {
        self.phase = Phase::Displayed(acknowledgement);
        Event::Display(View {
            room: room.id,
            members: room.members,
            data: Value::Object(data),
            exact: self.options.message.is_some(),
            pins: self.options.pins,
            part: self.options.part,
        })
    }

    /// Continue only after the caller has accepted the view for output.
    pub fn displayed(&mut self) -> Event {
        match std::mem::replace(&mut self.phase, Phase::Finished) {
            Phase::Displayed(Some(ack)) => {
                let mut body = String::from("{\"readToken\":");
                js_json::quote(&mut body, &ack.token.encode_utf16().collect::<Vec<_>>());
                body.push('}');
                self.phase = Phase::Acknowledging(ack.id);
                Event::Request(Request {
                    path: ack.path,
                    query: Vec::new(),
                    body: Some(body),
                })
            }
            Phase::Displayed(None) => Event::Done {
                error: None,
                acknowledged: false,
            },
            _ => failed("Chat view was not ready for acknowledgement"),
        }
    }
}

fn failed(error: impl Into<String>) -> Event {
    Event::Done {
        error: Some(error.into()),
        acknowledged: false,
    }
}

fn directory_request(shared: bool, selector: Option<&str>) -> Request {
    Request {
        path: if shared {
            "/api/office/rooms"
        } else {
            "/api/v1/chatrooms"
        }
        .to_owned(),
        query: (!shared && selector.is_none())
            .then(|| ("member", "self".to_owned()))
            .into_iter()
            .collect(),
        body: None,
    }
}

fn exact_request(room: &str, message: &str) -> Request {
    Request {
        path: format!(
            "/api/v1/chatrooms/{}/messages/{}",
            escape_component(room),
            escape_component(message)
        ),
        query: Vec::new(),
        body: None,
    }
}

fn segment_allowed(text: &str) -> bool {
    !matches!(text, "" | "." | "..") && text.encode_utf16().count() <= 200
}

fn escape_component(text: &str) -> String {
    let mut escaped = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            escaped.push(char::from(byte));
        } else {
            let _ = write!(escaped, "%{byte:02X}");
        }
    }
    escaped
}
