//! A managed callback carries the existing worker credential and launch generation.
use super::{OfficeRequest, Origin, ReadError, RequestMethod, connection};
pub use reverie_contracts::office_hook::{
    CHAT_WAKE_WINDOW_SECONDS, COMPACT_FINISHED, MAX_CALLBACK_BYTES as BOXED_CALLBACK_BYTES,
};
use reverie_contracts::{
    chat_hook::TURN_SUMMARY_MAX_UNITS,
    js_json::{self, Object, Value as JsValue},
    office_hook::{
        CHAT_SUMMARY_PATH, CHAT_WAKE, CallbackEvent, ChatContextEvent, GENERATION_HEADER,
        Generation, PATH, SessionStartContext,
    },
    status_telemetry,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Reply {
    success: bool,
    data: Option<Value>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum ChatWake {
    Wake,
    Wait,
    Covered,
    Closed,
}

/// Check only the worker's own provider generation. The response carries a
/// wake verdict and leaves message bodies and acknowledgement to chat read.
pub fn chat_wake(
    origin: Origin<'_>,
    generation: &str,
    request: impl FnOnce(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> Result<ChatWake, ReadError> {
    let response = post_hook(origin, generation, CHAT_WAKE, None, request)?;
    decode_chat_wake(&response)
}

fn post_hook(
    origin: Origin<'_>,
    generation: &str,
    event: &str,
    data: Option<Object>,
    request: impl FnOnce(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> Result<String, ReadError> {
    post_worker_callback(
        origin,
        Some(generation),
        PATH,
        |session| Some(hook_body(event, session, data)),
        request,
    )
}

fn post_worker_callback(
    origin: Origin<'_>,
    generation: Option<&str>,
    path: &str,
    body: impl FnOnce(&str) -> Option<String>,
    request: impl FnOnce(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> Result<String, ReadError> {
    if !matches!(origin, Origin::Worker { .. }) {
        return Err(ReadError::Unavailable);
    }
    let generation = generation
        .map(|value| Generation::parse(value.to_owned()).ok_or(ReadError::Unavailable))
        .transpose()?;
    let (base, mut authority) = connection(false, origin).map_err(|_| ReadError::Unavailable)?;
    let session = authority.session.ok_or(ReadError::Unavailable)?;
    let body = body(&session)
        .filter(|body| body.len() <= BOXED_CALLBACK_BYTES)
        .ok_or(ReadError::Unavailable)?;
    if let Some(generation) = generation {
        authority
            .headers
            .push((GENERATION_HEADER, generation.as_str().to_owned()));
    }
    request(OfficeRequest {
        method: RequestMethod::Post,
        url: &format!("{base}{path}"),
        headers: &authority.headers,
        body: Some(&body),
    })
}

fn hook_body(event: &str, session: &str, data: Option<Object>) -> String {
    let mut envelope = Object::default();
    envelope.set("event", JsValue::String(event.encode_utf16().collect()));
    envelope.set(
        "sessionId",
        JsValue::String(session.encode_utf16().collect()),
    );
    if let Some(data) = data {
        envelope.set("data", JsValue::Object(data));
    }
    let mut body = String::new();
    js_json::stringify(&JsValue::Object(envelope), &mut body);
    body
}

fn hook_data(data: &[u8]) -> Result<Object, ReadError> {
    let text = callback_text(data)?;
    let Ok(JsValue::Object(data)) = js_json::parse(text, 128) else {
        return Err(ReadError::Unavailable);
    };
    Ok(data)
}

fn callback_text(data: &[u8]) -> Result<&str, ReadError> {
    if data.len() > BOXED_CALLBACK_BYTES {
        return Err(ReadError::Unavailable);
    }
    std::str::from_utf8(data).map_err(|_| ReadError::Unavailable)
}

/// Send only statusline telemetry, then return the Office's bounded footer.
pub fn status_callback(
    origin: Origin<'_>,
    generation: Option<&str>,
    input: &[u8],
    request: impl FnOnce(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> Result<Option<String>, ReadError> {
    let input = callback_text(input)?;
    let response = post_worker_callback(
        origin,
        generation,
        status_telemetry::PATH,
        |session| status_telemetry::worker_request(session, input),
        request,
    )?;
    decode_status_reply(&response)
}

fn decode_status_reply(response: &str) -> Result<Option<String>, ReadError> {
    let text = callback_text(response.as_bytes())?;
    let Ok(JsValue::Object(reply)) = js_json::parse(text, 128) else {
        return Err(ReadError::Unavailable);
    };
    if !matches!(reply.get("success"), Some(JsValue::Bool(true))) {
        return Err(ReadError::Unavailable);
    }
    let Some(JsValue::String(footer)) = reply.get("data") else {
        return Ok(None);
    };
    if footer.len() > 4096
        || footer
            .iter()
            .any(|&unit| unit < 32 && unit != u16::from(b'\t'))
    {
        return Err(ReadError::Unavailable);
    }
    Ok(Some(String::from_utf16_lossy(footer)))
}

/// Report the selected worker's own provider event once. Only compaction can
/// return a context payload to the harness.
pub fn provider_callback(
    origin: Origin<'_>,
    generation: &str,
    event: &str,
    input: &[u8],
    request: impl FnOnce(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> Result<(), ReadError> {
    if CallbackEvent::parse(event).is_none_or(|event| event == CallbackEvent::CompactFinished) {
        return Err(ReadError::Unavailable);
    }
    let response = post_hook(origin, generation, event, Some(hook_data(input)?), request)?;
    if !callback_reply(&response)?.success {
        return Err(ReadError::Unavailable);
    }
    Ok(())
}

fn callback_reply(response: &str) -> Result<Reply, ReadError> {
    if response.len() > BOXED_CALLBACK_BYTES {
        return Err(ReadError::Unavailable);
    }
    serde_json::from_str(response).map_err(|_| ReadError::Unavailable)
}

fn decode_chat_wake(response: &str) -> Result<ChatWake, ReadError> {
    let reply = callback_reply(response)?;
    let result = reply
        .data
        .filter(|_| reply.success)
        .ok_or(ReadError::Unavailable)?;
    serde_json::from_value(result).map_err(|_| ReadError::Unavailable)
}

pub fn chat_context(
    origin: Origin<'_>,
    event: ChatContextEvent,
    request: impl FnOnce(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> Result<Option<String>, ReadError> {
    if !matches!(origin, Origin::Worker { .. }) {
        return Err(ReadError::Unavailable);
    }
    let (base, authority) = connection(false, origin).map_err(|_| ReadError::Unavailable)?;
    let response = request(OfficeRequest {
        method: RequestMethod::Get,
        url: &format!("{base}{CHAT_SUMMARY_PATH}"),
        headers: &authority.headers,
        body: None,
    })?;
    decode_chat_context(&response, event)
}

fn decode_chat_context(
    response: &str,
    event: ChatContextEvent,
) -> Result<Option<String>, ReadError> {
    if response.len() > BOXED_CALLBACK_BYTES {
        return Err(ReadError::Unavailable);
    }
    let reply: Reply = serde_json::from_str(response).map_err(|_| ReadError::Unavailable)?;
    let data = reply
        .data
        .filter(|_| reply.success)
        .ok_or(ReadError::Unavailable)?;
    let text = data
        .get("text")
        .and_then(Value::as_str)
        .filter(|text| {
            text.encode_utf16().count() <= TURN_SUMMARY_MAX_UNITS
                && text
                    .chars()
                    .all(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        })
        .ok_or(ReadError::Unavailable)?;
    let pending = data.get("total").and_then(Value::as_u64).unwrap_or(0) > 0;
    let has_fragments = ["briefings", "notices"].into_iter().any(|key| {
        data.get(key)
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty())
    });
    Ok(
        ((pending || has_fragments) && !text.trim().is_empty()).then(|| {
            json!({ "hookSpecificOutput": { "hookEventName": event, "additionalContext": text } })
                .to_string()
        }),
    )
}

pub fn compaction_callback(
    origin: Origin<'_>,
    generation: String,
    data: &[u8],
    request: impl FnOnce(OfficeRequest<'_>) -> Result<String, ReadError>,
) -> Result<Option<String>, ReadError> {
    let response = post_hook(
        origin,
        &generation,
        COMPACT_FINISHED,
        Some(hook_data(data)?),
        request,
    )?;
    decode_reply(&response)
}

fn decode_reply(response: &str) -> Result<Option<String>, ReadError> {
    let reply = callback_reply(response)?;
    if !reply.success {
        return Err(ReadError::Unavailable);
    }
    // The paired listener acknowledges this report for its supervisor.
    let Some(Value::String(raw)) = reply.data else {
        return Ok(None);
    };
    let hook: SessionStartContext =
        serde_json::from_str(&raw).map_err(|_| ReadError::Unavailable)?;
    if !hook.valid() {
        return Err(ReadError::Unavailable);
    }
    serde_json::to_string(&hook)
        .map(Some)
        .map_err(|_| ReadError::Unavailable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_wake_only_accepts_the_fixed_success_verdicts() {
        for (label, verdict) in [
            ("wake", ChatWake::Wake),
            ("wait", ChatWake::Wait),
            ("covered", ChatWake::Covered),
            ("closed", ChatWake::Closed),
        ] {
            let response = json!({"success":true,"data":label}).to_string();
            assert!(matches!(decode_chat_wake(&response), Ok(result) if result == verdict));
        }
        for response in [
            r#"{"success":false,"data":"wake"}"#,
            r#"{"success":true,"data":{"text":"terminal input"}}"#,
            r#"{"success":true,"data":"arbitrary prompt"}"#,
        ] {
            assert!(decode_chat_wake(response).is_err());
        }
    }

    #[test]
    fn chat_hook_returns_only_bounded_context_without_a_terminal_effect() {
        let event = ChatContextEvent::UserPromptSubmit;
        let body = |text: &str| json!({"success":true,"data":{"text":text,"total":1}}).to_string();
        assert!(matches!(decode_chat_context(&body(""), event), Ok(None)));
        let clock_only = json!({"success":true,"data":{"text":"Display timezone: UTC.","total":0}});
        assert!(matches!(
            decode_chat_context(&clock_only.to_string(), event),
            Ok(None)
        ));
        for text in ["bad\u{1b}[K", &"🌟".repeat(TURN_SUMMARY_MAX_UNITS / 2 + 1)] {
            assert!(decode_chat_context(&body(text), event).is_err());
        }
        let valid = decode_chat_context(&body("New message\nRead the room when ready."), event)
            .ok()
            .flatten()
            .expect("hook context");
        assert_eq!(
            serde_json::from_str::<Value>(&valid).unwrap(),
            json!({"hookSpecificOutput":{"hookEventName":"UserPromptSubmit",
                "additionalContext":"New message\nRead the room when ready."}})
        );
    }

    #[test]
    fn only_bounded_session_start_context_comes_from_the_callback_reply() {
        let data = |value: Value| json!({"success":true,"data":value}).to_string();
        assert!(matches!(decode_reply(&data(Value::Null)), Ok(None)));
        assert!(matches!(decode_reply(&data(json!({}))), Ok(None)));
        for body in [
            r#"{"success":false}"#.into(),
            data(json!("raw terminal input")),
            data(json!(
                r#"{"hookSpecificOutput":{"hookEventName":"Stop","additionalContext":"wrong"}}"#
            )),
            data(json!(
                serde_json::to_string(&SessionStartContext::new("x".repeat(1801))).unwrap()
            )),
        ] {
            assert!(decode_reply(&body).is_err());
        }
        let expected =
            serde_json::to_string(&SessionStartContext::new("Read the rules.".into())).unwrap();
        assert!(
            matches!(decode_reply(&data(json!(expected))), Ok(Some(context)) if context == expected)
        );
    }
}
