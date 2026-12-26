//! Human and employee chat commands share the Office write endpoints.
use super::{discovery, wire};
use crate::{
    OfficeRequest, Origin, ReadError, RequestMethod, chat_failure, connection, encode_component,
    report, request_origin,
};
use clap::Args;
use reverie_contracts::js_json::{self, Value};
use serde::Serialize;
use std::process::ExitCode;

#[derive(Args, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Say {
    /// Channel name or ID.
    #[serde(skip)]
    room: String,
    /// Message to send.
    text: String,
    /// Reply to an exact message ID in this channel.
    #[arg(long, value_name = "MESSAGE_ID")]
    reply_to: Option<String>,
    /// Another exact message answered by this employee reply. Repeat as needed.
    #[arg(long, requires = "reply_to", value_name = "MESSAGE_ID")]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    also_answers: Vec<String>,
    /// Require the employee's last read to still be current.
    #[arg(long, conflicts_with = "if_no_newer_than")]
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    if_latest: bool,
    /// Refuse if anything actionable arrived after this exact message.
    #[arg(long, value_name = "MESSAGE_ID")]
    #[serde(skip_serializing_if = "Option::is_none")]
    if_no_newer_than: Option<String>,
}

pub(crate) fn say(
    options: Say,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    request: impl FnMut(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> ExitCode {
    if human
        && (options.if_latest
            || options.if_no_newer_than.is_some()
            || !options.also_answers.is_empty())
    {
        return chat_failure(
            json,
            "employee_required",
            "Guarded posts and additional reply targets require a laptop identity",
            2,
        );
    }
    let Ok(body) = serde_json::to_string(&options) else {
        return chat_failure(json, "invalid_request", "Invalid chat message", 2);
    };
    write(
        Write {
            selector: &options.room,
            body: &body,
            action: Action::Say,
        },
        json,
        human,
        origin,
        request,
    )
}

pub(crate) fn clear_history(
    room: &str,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    request: impl FnMut(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> ExitCode {
    write(
        Write {
            selector: room,
            body: "{}",
            action: Action::Clear,
        },
        json,
        human,
        origin,
        request,
    )
}

pub(crate) fn open_direct(
    session: &str,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    request: impl FnMut(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> ExitCode {
    let session = session.trim();
    let body = serde_json::json!({"sessionId":session}).to_string();
    write(
        Write {
            selector: session,
            body: &body,
            action: Action::Open,
        },
        json,
        human,
        origin,
        request,
    )
}

enum Action {
    Say,
    Clear,
    Open,
}

impl Action {
    fn room_suffix(&self) -> Option<&'static str> {
        match self {
            Self::Say => Some("/messages"),
            Self::Clear => Some("/clear-history"),
            Self::Open => None,
        }
    }

    fn receipt(&self, raw: &str, room: &str) -> crate::Result<(String, String)> {
        match self {
            Self::Say => post_receipt(raw, room),
            Self::Clear => clear_receipt(raw, room),
            Self::Open => open_receipt(raw, room),
        }
    }

    fn refused(&self) -> &'static str {
        match self {
            Self::Say => "post_refused",
            Self::Clear => "clear_refused",
            Self::Open => "open_refused",
        }
    }

    fn unconfirmed(&self) -> (&'static str, &'static str) {
        match self {
            Self::Say => ("post_unconfirmed", "Check the channel before sending again"),
            Self::Clear => (
                "clear_unconfirmed",
                "Read the direct message before clearing again",
            ),
            Self::Open => (
                "open_unconfirmed",
                "Check the channel directory before trying again",
            ),
        }
    }
}

struct Write<'a> {
    selector: &'a str,
    body: &'a str,
    action: Action,
}

fn write(
    command: Write<'_>,
    json: bool,
    human: bool,
    origin: Origin<'_>,
    mut request: impl FnMut(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> ExitCode {
    if !human && !matches!(command.action, Action::Say) {
        return chat_failure(json, crate::HUMAN.0, crate::HUMAN.1, 2);
    }
    let (base, mut credentials) = match connection(human, origin) {
        Ok(connection) => connection,
        Err((code, message)) => return chat_failure(json, code, message, 2),
    };
    if human {
        let Ok(origin) = request_origin(&base) else {
            return chat_failure(json, "invalid_server", "Invalid Office server address", 2);
        };
        credentials.headers.push(("Origin", origin));
    }
    let (url, target) = match command.action.room_suffix() {
        Some(suffix) => {
            let room = match resolve_room(
                &base,
                &credentials.headers,
                command.selector,
                human,
                &mut request,
            ) {
                Ok(room) => room,
                Err(reason) => return chat_failure(json, "channel_unavailable", &reason, 4),
            };
            let api = if human {
                "/api/chatrooms/"
            } else {
                "/api/v1/chatrooms/"
            };
            let mut url = format!("{base}{api}");
            encode_component(&mut url, &room.id);
            url.push_str(suffix);
            (url, room.id)
        }
        None => (
            format!("{base}/api/chatrooms/dms"),
            command.selector.to_owned(),
        ),
    };
    let result = request(OfficeRequest {
        method: RequestMethod::Post,
        url: &url,
        headers: &credentials.headers,
        body: Some(command.body),
    });
    match result {
        Ok(raw) => report(command.action.receipt(&raw, &target), json, false),
        Err(
            ReadError::Unavailable | ReadError::Status(500..=599) | ReadError::Api(500..=599, _),
        ) => {
            let (code, message) = command.action.unconfirmed();
            chat_failure(json, code, message, 4)
        }
        Err(ReadError::Api(_, reason)) => chat_failure(json, command.action.refused(), &reason, 4),
        Err(ReadError::Status(_)) => chat_failure(
            json,
            command.action.refused(),
            "Office refused the chat change",
            4,
        ),
    }
}

fn resolve_room(
    base: &str,
    headers: &[(&'static str, String)],
    selector: &str,
    human: bool,
    request: &mut impl FnMut(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> Result<discovery::Room, String> {
    let path = if human {
        "/api/office/rooms"
    } else {
        "/api/v1/chatrooms?member=self"
    };
    let raw = request(OfficeRequest {
        method: RequestMethod::Get,
        url: &format!("{base}{path}"),
        headers,
        body: None,
    })
    .map_err(|_| "Office channel directory is unavailable".to_owned())?;
    discovery::resolve(&wire::successful_data(200, &raw)?, Some(selector))
}

fn post_receipt(raw: &str, room: &str) -> crate::Result<(String, String)> {
    let data = wire::successful_data(200, raw).map_err(|_| crate::INVALID)?;
    let message = wire::object(data.get("message")).ok_or(crate::INVALID)?;
    let id = wire::text(message, "id")
        .filter(|id| super::segment_allowed(id))
        .ok_or(crate::INVALID)?;
    if wire::text(message, "roomId").as_deref() != Some(room) {
        return Err(crate::INVALID);
    }
    let mut summary = format!("Posted {id:?}");
    if let Some(warnings) = wire::array(data.get("warnings")) {
        use std::fmt::Write as _;
        for warning in warnings
            .iter()
            .take(8)
            .filter_map(|entry| wire::object(Some(entry)))
        {
            if let Some(text) = wire::text(warning, "text") {
                let printable: String = text
                    .chars()
                    .take(1000)
                    .filter(|ch| !ch.is_control())
                    .collect();
                let _ = write!(summary, "\n{printable}");
            }
        }
    }
    let mut raw = String::new();
    js_json::stringify(&Value::Object(data), &mut raw);
    Ok((raw, summary))
}

fn clear_receipt(raw: &str, room: &str) -> crate::Result<(String, String)> {
    let data = wire::successful_data(200, raw).map_err(|_| crate::INVALID)?;
    if wire::text(&data, "id").as_deref() != Some(room)
        || !matches!(data.get("historyAfter"), Some(Value::Number(_)))
    {
        return Err(crate::INVALID);
    }
    let mut raw = String::new();
    js_json::stringify(&Value::Object(data), &mut raw);
    Ok((raw, "Cleared your direct-message view".to_owned()))
}

fn open_receipt(raw: &str, session: &str) -> crate::Result<(String, String)> {
    let data = wire::successful_data(200, raw).map_err(|_| crate::INVALID)?;
    let id = wire::text(&data, "id")
        .filter(|id| super::segment_allowed(id))
        .ok_or(crate::INVALID)?;
    let Some([a, b]) = wire::array(data.get("dm")) else {
        return Err(crate::INVALID);
    };
    let same = |value, target: &str| {
        wire::units(Some(value))
            .is_some_and(|units| units.iter().copied().eq(target.encode_utf16()))
    };
    if !(same(a, "user") && same(b, session) || same(b, "user") && same(a, session)) {
        return Err(crate::INVALID);
    }
    let mut raw = String::new();
    js_json::stringify(&Value::Object(data), &mut raw);
    Ok((raw, format!("Opened direct conversation {id}")))
}

#[cfg(test)]
mod tests {
    use super::open_receipt;

    #[test]
    fn direct_receipt_confirms_the_exact_pair_from_either_listener() {
        for pair in [r#"["user","peer"]"#, r#"["peer","user"]"#] {
            let response = format!(r#"{{"success":true,"data":{{"id":"room","dm":{pair}}}}}"#);
            assert_eq!(
                open_receipt(&response, "peer").unwrap().1,
                "Opened direct conversation room"
            );
            assert!(open_receipt(&response, "other").is_err());
        }
        assert!(
            open_receipt(
                r#"{"success":true,"data":{"id":"room","dm":["user","peer","other"]}}"#,
                "peer"
            )
            .is_err()
        );
    }
}
