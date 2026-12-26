//! Translate Clap card commands into the public Board API requests.
mod fields;
mod output;
mod protocol;
pub(crate) use output::{Output, entry, message, refusal};
pub(crate) use protocol::run_protocol;

use super::{Card, INVALID, Reply, Result, array, field, object};
use crate::{OfficeRequest, ReadError, RequestMethod, chat, encode_component};
use clap::Args;
use fields::Fields;
use reverie_contracts::{
    board_issues::{ISSUE_STATUSES, ISSUE_TITLE_MAX, title_length, valid_id},
    js_json::{self, Object, Value},
};
use serde_json::{Map, Value as Wire, json};

const ISSUES: &str = "/api/board/issues";
const CONTEXT: &str = "/api/board/issue-context";
const INVALID_ID: (&str, &str) = ("invalid_issue", "Use an exact Board card ID");
const STALE: (&str, &str) = (
    "board_conflict",
    "The Board refused this change. Read the current card and revision before trying again.",
);

#[derive(Args)]
pub(crate) struct Add {
    /// Title of the card.
    #[arg(long, value_parser = title_arg)]
    title: String,
    #[command(flatten)]
    fields: Fields,
    /// Tag to add (repeatable).
    #[arg(long = "tag")]
    tags: Vec<String>,
    /// Exact milestone ID.
    #[arg(long)]
    milestone: Option<String>,
    /// Source chat message in ROOM:MESSAGE_ID form.
    #[arg(long)]
    from: Option<String>,
}

#[derive(Args)]
pub(crate) struct Set {
    id: String,
    /// Replace the title.
    #[arg(long, value_parser = title_arg)]
    title: Option<String>,
    #[command(flatten)]
    fields: Fields,
}

#[derive(Args)]
pub(crate) struct Move {
    id: String,
    #[arg(value_parser = clap::builder::PossibleValuesParser::new(ISSUE_STATUSES))]
    status: String,
    /// Supply a reason for blocked and wontdo.
    #[arg(long)]
    reason: Option<String>,
    /// Save only if the Board is still at this revision.
    #[arg(long, value_parser = clap::value_parser!(u64).range(..=9_007_199_254_740_991))]
    if_rev: Option<u64>,
}

#[derive(Args)]
pub(crate) struct Tag {
    id: String,
    #[arg(required = true, value_name = "TAG")]
    tags: Vec<String>,
    /// Remove these tags.
    #[arg(long)]
    remove: bool,
}

type SendResult = std::result::Result<String, ReadError>;

pub(in crate::board) struct Client<'a, Send> {
    base: &'a str,
    headers: Vec<(&'static str, String)>,
    worker: bool,
    send: Send,
}

fn title_arg(title: &str) -> std::result::Result<String, String> {
    match title_length(title) {
        0 => Err("--title is empty".into()),
        length if length > ISSUE_TITLE_MAX => Err(format!(
            "--title is {length} characters; the board keeps at most {ISSUE_TITLE_MAX}"
        )),
        _ => Ok(title.into()),
    }
}

