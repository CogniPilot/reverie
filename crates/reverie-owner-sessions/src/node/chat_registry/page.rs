//! Select chat pages over the same live room that serves writes and delivery.
use super::super::chat_window::{OfficeChatCursor, OfficeChatMessage, OfficeChatSender};
use napi::bindgen_prelude::{Env, JsValue, Object, Unknown};
use napi::{Error, Result};
use napi_derive::napi;
use reverie_core::chat_window::{Cursor, ReadPlan, read_plan, recent_indices, unread_page};

#[napi(object)]
pub struct OfficeChatHistoryRequest {
    pub unread: bool,
    pub exact_session: bool,
    pub since_provided: bool,
    pub since: Option<f64>,
    pub limit: Option<f64>,
    pub reader: Option<String>,
    pub seen: Option<OfficeChatCursor>,
    pub history_after: Option<f64>,
}

pub(super) fn read<'env>(
    env: &'env Env,
    room: &Object<'env>,
    request: OfficeChatHistoryRequest,
) -> Result<Object<'env>> {
    let mut output = Object::new(env)?;
    let plan = read_plan(
        request.unread,
        request.exact_session,
        request.since_provided,
        request.limit,
    );
    match plan {
        ReadPlan::ExactSessionRequired => output.set("kind", "exact-session-required")?,
        ReadPlan::InvalidUnreadLimit => output.set("kind", "invalid-unread-limit")?,
        ReadPlan::Recent { limit } => {
            let lower = request.history_after.map_or(request.since, |cutoff| {
                Some(request.since.unwrap_or(-1.).max(cutoff))
            });
            let message_page = select(&rows(room)?, lower, Some(limit))?;
            page_response(&mut output, message_page, false)?;
        }
        ReadPlan::Unread { limit } => {
            let (message_page, more) = unread(&rows(room)?, &request, limit)?;
            page_response(&mut output, message_page, more)?;
        }
    }
    Ok(output)
}

fn page_response(output: &mut Object<'_>, messages: Vec<Object<'_>>, more: bool) -> Result<()> {
    output.set("kind", "page")?;
    output.set("messages", messages)?;
    output.set("more", more)
}

fn rows<'env>(room: &Object<'env>) -> Result<Vec<Object<'env>>> {
    required(room.get::<Vec<Object<'env>>>("messages")?)
}

fn select<'env>(
    messages: &[Object<'env>],
    since: Option<f64>,
    limit: Option<f64>,
) -> Result<Vec<Object<'env>>> {
    let times = messages
        .iter()
        .map(|row| required(row.get::<f64>("at")?))
        .collect::<Result<Vec<_>>>()?;
    Ok(recent_indices(&times, since, limit)
        .into_iter()
        .map(|index| messages[index])
        .collect())
}

fn unread<'env>(
    messages: &[Object<'env>],
    request: &OfficeChatHistoryRequest,
    limit: usize,
) -> Result<(Vec<Object<'env>>, bool)> {
    let reader = request
        .reader
        .as_deref()
        .ok_or_else(|| Error::from_reason("Exact chat read has no reader"))?;
    let cursor = request.seen.as_ref().map(|cursor| Cursor {
        id: &cursor.message_id,
        at: cursor.at,
    });
    let floor = request.seen.as_ref().map(|seen| seen.at - 1.);
    let page_window = select(messages, floor, Some(messages.len() as f64))?;
    let observed = page_window
        .iter()
        .map(observe)
        .collect::<Result<Vec<_>>>()?;
    let rows = observed
        .iter()
        .map(OfficeChatMessage::row)
        .collect::<Vec<_>>();
    let page = unread_page(&rows, reader, cursor, limit);
    let selected = page
        .indices
        .into_iter()
        .map(|index| page_window[index])
        .collect();
    Ok((selected, page.more))
}

fn observe(message: &Object<'_>) -> Result<OfficeChatMessage> {
    let sender = required(message.get::<Object<'_>>("from")?)?;
    let kind = required(sender.get::<String>("kind")?)?;
    let id = match kind.as_str() {
        "agent" => sender.get::<Option<String>>("sessionId")?.flatten(),
        "human" | "user" => sender.get::<Option<String>>("humanId")?.flatten(),
        _ => None,
    };
    let deleted = message
        .get::<Unknown<'_>>("deleted")?
        .map_or(Ok(false), |deleted| deleted.coerce_to_bool())?;
    Ok(OfficeChatMessage {
        id: required(message.get::<String>("id")?)?,
        at: required(message.get::<f64>("at")?)?,
        from: OfficeChatSender { kind, id },
        deleted,
    })
}

fn required<T>(value: Option<T>) -> Result<T> {
    value.ok_or_else(|| Error::from_reason("Live message projection is incomplete"))
}
