use super::{Error, RoomRecord, Store};
use rusqlite::{
    Connection, OptionalExtension, Params, Row, Statement, params, params_from_iter, types::Value,
};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

const OWNER_NOTICES: &str =
    "SELECT data FROM messages INDEXED BY messages_owner_notice WHERE room_id = ?
    AND json_extract(data, '$.from.kind') = 'user'
    AND json_extract(data, '$.from.mark') IN ('owner_typed', 'owner_spoken')";
const DIRECT_ANSWERS: &str =
    "SELECT data FROM messages INDEXED BY messages_notice_reply WHERE room_id = ?
    AND json_extract(data, '$.from.kind') = 'agent' AND json_extract(data, '$.replyTo') IS NOT NULL
    AND json_extract(data, '$.replyTo') IN (SELECT value FROM json_each(?)) LIMIT ?";
const OTHER_ANSWERS: &str = "SELECT data FROM messages INDEXED BY messages_multiple_answers WHERE room_id = ?
    AND json_extract(data, '$.from.kind') = 'agent' AND json_extract(data, '$.alsoAnswers') IS NOT NULL
    AND EXISTS (SELECT 1 FROM json_each(data, '$.alsoAnswers') WHERE value IN (SELECT value FROM json_each(?)))
    AND json_extract(data, '$.replyTo') NOT IN (SELECT value FROM json_each(?)) LIMIT ?";

static SEARCH_WORD: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"[\p{L}\p{N}_]+").expect("constant chat search pattern"));

#[derive(Clone, Serialize, Deserialize)]
pub struct Cursor {
    pub at: f64,
    pub id: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchCursor {
    pub at: f64,
    pub id: String,
    pub room_id: String,
}

#[derive(Serialize)]
struct SearchHit {
    #[serde(flatten)]
    cursor: SearchCursor,
    sender: String,
    text: String,
}

#[derive(Serialize)]
pub struct SearchPage {
    hits: Vec<SearchHit>,
    next: Option<SearchCursor>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryWindow {
    pub(super) messages: Vec<String>,
    pub(super) older_more: bool,
    pub(super) newer_more: bool,
}

struct MessageSize {
    cursor: Cursor,
    bytes: i64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoticeBudget {
    pub(super) rows: i64,
    pub(super) reply_rows: Option<i64>,
    pub(super) bytes: i64,
}

#[derive(Serialize)]
pub struct NoticePage {
    pub(super) messages: Vec<String>,
    pub(super) replies: Vec<String>,
    pub(super) complete: bool,
    pub(super) before: Option<Cursor>,
    pub(super) budget: NoticeBudget,
    #[serde(skip)]
    pub(super) answers_complete: bool,
}

#[derive(Serialize)]
pub struct StoredRoom {
    pub(super) data: String,
    pub(super) messages: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StoredMessage {
    pub(super) room_id: String,
    pub(super) id: String,
    data: String,
}

#[derive(Serialize)]
pub struct Contents {
    pub(super) rooms: Vec<RoomRecord>,
    pub(super) messages: Vec<StoredMessage>,
}

impl Store {
    pub fn message(&self, room: &str, id: &str) -> Result<Option<String>, Error> {
        Ok(self
            .db
            .prepare_cached("SELECT data FROM messages WHERE room_id = ? AND id = ?")?
            .query_row([room, id], |row| row.get(0))
            .optional()?)
    }

    pub fn rooms(&self, limit: Option<u32>) -> Result<Vec<StoredRoom>, Error> {
        let mut statement = self.db.prepare(match limit {
            Some(_) => "SELECT data FROM (SELECT data, at, id FROM messages WHERE room_id = ? ORDER BY at DESC, id DESC LIMIT ?) ORDER BY at, id",
            None => "SELECT data FROM messages WHERE room_id = ? ORDER BY at, id",
        })?;
        let rooms = room_records(&self.db)?;
        rooms
            .into_iter()
            .map(|room| {
                let messages = match limit {
                    Some(limit) => {
                        collect(&mut statement, params![room.id, limit], |row| row.get(0))?
                    }
                    None => collect(&mut statement, [room.id], |row| row.get(0))?,
                };
                Ok(StoredRoom {
                    data: room.data,
                    messages,
                })
            })
            .collect()
    }

    pub fn contents(&self) -> Result<Contents, Error> {
        let mut statement = self.db.prepare("SELECT room_id, id, data FROM messages")?;
        let messages = collect(&mut statement, [], |row| {
            Ok(StoredMessage {
                room_id: row.get(0)?,
                id: row.get(1)?,
                data: row.get(2)?,
            })
        })?;
        Ok(Contents {
            rooms: room_records(&self.db)?,
            messages,
        })
    }

    pub fn search(
        &self,
        rooms: &[String],
        query: &str,
        before: Option<SearchCursor>,
    ) -> Result<SearchPage, Error> {
        search(&self.db, rooms, query, before)
    }

    pub fn history_window(
        &self,
        room: &str,
        id: &str,
        older: u32,
        newer: u32,
        include: bool,
    ) -> Result<Option<HistoryWindow>, Error> {
        read_history_window(&self.db, room, id, older, newer, include)
    }

