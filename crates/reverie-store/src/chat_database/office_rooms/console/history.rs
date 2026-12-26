//! A page of a channel's stored history around one message, for a jump to a message
//! that has left the live window.
use super::super::{
    Error,
    pages::Row,
    post::{StoredRoom, direct, encode, text},
    read_catalog,
};
use super::window::shown;
use crate::chat_database::read::read_history_window;
use reverie_contracts::js_json::{Object, Value};
use serde_json::value::RawValue;
use std::path::Path;

/// The messages a history page carries.
const PAGE: u32 = 50;

/// Which side of the message the page shows.
#[derive(Clone, Copy)]
pub enum HistoryPage {
    /// The message with half a page on each side.
    Around,
    Older,
    Newer,
}

pub enum ConsoleHistory {
    Page(Box<RawValue>),
    NoRoom,
    /// A direct conversation has no history pages.
    Direct,
    NoMessage,
    /// The page is larger than one reply may be.
    TooLarge(&'static str),
}

pub fn console_history(
    root: &Path,
    room: &str,
    message: &str,
    page: HistoryPage,
) -> Result<ConsoleHistory, Error> {
    let (older, newer, include) = match page {
        HistoryPage::Around => (PAGE / 2, PAGE / 2, true),
        HistoryPage::Older => (PAGE, 0, false),
        HistoryPage::Newer => (0, PAGE, false),
    };
    read_catalog(root, ConsoleHistory::NoRoom, |db| {
        let Some(stored) = StoredRoom::read(db, room)? else {
            return Ok(ConsoleHistory::NoRoom);
        };
        if direct(&stored.record) {
            return Ok(ConsoleHistory::Direct);
        }
        let window = match read_history_window(db, room, message, older, newer, include) {
            Ok(Some(window)) => window,
            Ok(None) => return Ok(ConsoleHistory::NoMessage),
            Err(Error::Limit(reason)) => return Ok(ConsoleHistory::TooLarge(reason)),
            Err(error) => return Err(error),
        };
        let messages = window
            .messages
            .iter()
            .map(|raw| Row::from_history(room, raw).map(|row| shown(&row)))
            .collect::<Result<_, _>>()?;
        let mut reply = Object::default();
        reply.set("roomId", text(room));
        reply.set("messageId", text(message));
        reply.set("messages", Value::Array(messages));
        reply.set("olderMore", Value::Bool(window.older_more));
        reply.set("newerMore", Value::Bool(window.newer_more));
        let reply = RawValue::from_string(encode(&Value::Object(reply)))?;
        Ok(ConsoleHistory::Page(reply))
    })
}
