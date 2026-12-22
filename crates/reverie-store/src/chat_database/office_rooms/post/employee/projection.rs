//! Guard observations and confirmation data for employee chat posts.
use super::{
    Context, EmployeeDraft, EmployeePost, Error, RawValue, Snapshot, Value, primary_timezone, seen,
    to_raw_value,
};
use crate::chat_database::office_rooms::{
    agent_messages::AgentRoom,
    pages::{Row, window},
};
use reverie_contracts::{
    js_json,
    pane_text::{Style, quote},
};
use reverie_core::chat_window::{self, Sender};
use rusqlite::Connection;
use serde::Serialize;
use serde_json::json;
use std::{collections::BTreeSet, io, path::Path};

pub(super) struct PostRead {
    pub(super) to: Option<Box<RawValue>>,
    pub(super) crossed: Option<Box<RawValue>>,
    time_zone: String,
    to_ignored: bool,
    warnings: Vec<Warning>,
    guard: Option<Guard>,
}

struct Guard {
    source: String,
    if_latest: bool,
}

enum Crossing {
    Clear(String),
    Refused(Box<RawValue>),
}

struct Addressed {
    to: Option<Box<RawValue>>,
    ignored: bool,
}

#[derive(Serialize)]
struct Warning {
    code: &'static str,
    text: String,
    names: Vec<String>,
}

impl PostRead {
    pub(super) fn prepare(
        root: &Path,
        db: &Connection,
        scope: &Context<'_>,
        room: &Snapshot,
        draft: &EmployeeDraft,
    ) -> Result<Option<Self>, Error> {
        let Some(addressed) = addresses(&room.room, draft.to.as_deref())? else {
            return Ok(None);
        };
        let prior = seen(root, scope)?;
        let rows = if draft.guarded() || prior.is_some() {
            window(db, scope.id)?
        } else {
            Vec::new()
        };
        let views = rows.iter().map(Row::view).collect::<Vec<_>>();
        let (guard, crossed) = if draft.guarded() {
            let cursor = draft.cursor(prior.as_ref());
            match crossing(&rows, &views, cursor, scope.caller.session())? {
                Crossing::Clear(source) => (
                    Some(Guard {
                        source,
                        if_latest: draft.if_latest.is_some(),
                    }),
                    None,
                ),
                Crossing::Refused(payload) => (None, Some(payload)),
            }
        } else {
            (None, None)
        };
        let warnings = prior
            .as_ref()
            .and_then(|mark| unread(&rows, &views, scope.caller.session(), mark))
            .into_iter()
            .collect();
        Ok(Some(Self {
            to: addressed.to,
            crossed,
            time_zone: primary_timezone(root).map_err(io::Error::other)?,
            to_ignored: addressed.ignored,
            warnings,
            guard,
        }))
    }

    pub(super) fn current(
        &self,
        db: &Connection,
        root: &Path,
        scope: &Context<'_>,
    ) -> Result<bool, Error> {
        let Some(guard) = &self.guard else {
            return Ok(true);
        };
        if guard.if_latest && seen(root, scope)?.is_none_or(|mark| mark.message_id != guard.source)
        {
            return Ok(false);
        }
        let rows = window(db, scope.id)?;
        let views = rows.iter().map(Row::view).collect::<Vec<_>>();
        Ok(chat_window::crossing(
            &views,
            &guard.source,
            Sender::Agent(scope.caller.session()),
            None,
        )
        .is_some_and(|crossing| crossing.count == 0))
    }

    pub(super) fn saved(self, message: Box<RawValue>) -> Result<EmployeePost, Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Saved {
            message: Box<RawValue>,
            time_zone: String,
            #[serde(skip_serializing_if = "std::ops::Not::not")]
            to_ignored: bool,
            #[serde(skip_serializing_if = "Vec::is_empty")]
            warnings: Vec<Warning>,
        }
        Ok(EmployeePost::Saved(to_raw_value(&Saved {
            message,
            time_zone: self.time_zone,
            to_ignored: self.to_ignored,
            warnings: self.warnings,
        })?))
    }
}

