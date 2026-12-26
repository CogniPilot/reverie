//! The tab layout request and public reply shared by standalone and paired adapters.
use crate::js_json::{self, Object, Value};

pub const PATH: &str = "/api/tab-layout";
pub const ORDER_PATH: &str = "/api/session-order";
pub const BODY_LIMIT: u32 = 128 * 1024;
pub const SELECTION: &str = "x-reverie-tab-layout";
pub const PROJECT: &str = "project";

/// Validate the outer edit request without interpreting the proposed layout.
/// A stale request can still receive the current layout when its draft is invalid.
pub fn decode_write(body: &str) -> Result<String, &'static str> {
    let fields = js_json::raw_members(body).map_err(|_| "body must be an object")?;
    let mut base = None;
    let mut layout = None;
    for (name, value) in fields {
        if name.iter().copied().eq("baseVersion".encode_utf16()) {
            base = Some(value);
        } else if name.iter().copied().eq("layout".encode_utf16()) {
            layout = Some(value);
        } else {
            return Err("body must contain exactly baseVersion and layout");
        }
    }
    let (Some(base), Some(layout)) = (base, layout) else {
        return Err("body must contain exactly baseVersion and layout");
    };
    let Ok(Value::Number(base_version)) = js_json::parse(base, 1) else {
        return Err(BASE_VERSION_ERROR);
    };
    if !(0.0..=9_007_199_254_740_991.0).contains(&base_version) || base_version.fract() != 0.0 {
        return Err(BASE_VERSION_ERROR);
    }
    let mut base = String::new();
    js_json::number(base_version, &mut base);
    Ok(format!(r#"{{"baseVersion":{base},"layout":{layout}}}"#))
}

const BASE_VERSION_ERROR: &str =
    "baseVersion must be a non-negative safe integer and layout is required";

/// A private console outcome after caller admission and any layout transaction.
#[derive(Clone, Copy)]
pub enum Outcome {
    Layout,
    Conflict,
    Order,
    Invalid,
}

impl Outcome {
    pub fn parse(marker: &str) -> Option<Self> {
        match marker {
            "layout" => Some(Self::Layout),
            "conflict" => Some(Self::Conflict),
            "order" => Some(Self::Order),
            "invalid" => Some(Self::Invalid),
            _ => None,
        }
    }

    /// Frame the console outcome as the existing public HTTP reply.
    pub fn reply(self, payload: &str) -> Option<Reply> {
        let payload = js_json::parse(payload, 128).ok()?;
        let mut response = Object::default();
        let status = match (self, payload) {
            (Self::Layout, layout @ Value::Object(_)) => {
                response.set("success", Value::Bool(true));
                set_layout(&mut response, layout);
                200
            }
            (Self::Conflict, layout @ Value::Object(_)) => {
                error(
                    &mut response,
                    "CONFLICT",
                    "Tab layout version conflict".encode_utf16().collect(),
                );
                set_layout(&mut response, layout);
                409
            }
            (Self::Order, Value::Array(ids))
                if ids.iter().all(|id| matches!(id, Value::String(_))) =>
            {
                response.set("success", Value::Bool(true));
                let mut data = Object::default();
                data.set("order", Value::Array(ids));
                response.set("data", Value::Object(data));
                200
            }
            (Self::Invalid, Value::String(message)) => {
                let message = if message.is_empty() {
                    "Invalid input provided".encode_utf16().collect()
                } else {
                    message
                };
                error(&mut response, "INVALID_INPUT", message);
                400
            }
            _ => return None,
        };
        let mut body = String::new();
        js_json::stringify(&Value::Object(response), &mut body);
        Some(Reply { status, body })
    }
}

pub struct Reply {
    pub status: u16,
    pub body: String,
}

fn error(response: &mut Object, code: &str, message: Vec<u16>) {
    response.set("success", Value::Bool(false));
    response.set("error", Value::String(message));
    response.set("errorCode", Value::String(code.encode_utf16().collect()));
}

fn set_layout(response: &mut Object, layout: Value) {
    let mut data = Object::default();
    data.set("layout", layout);
    response.set("data", Value::Object(data));
}

/// Retain the stable legacy order contract, including its JavaScript string
/// length and the ability to ignore unrecognized top-level fields.
pub fn decode_order(body: &str) -> Result<String, &'static str> {
    const INVALID: &str = "Invalid session order";
    let fields = js_json::raw_members(body).map_err(|_| INVALID)?;
    let order = fields
        .into_iter()
        .rev()
        .find(|(name, _)| name.iter().copied().eq("order".encode_utf16()))
        .map(|(_, order)| order)
        .ok_or(INVALID)?;
    let Value::Array(ids) = js_json::parse(order, 4).map_err(|_| INVALID)? else {
        return Err(INVALID);
    };
    if ids.len() > 500
        || ids
            .iter()
            .any(|id| !matches!(id, Value::String(units) if units.len() <= 100))
    {
        return Err(INVALID);
    }
    let mut result = String::new();
    js_json::stringify(&Value::Array(ids), &mut result);
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_only_the_outer_write_envelope_and_keeps_the_json_draft() {
        let payload = r#"{"layout":{"draft":"\ud800","unknown":[{}]},"baseVersion":2}"#;
        assert_eq!(
            decode_write(payload).unwrap(),
            r#"{"baseVersion":2,"layout":{"draft":"\ud800","unknown":[{}]}}"#
        );
        assert!(decode_write(r#"{"layout":null,"baseVersion":9007199254740992}"#).is_err());
        assert!(decode_write(r#"{"layout":null,"baseVersion":0,"owner":"different"}"#).is_err());
    }

    #[test]
    fn legacy_order_ignores_extra_fields_and_enforces_javascript_string_limits() {
        let request = r#"{"order":["\ud800","a","a"],"ignored":{"field":true}}"#;
        let decoded = decode_order(request).unwrap();
        assert_eq!(decoded, r#"["\ud800","a","a"]"#);
        let too_long = format!(r#"{{"order":["{}"]}}"#, "🪶".repeat(51));
        assert!(decode_order(&too_long).is_err());
        let projected = Outcome::Order.reply(&decoded).unwrap();
        assert_eq!(projected.status, 200);
        assert_eq!(
            projected.body,
            r#"{"success":true,"data":{"order":["\ud800","a","a"]}}"#
        );
    }

    #[test]
    fn projects_conflicts_and_preserves_error_code_units() {
        let conflict = Outcome::Conflict.reply(r#"{"version":3}"#).unwrap();
        assert_eq!(conflict.status, 409);
        assert_eq!(
            conflict.body,
            r#"{"success":false,"error":"Tab layout version conflict","errorCode":"CONFLICT","data":{"layout":{"version":3}}}"#
        );
        let invalid = Outcome::Invalid.reply(r#""unknown \ud800""#).unwrap();
        assert_eq!(
            invalid.body,
            r#"{"success":false,"error":"unknown \ud800","errorCode":"INVALID_INPUT"}"#
        );
        assert!(Outcome::Layout.reply("null").is_none());
    }
}