pub(crate) fn run(
    card: &Card,
    base: &str,
    headers: Vec<(&'static str, String)>,
    worker: bool,
    send: impl FnMut(OfficeRequest<'_>) -> SendResult,
) -> Result<(String, String)> {
    Client::new(base, headers, worker, send).execute(card)
}

impl<'a, Send: FnMut(OfficeRequest<'_>) -> SendResult> Client<'a, Send> {
    pub(in crate::board) fn new(
        base: &'a str,
        headers: Vec<(&'static str, String)>,
        worker: bool,
        send: Send,
    ) -> Self {
        Self {
            base,
            headers,
            worker,
            send,
        }
    }

    pub(in crate::board) fn json_call(
        &mut self,
        method: RequestMethod,
        path: &str,
        body: Option<&str>,
    ) -> std::result::Result<Output, String> {
        if body.is_some() {
            self.add_browser_origin().map_err(message)?;
        }
        let raw = self.request(method, path, body).map_err(refusal)?;
        let Reply {
            success: true,
            data,
        } = serde_json::from_str(&raw).map_err(|_| message(INVALID))?
        else {
            return Err(message(INVALID));
        };
        let text = serde_json::from_str::<Wire>(data.get())
            .ok()
            .and_then(|value| serde_json::to_string_pretty(&value).ok())
            .unwrap_or_else(|| data.get().to_owned());
        Ok(Output {
            data: data.get().to_owned(),
            text,
            warning: None,
        })
    }
    fn execute(&mut self, card: &Card) -> Result<(String, String)> {
        let (id, body) = match card {
            Card::Add(add) => (None, Wire::Object(self.add_body(add)?).to_string()),
            Card::Set(set) => (
                Some(set.id.as_str()),
                Wire::Object(self.set_body(set)?).to_string(),
            ),
            Card::Move(change) => (
                Some(change.id.as_str()),
                Wire::Object(move_body(change)).to_string(),
            ),
            Card::Tag(tag) => (Some(tag.id.as_str()), self.tag_body(tag)?),
            Card::Show { .. } => return Err(INVALID),
        };
        let method = if id.is_some() {
            RequestMethod::Patch
        } else {
            RequestMethod::Post
        };
        let path = id.map_or_else(|| Ok(ISSUES.into()), card_path)?;
        self.add_browser_origin()?;
        let reply = self
            .request(method, &path, Some(&body))
            .map_err(write_error)?;
        receipt(&reply, id)
    }

    fn add_body(&mut self, add: &Add) -> Result<Map<String, Wire>> {
        let mut body = self.fields(&add.fields)?;
        body.insert("title".into(), json!(add.title));
        insert_nonempty(&mut body, "tags", &add.tags);
        insert(&mut body, "milestoneId", add.milestone.as_ref());
        if let Some(from) = &add.from {
            body.insert("source".into(), self.source(from)?);
        }
        Ok(body)
    }

    fn set_body(&mut self, set: &Set) -> Result<Map<String, Wire>> {
        let mut body = self.fields(&set.fields)?;
        insert(&mut body, "title", set.title.as_ref());
        if body.keys().all(|key| key == "ifRev") {
            return Err((
                "empty_change",
                "Give at least one card field, such as --title, --status or --scale",
            ));
        }
        Ok(body)
    }

    fn fields(&mut self, fields: &Fields) -> Result<Map<String, Wire>> {
        let context = fields.needs_context().then(|| self.context()).transpose()?;
        fields.body(context.as_ref())
    }

    fn context(&mut self) -> Result<Object> {
        let data = match self.request(RequestMethod::Get, CONTEXT, None) {
            Err(ReadError::Status(404) | ReadError::Api(404, _)) => {
                self.request(RequestMethod::Get, "/api/board", None)
            }
            result => result,
        }
        .map_err(|_| {
            (
                "board_context_unavailable",
                "The Office card roster or timezone is unavailable",
            )
        })?;
        Ok(board_data(&data)?.1)
    }

    pub(in crate::board) fn source(&mut self, source: &str) -> Result<Wire> {
        let invalid = (
            "invalid_source",
            "Use --from ROOM:MESSAGE_ID with an exact visible room or an unambiguous name",
        );
        let (room, message) = source
            .rsplit_once(':')
            .filter(|(room, id)| !room.is_empty() && !id.is_empty())
            .ok_or(invalid)?;
        let endpoint = if self.worker {
            "/api/v1/chatrooms?member=self"
        } else {
            "/api/office/rooms"
        };
        let response = self
            .request(RequestMethod::Get, endpoint, None)
            .map_err(|_| invalid)?;
        let (_, context) = board_data(&response)?;
        let room = chat::room_id(&context, room).ok_or(invalid)?;
        Ok(json!({"roomId":room,"messageId":message}))
    }

    fn tag_body(&mut self, change: &Tag) -> Result<String> {
        let response = self
            .request(RequestMethod::Get, &card_path(&change.id)?, None)
            .map_err(write_error)?;
        let (_, data) = board_data(&response)?;
        let card = exact_card(&data, Some(&change.id))?;
        let tags = array(card, "tags")
            .filter(|tags| tags.iter().all(|tag| matches!(tag, Value::String(_))))
            .ok_or(INVALID)?;
        let tags = tag_change(tags, change);
        let mut wire = format!(r#"{{"ifRev":{},"tags":"#, revision(&data)?);
        js_json::stringify(&Value::Array(tags), &mut wire);
        wire.push('}');
        Ok(wire)
    }

    pub(in crate::board) fn add_browser_origin(&mut self) -> Result<()> {
        // Browser sessions require same-origin evidence. The laptop transport
        // authenticates with its machine credential and refuses browser headers.
        if !self.worker {
            self.headers
                .push(("Origin", crate::request_origin(self.base)?));
        }
        Ok(())
    }

    pub(in crate::board) fn request(
        &mut self,
        method: RequestMethod,
        path: &str,
        body: Option<&str>,
    ) -> SendResult {
        (self.send)(OfficeRequest {
            method,
            url: &format!("{}{path}", self.base),
            headers: &self.headers,
            body,
        })
    }
}

fn tag_change(tags: &[Value], change: &Tag) -> Vec<Value> {
    let changed = change
        .tags
        .iter()
        .map(|tag| Value::String(tag.encode_utf16().collect::<Vec<_>>()));
    if change.remove {
        let removed: Vec<_> = changed.collect();
        return tags
            .iter()
            .filter(|tag| !removed.contains(tag))
            .cloned()
            .collect();
    }
    let mut result = Vec::new();
    for tag in tags.iter().cloned().chain(changed) {
        if !result.contains(&tag) {
            result.push(tag);
        }
    }
    result
}

fn move_body(change: &Move) -> Map<String, Wire> {
    let mut body = Map::from_iter([("status".into(), json!(change.status))]);
    insert(&mut body, "reason", change.reason.as_ref());
    insert(&mut body, "ifRev", change.if_rev);
    body
}

pub(in crate::board) fn card_path(id: &str) -> Result<String> {
    if !valid_id(id) {
        return Err(INVALID_ID);
    }
    let mut path = format!("{ISSUES}/");
    encode_component(&mut path, id);
    Ok(path)
}

pub(super) fn insert(
    body: &mut Map<String, Wire>,
    key: &str,
    value: Option<impl serde::Serialize>,
) {
    if let Some(value) = value {
        body.insert(key.into(), json!(value));
    }
}

pub(super) fn insert_nonempty<T: serde::Serialize>(
    body: &mut Map<String, Wire>,
    key: &str,
    values: &[T],
) {
    if !values.is_empty() {
        body.insert(key.into(), json!(values));
    }
}

pub(in crate::board) fn board_data(raw: &str) -> Result<(String, Object)> {
    let Reply {
        success: true,
        data,
    } = serde_json::from_str(raw).map_err(|_| INVALID)?
    else {
        return Err(INVALID);
    };
    let Value::Object(parsed) = js_json::parse(data.get(), 128).map_err(|_| INVALID)? else {
        return Err(INVALID);
    };
    Ok((data.get().to_owned(), parsed))
}

pub(in crate::board) fn exact_card<'a>(data: &'a Object, id: Option<&str>) -> Result<&'a Object> {
    let card = object(data.get("item").ok_or(INVALID)?).ok_or(INVALID)?;
    let actual = field(card, "id")
        .filter(|actual| valid_id(actual))
        .ok_or(INVALID)?;
    if id.is_some_and(|id| id != actual) {
        return Err(INVALID);
    }
    Ok(card)
}

