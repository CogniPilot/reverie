use super::super::{MAX_INPUT_UNITS, ResizeRequest, ResizeViewport};
use crate::js_json::{self, Object, Value};

const MAX_CLIENT_ID_UNITS: usize = 128;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

pub enum ClientFrame {
    Input(Input),
    Resize(ResizeRequest),
}

pub enum Input {
    Keystrokes(Keystrokes),
    Held { seq: Option<u64> },
    TooLarge { seq: Option<f64> },
}

pub struct Keystrokes {
    pub data: Vec<u16>,
    pub client_id: Option<Vec<u16>>,
    pub seq: Option<u64>,
    pub use_mux: Option<bool>,
}

pub fn parse(message: &str) -> Option<ClientFrame> {
    let Value::Object(mut fields) = js_json::parse(message, 32).ok()? else {
        return None;
    };
    let Value::String(kind) = fields.get("t")? else {
        return None;
    };
    if kind.as_slice() == [u16::from(b'i')] {
        input(&mut fields).map(ClientFrame::Input)
    } else if kind.as_slice() == [u16::from(b'z')] {
        resize(&fields).map(ClientFrame::Resize)
    } else {
        None
    }
}

fn integer(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number)) if number.is_finite() && number.fract() == 0.0 => Some(*number),
        _ => None,
    }
}

fn input(fields: &mut Object) -> Option<Input> {
    let Value::String(data) = fields.remove_named("d")? else {
        return None;
    };
    let raw_seq = fields.get("seq");
    let whole_seq = integer(raw_seq);
    if data.len() > MAX_INPUT_UNITS {
        // The oversize response echoes any integer tag so the client can drop that frame.
        return Some(Input::TooLarge { seq: whole_seq });
    }
    let seq = whole_seq
        .filter(|seq| (0.0..=MAX_SAFE_INTEGER).contains(seq))
        .map(|seq| seq as u64);
    if raw_seq.is_some() && seq.is_none() {
        return Some(Input::Held { seq });
    }
    let client_id = match fields.remove_named("cid") {
        None => None,
        Some(Value::String(client_id)) if client_id.len() <= MAX_CLIENT_ID_UNITS => Some(client_id),
        Some(_) => return Some(Input::Held { seq }),
    };
    let use_mux = match fields.get("useMux") {
        None => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => return Some(Input::Held { seq }),
    };
    Some(Input::Keystrokes(Keystrokes {
        data,
        client_id,
        seq,
        use_mux,
    }))
}

fn resize(fields: &Object) -> Option<ResizeRequest> {
    let size = |key| {
        integer(fields.get(key))
            .filter(|value| (0.0..=f64::from(u32::MAX)).contains(value))
            .map(|value| value as u32)
    };
    let viewport_type = match fields.get("v") {
        Some(Value::String(value)) if value.iter().copied().eq("desktop".encode_utf16()) => {
            ResizeViewport::Desktop
        }
        Some(Value::String(value)) if value.iter().copied().eq("tablet".encode_utf16()) => {
            ResizeViewport::Tablet
        }
        Some(Value::String(value)) if value.iter().copied().eq("mobile".encode_utf16()) => {
            ResizeViewport::Mobile
        }
        _ => ResizeViewport::Unspecified,
    };
    let request = ResizeRequest {
        cols: size("c")?,
        rows: size("r")?,
        viewport_type,
        force: matches!(fields.get("f"), Some(Value::Bool(true))),
    };
    request.dimensions()?;
    Some(request)
}
