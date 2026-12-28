use crate::office_http::terminal::response_fields;
use reverie_contracts::js_json::{Object, Value};
use reverie_core::terminal_buffer::TerminalBuffer;
use reverie_core::terminal_response::{
    ControlPolicy, ReplayCapture, ReplayInput, ReplayRequest, ReplayText,
};

pub(super) fn compose(
    data: &Object,
    recording: Option<&TerminalBuffer>,
    staged_capture: Option<&TerminalBuffer>,
) -> Option<Object> {
    let Value::Object(query) = data.get("query")? else {
        return None;
    };
    let request = ReplayRequest::new(
        string(query, "full").as_deref(),
        string(query, "lines").as_deref(),
        units(query, "tail"),
        None,
        count(data, "historyLimit")?,
        count(data, "maxUnits")? as usize,
    );
    let mut fields = response_fields(request.compose(ReplayInput {
        recording: recording.map_or(ReplayText::Units(&[]), ReplayText::Blocks),
        capture: capture(data, staged_capture),
        remote: data.get("remote") == Some(&Value::Bool(true)),
        controls: ControlPolicy::for_cli(
            string(data, "alternateScreen").as_deref(),
            data.get("usesMux") == Some(&Value::Bool(true)),
        ),
        collapse_redraws: data.get("collapseRedraws") == Some(&Value::Bool(true)),
    }));
    fields.set("status", data.get("status")?.clone());
    Some(fields)
}

fn capture<'a>(data: &'a Object, staged: Option<&'a TerminalBuffer>) -> Option<ReplayCapture<'a>> {
    let Value::Object(frame) = data.get("capture")? else {
        return None;
    };
    Some(ReplayCapture {
        text: staged
            .map(ReplayText::Blocks)
            .or_else(|| units(frame, "text").map(ReplayText::Units))?,
        size: count(frame, "cols").zip(count(frame, "rows")),
        history_lines: count(frame, "historyLines"),
    })
}

fn units<'a>(object: &'a Object, key: &str) -> Option<&'a [u16]> {
    match object.get(key)? {
        Value::String(text) => Some(text),
        _ => None,
    }
}

fn string(object: &Object, key: &str) -> Option<String> {
    String::from_utf16(units(object, key)?).ok()
}

fn count(object: &Object, key: &str) -> Option<u32> {
    match object.get(key)? {
        Value::Number(value) if (0.0..=f64::from(u32::MAX)).contains(value) => Some(*value as u32),
        _ => None,
    }
}