pub(in crate::board) fn revision(data: &Object) -> Result<u64> {
    match data.get("rev") {
        Some(Value::Number(rev))
            if (0.0..=9_007_199_254_740_991.0).contains(rev) && rev.fract() == 0.0 =>
        {
            Ok(*rev as u64)
        }
        _ => Err(INVALID),
    }
}

fn receipt(raw: &str, expected: Option<&str>) -> Result<(String, String)> {
    let (wire, data) = board_data(raw)?;
    let card = exact_card(&data, expected)?;
    let id = field(card, "id").ok_or(INVALID)?;
    let title = field(card, "title").ok_or(INVALID)?;
    let status = field(card, "status").ok_or(INVALID)?;
    Ok((
        wire,
        format!("{id} {title:?} · {status} (rev {})", revision(&data)?),
    ))
}

pub(in crate::board) fn write_error(error: ReadError) -> (&'static str, &'static str) {
    match error.without_message() {
        ReadError::Status(401 | 403) => (
            "refused",
            "The Office refused this Board action for the current identity",
        ),
        ReadError::Status(400) => (
            "invalid_card_fields",
            "The Board rejected the supplied fields. Check the title, status, required reason and references.",
        ),
        ReadError::Status(404) => (
            "board_issue_missing",
            "The Board card or endpoint is unavailable",
        ),
        ReadError::Status(409) => STALE,
        _ => (
            "board_unconfirmed",
            "The Office did not confirm the Board action. Read the Board before retrying.",
        ),
    }
}