fn crossing(
    rows: &[Row],
    views: &[chat_window::Message<'_>],
    cursor: Option<&str>,
    caller: &str,
) -> Result<Crossing, Error> {
    let Some(cursor) = cursor else {
        let conflict = json!({"success":false,"errorCode":"CHAT_NO_READ_MARK",
            "error":"No read position in this room yet. Read it before posting."});
        return Ok(Crossing::Refused(to_raw_value(&conflict)?));
    };
    let Some(result) = chat_window::crossing(views, cursor, Sender::Agent(caller), None) else {
        let conflict = json!({"success":false,"errorCode":"CHAT_NEWER_MESSAGES",
            "error":"That message is outside the recent room history. Read the room before posting.",
            "data":{"newer":[],"more":false}});
        return Ok(Crossing::Refused(to_raw_value(&conflict)?));
    };
    if result.count == 0 {
        return Ok(Crossing::Clear(cursor.to_owned()));
    }
    let newer: Vec<_> = result.latest.iter().map(|index| {
        let row = &rows[*index];
        json!({"id":row.id,"at":row.at,"from":name(row),"excerpt":safe_text(row.body().get("text"), 200)})
    }).collect();
    let conflict = json!({"success":false,"errorCode":"CHAT_NEWER_MESSAGES",
        "error":format!("{} newer messages arrived since the selected read.",result.count),
        "data":{"more":result.count > newer.len(),"newer":newer}});
    Ok(Crossing::Refused(to_raw_value(&conflict)?))
}

fn unread(
    rows: &[Row],
    views: &[chat_window::Message<'_>],
    caller: &str,
    mark: &crate::chat_cursors::Mark,
) -> Option<Warning> {
    let page = chat_window::unread_page(
        views,
        caller,
        Some(chat_window::Cursor {
            id: &mark.message_id,
            at: mark.at,
        }),
        rows.len(),
    );
    let total = page.indices.len();
    if total == 0 {
        return None;
    }
    let names = page
        .indices
        .iter()
        .map(|&index| name(&rows[index]))
        .collect::<BTreeSet<_>>();
    Some(Warning {
        code: "newer-unread",
        text: format!(
            "Your message was posted. {total} unread messages arrived before it. Run reverie chat read --unread to catch up."
        ),
        names: names.into_iter().take(12).collect(),
    })
}

fn name(row: &Row) -> String {
    if let Some(Value::Object(from)) = row.body().get("from") {
        safe_text(from.get("name"), 60)
    } else {
        String::new()
    }
}

fn safe_text(value: Option<&Value>, limit: usize) -> String {
    match value {
        Some(Value::String(units)) => quote(units, limit, Style::Strict),
        _ => String::new(),
    }
}

fn addresses(room: &AgentRoom, tokens: Option<&[String]>) -> Result<Option<Addressed>, Error> {
    let tokens = tokens.unwrap_or_default();
    if !room.is_dm() {
        let ignored = !(tokens.is_empty()
            || (tokens.len() == 1 && tokens[0].trim().eq_ignore_ascii_case("all")));
        return Ok(Some(Addressed { to: None, ignored }));
    }
    let mut recipients = Vec::new();
    for token in tokens {
        let token = token.trim();
        match token.to_lowercase().as_str() {
            "all" | "everyone" | "room" => {
                return Ok(Some(Addressed {
                    to: None,
                    ignored: false,
                }));
            }
            "user" | "human" | "me" => recipients.push("user"),
            "coordinator" | "orchestrator" => {
                let first = room
                    .members
                    .iter()
                    .find(|member| member.role.as_deref() == Some("coordinator"));
                let Some(first) = first else {
                    return Ok(None);
                };
                recipients.push(first.session_id.as_str());
            }
            _ => {
                let Some(recipient) = member(room, token) else {
                    return Ok(None);
                };
                recipients.push(recipient);
            }
        }
    }
    let to = (!recipients.is_empty())
        .then(|| to_raw_value(&recipients))
        .transpose()?;
    Ok(Some(Addressed { to, ignored: false }))
}

fn member<'a>(room: &'a AgentRoom, token: &str) -> Option<&'a str> {
    let exact = room
        .members
        .iter()
        .find(|member| member.session_id == token);
    if let Some(exact) = exact {
        return Some(&exact.session_id);
    }
    let token_lower = token.to_lowercase();
    let mut names = room.members.iter().filter(|member| {
        member
            .last_name
            .as_ref()
            .and_then(|raw| {
                let Value::String(name) = js_json::parse(raw.get(), 1).ok()? else {
                    return None;
                };
                String::from_utf16(&name).ok()
            })
            .is_some_and(|name| name.to_lowercase() == token_lower)
    });
    if let Some(name) = names.next() {
        return names.next().is_none().then_some(name.session_id.as_str());
    }
    let mut prefixes = room
        .members
        .iter()
        .filter(|member| token.encode_utf16().count() >= 8 && member.session_id.starts_with(token));
    let first = prefixes.next()?;
    prefixes
        .next()
        .is_none()
        .then_some(first.session_id.as_str())
}