    pub fn notice_history(
        &self,
        room: &str,
        budget: NoticeBudget,
        before: Option<Cursor>,
    ) -> Result<NoticePage, Error> {
        read_notice_page(&self.db, room, budget, before)
    }
}

/// The stored messages around one message of a room, at most `older` before and `newer` after it.
pub(super) fn read_history_window(
    db: &Connection,
    room: &str,
    id: &str,
    older: u32,
    newer: u32,
    include: bool,
) -> Result<Option<HistoryWindow>, Error> {
    let Some(anchor) = db
        .prepare_cached(
            "SELECT at, id, length(CAST(data AS BLOB)) FROM messages WHERE room_id = ? AND id = ?",
        )?
        .query_row([room, id], message_size)
        .optional()?
    else {
        return Ok(None);
    };
    let before = window_side(db, room, &anchor.cursor, older, true)?;
    let after = window_side(db, room, &anchor.cursor, newer, false)?;
    let selected: Vec<_> = before
        .iter()
        .take(older as usize)
        .rev()
        .chain(include.then_some(&anchor))
        .chain(after.iter().take(newer as usize))
        .collect();
    let messages = window_bodies(db, room, &selected)?;
    Ok(Some(HistoryWindow {
        messages,
        older_more: before.len() > older as usize,
        newer_more: after.len() > newer as usize,
    }))
}

pub(super) fn read_notice_page(
    db: &Connection,
    room: &str,
    mut budget: NoticeBudget,
    before: Option<Cursor>,
) -> Result<NoticePage, Error> {
    let mut arguments = vec![Value::Text(room.to_owned())];
    let owner_limit = budget.rows.clamp(0, 1000);
    let filter = if let Some(cursor) = &before {
        arguments.extend([Value::Real(cursor.at), Value::Text(cursor.id.clone())]);
        "AND (at, id) < (?, ?)"
    } else {
        ""
    };
    arguments.push(Value::Integer(owner_limit + 1));
    let sql = format!("{OWNER_NOTICES} {filter} ORDER BY at DESC, id DESC LIMIT ?");
    let mut statement = db.prepare_cached(&sql)?;
    let mut messages = Vec::new();
    let complete = take_bounded(
        &mut statement,
        params_from_iter(arguments),
        &mut messages,
        owner_limit,
        &mut budget.bytes,
    )?;
    budget.rows -= messages.len() as i64;
    let next = if complete {
        None
    } else if let Some(last) = messages.last() {
        Some(serde_json::from_str(last)?)
    } else {
        before
    };
    let mut replies = Vec::new();
    let answers_complete = if messages.is_empty() {
        true
    } else {
        take_answers(db, room, &messages, &mut replies, &mut budget)?
    };
    Ok(NoticePage {
        messages,
        replies,
        complete: complete && answers_complete,
        before: next,
        budget,
        answers_complete,
    })
}

fn take_answers(
    db: &Connection,
    room: &str,
    messages: &[String],
    replies: &mut Vec<String>,
    budget: &mut NoticeBudget,
) -> Result<bool, Error> {
    #[derive(Deserialize)]
    struct Id {
        id: String,
    }
    let ids = messages
        .iter()
        .map(|message| serde_json::from_str::<Id>(message).map(|row| row.id))
        .collect::<Result<Vec<_>, _>>()?;
    let ids = serde_json::to_string(&ids)?;
    let reply_rows = budget.reply_rows.as_mut().unwrap_or(&mut budget.rows);
    let limit = (*reply_rows).clamp(0, 1000);
    let mut direct = db.prepare_cached(DIRECT_ANSWERS)?;
    let complete = take_bounded(
        &mut direct,
        params![room, ids, limit + 1],
        replies,
        limit,
        &mut budget.bytes,
    )?;
    let left = limit - replies.len() as i64;
    let mut also = db.prepare_cached(OTHER_ANSWERS)?;
    let other_complete = take_bounded(
        &mut also,
        params![room, ids, ids, left + 1],
        replies,
        left,
        &mut budget.bytes,
    )?;
    *reply_rows -= replies.len() as i64;
    Ok(complete && other_complete)
}

fn take_bounded(
    statement: &mut Statement<'_>,
    parameters: impl Params,
    into: &mut Vec<String>,
    mut limit: i64,
    bytes: &mut i64,
) -> Result<bool, Error> {
    let mut rows = statement.query(parameters)?;
    while let Some(row) = rows.next()? {
        let data: &str = row
            .get_ref(0)?
            .as_str()
            .map_err(|_| Error::Refused("Invalid notice history row".into()))?;
        let length = data.len() as i64;
        if limit <= 0 || length > *bytes {
            return Ok(false);
        }
        *bytes -= length;
        limit -= 1;
        into.push(data.to_owned());
    }
    Ok(true)
}

fn message_size(row: &Row<'_>) -> rusqlite::Result<MessageSize> {
    Ok(MessageSize {
        cursor: Cursor {
            at: row.get(0)?,
            id: row.get(1)?,
        },
        bytes: row.get(2)?,
    })
}

fn window_side(
    connection: &Connection,
    room: &str,
    anchor: &Cursor,
    limit: u32,
    earlier: bool,
) -> Result<Vec<MessageSize>, Error> {
    let mut statement = connection.prepare_cached(if earlier {
        "SELECT at, id, length(CAST(data AS BLOB)) FROM messages WHERE room_id = ? AND (at, id) < (?, ?) ORDER BY at DESC, id DESC LIMIT ?"
    } else {
        "SELECT at, id, length(CAST(data AS BLOB)) FROM messages WHERE room_id = ? AND (at, id) > (?, ?) ORDER BY at, id LIMIT ?"
    })?;
    collect(
        &mut statement,
        params![room, anchor.at, anchor.id, i64::from(limit) + 1],
        message_size,
    )
}

fn window_bodies(
    connection: &Connection,
    room: &str,
    selected: &[&MessageSize],
) -> Result<Vec<String>, Error> {
    if selected.iter().map(|row| row.bytes).sum::<i64>() > 1024 * 1024 {
        return Err(Error::Limit("History exceeds the bounded response size"));
    }
    if selected.is_empty() {
        return Ok(vec![]);
    }
    let sql = format!(
        "SELECT data FROM messages WHERE room_id = ? AND id IN ({}) ORDER BY at, id",
        placeholders(selected.len())
    );
    let args = std::iter::once(room).chain(selected.iter().map(|row| row.cursor.id.as_str()));
    let mut statement = connection.prepare_cached(&sql)?;
    collect(&mut statement, params_from_iter(args), |row| row.get(0))
}

fn placeholders(length: usize) -> String {
    std::iter::repeat_n("?", length)
        .collect::<Vec<_>>()
        .join(",")
}

fn push_search_cursor(args: &mut Vec<Value>, before: Option<SearchCursor>) -> &'static str {
    match before {
        Some(cursor) => {
            args.extend([
                Value::Real(cursor.at),
                Value::Text(cursor.id),
                Value::Text(cursor.room_id),
            ]);
            "AND (m.at, m.id, m.room_id) < (?, ?, ?)"
        }
        None => "",
    }
}

/// One page of full-text hits in the given rooms, newest first, after the cursor when one is given.
pub(super) fn search(
    db: &Connection,
    rooms: &[String],
    query: &str,
    before: Option<SearchCursor>,
) -> Result<SearchPage, Error> {
    let terms: Vec<_> = SEARCH_WORD.find_iter(query).take(13).collect();
    if terms.is_empty() || terms.len() > 12 || query.encode_utf16().count() > 160 {
        return Err(Error::Limit("Use 1–12 words, at most 160 characters"));
    }
    if rooms.len() > 500 {
        return Err(Error::Limit("Select a channel to narrow the search"));
    }
    if rooms.is_empty() {
        return Ok(SearchPage {
            hits: vec![],
            next: None,
        });
    }
    let expression = terms
        .iter()
        .map(|item| format!("\"{}\"*", item.as_str()))
        .collect::<Vec<_>>()
        .join(" AND ");
    let mut arguments = vec![Value::Text(expression)];
    arguments.extend(rooms.iter().cloned().map(Value::Text));
    let condition = push_search_cursor(&mut arguments, before);
    let sql = format!(
        "SELECT m.room_id, m.id, m.at,
        coalesce(substr(messages_fts.sender, 1, 160), '') AS sender,
        coalesce(substr(snippet(messages_fts, 0, '', '', ' … ', 48), 1, 2000), '') AS text
        FROM messages_fts JOIN messages m ON m.rowid = messages_fts.rowid
        WHERE messages_fts MATCH ? AND m.room_id IN ({})
        AND json_extract(m.data, '$.deleted') IS NULL {condition}
        ORDER BY m.at DESC, m.id DESC, m.room_id DESC LIMIT 31",
        placeholders(rooms.len())
    );
    let mut statement = db.prepare_cached(&sql)?;
    let mut hits = collect(&mut statement, params_from_iter(arguments), |row| {
        Ok(SearchHit {
            cursor: SearchCursor {
                room_id: row.get(0)?,
                id: row.get(1)?,
                at: row.get(2)?,
            },
            sender: row.get(3)?,
            text: row.get(4)?,
        })
    })?;
    let more = hits.len() > 30;
    hits.truncate(30);
    let next = if more {
        hits.last().map(|hit| hit.cursor.clone())
    } else {
        None
    };
    Ok(SearchPage { hits, next })
}

fn room_records(connection: &Connection) -> Result<Vec<RoomRecord>, Error> {
    let mut statement = connection.prepare("SELECT id, data FROM rooms")?;
    collect(&mut statement, [], |row| {
        Ok(RoomRecord {
            id: row.get(0)?,
            data: row.get(1)?,
        })
    })
}

fn collect<T>(
    statement: &mut Statement<'_>,
    parameters: impl Params,
    map: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, Error> {
    Ok(statement
        .query_map(parameters, map)?
        .collect::<Result<_, _>>()?)
}
