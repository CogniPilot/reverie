//! Existing session settings requests and replies, independent of the live effect adapter.
use crate::js_json::{self, Object, Value};

pub const SELECTION: &str = "x-reverie-session-settings";
pub const PROJECT: &str = "project";
pub const MAX_SESSION_NAME_UNITS: u32 = 128;
const PREFIX: &str = "/api/sessions/";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    Name,
    Color,
    AutoClear,
    AutoCompact,
    AutoResume,
    Pin,
    ImageWatcher,
    FlickerFilter,
}

enum Input {
    Flag,
    Threshold,
    Text(usize),
}

type Inputs = &'static [(&'static str, Input)];

pub struct Reply {
    pub status: u16,
    pub body: String,
}

impl Input {
    fn accepts(&self, value: &Value) -> bool {
        match (self, value) {
            (Self::Flag, Value::Bool(_)) => true,
            (Self::Threshold, Value::Number(number)) => {
                (0.0..=1_000_000.0).contains(number) && number.fract() == 0.0
            }
            (Self::Text(limit), Value::String(text)) => text.len() <= *limit,
            _ => false,
        }
    }
}

impl Setting {
    pub const ALL: [Self; 8] = [
        Self::Name,
        Self::Color,
        Self::AutoClear,
        Self::AutoCompact,
        Self::AutoResume,
        Self::Pin,
        Self::ImageWatcher,
        Self::FlickerFilter,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Color => "color",
            Self::AutoClear => "auto-clear",
            Self::AutoCompact => "auto-compact",
            Self::AutoResume => "auto-resume",
            Self::Pin => "pin",
            Self::ImageWatcher => "image-watcher",
            Self::FlickerFilter => "flicker-filter",
        }
    }

    pub fn method(self) -> &'static str {
        match self {
            Self::Name | Self::Color => "PUT",
            _ => "POST",
        }
    }

    pub fn registered_path(self) -> String {
        format!("{PREFIX}:id/{}", self.key())
    }

    pub fn parse(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|setting| setting.key() == key)
    }

    pub fn at(method: &str, path: &str) -> Option<Self> {
        let (id, suffix) = path.strip_prefix(PREFIX)?.split_once('/')?;
        let setting = Self::parse(suffix)?;
        (!id.is_empty() && setting.method() == method).then_some(setting)
    }

    fn inputs(self) -> (Inputs, Inputs) {
        let enabled = &[("enabled", Input::Flag)];
        match self {
            Self::Name => (
                &[("name", Input::Text(MAX_SESSION_NAME_UNITS as usize))],
                &[],
            ),
            Self::Color => (&[("color", Input::Text(30))], &[]),
            Self::AutoClear => (enabled, &[("threshold", Input::Threshold)]),
            Self::AutoCompact => (
                enabled,
                &[
                    ("threshold", Input::Threshold),
                    ("prompt", Input::Text(10000)),
                ],
            ),
            Self::Pin => (&[("pinned", Input::Flag)], &[]),
            Self::AutoResume | Self::ImageWatcher | Self::FlickerFilter => (enabled, &[]),
        }
    }

    /// Decode only the recognized properties. Fastify's parsed body retains the
    /// same last-property and unknown-property behavior as the previous schemas.
    pub fn decode(self, body: &str) -> Option<String> {
        let fields = js_json::raw_members(body).ok()?;
        let (required, optional) = self.inputs();
        let mut request = Object::default();
        request.set("setting", string(self.key()));
        for (index, (key, check)) in required.iter().chain(optional).enumerate() {
            let value = fields
                .iter()
                .rev()
                .find(|(name, _)| name.iter().copied().eq(key.encode_utf16()));
            match value {
                Some((_, raw)) => {
                    let value = js_json::parse(raw, 1)
                        .ok()
                        .filter(|value| check.accepts(value))?;
                    request.set(key, value);
                }
                None if index < required.len() => return None,
                None => {}
            }
        }
        Some(wire(request))
    }

    fn success(self, payload: Object, envelope: bool) -> String {
        let mut response = Object::default();
        let (nest, keys): (Option<&str>, &[&str]) = match self {
            Self::Name => (None, &["name"]),
            Self::Color => (None, &["color"]),
            Self::AutoClear => (Some("autoClear"), &["enabled", "threshold"]),
            Self::AutoCompact => (Some("autoCompact"), &["enabled", "threshold", "prompt"]),
            Self::AutoResume => (Some("autoResume"), &["enabled", "resumeAt"]),
            Self::Pin => (None, &["pinned", "pinnedAt"]),
            Self::ImageWatcher => (None, &["imageWatcherEnabled"]),
            Self::FlickerFilter => (None, &["flickerFilterEnabled"]),
        };
        let mut fields = Object::default();
        for key in keys {
            if let Some(value) = payload.get(key) {
                fields.set(key, value.clone());
            }
        }
        if !envelope && matches!(self, Self::Name | Self::Color) {
            return wire(fields);
        }
        let mut data = Object::default();
        let data = if let Some(key) = nest {
            data.set(key, Value::Object(fields));
            data
        } else {
            fields
        };
        response.set("success", Value::Bool(true));
        response.set("data", Value::Object(data));
        wire(response)
    }

    /// The paired front supplies the public envelope. A direct console can
    /// still pass the legacy JSON value through its shared envelope hook.
    pub fn reply(self, outcome: &str, payload: &str, envelope: bool) -> Option<Reply> {
        let payload = js_json::parse(payload, 4).ok()?;
        let (status, body) = match (outcome, self, payload) {
            ("applied", _, Value::Object(fields)) => (200, self.success(fields, envelope)),
            ("invalid-color", Self::Color, Value::Null) => (
                400,
                error("INVALID_INPUT", "Invalid color".encode_utf16().collect()),
            ),
            ("missing-pin", Self::Pin, Value::String(id)) => {
                let mut message: Vec<_> = "Session ".encode_utf16().collect();
                message.extend(id);
                message.extend(" not found".encode_utf16());
                (404, error("NOT_FOUND", message))
            }
            _ => return None,
        };
        Some(Reply { status, body })
    }
}

fn error(code: &str, message: Vec<u16>) -> String {
    let mut response = Object::default();
    response.set("success", Value::Bool(false));
    response.set("error", Value::String(message));
    response.set("errorCode", string(code));
    wire(response)
}

fn wire(object: Object) -> String {
    let mut output = String::new();
    js_json::stringify(&Value::Object(object), &mut output);
    output
}

fn string(value: &str) -> Value {
    Value::String(value.encode_utf16().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_the_existing_settings_and_preserves_ecmascript_names() {
        assert_eq!(
            Setting::Name
                .decode(r#"{"extra":[{"ignored":1}],"name":"\ud800"}"#)
                .as_deref(),
            Some(r#"{"setting":"name","name":"\ud800"}"#),
        );
        let long_name = format!(r#"{{"name":"{}"}}"#, "😀".repeat(65));
        assert!(Setting::Name.decode(&long_name).is_none());
        assert_eq!(
            Setting::AutoCompact
                .decode(r#"{"enabled":true,"threshold":1000000}"#)
                .as_deref(),
            Some(r#"{"setting":"auto-compact","enabled":true,"threshold":1000000}"#),
        );
        for body in [
            r#"{"enabled":true,"threshold":1000001}"#,
            r#"{"enabled":true,"threshold":0.1}"#,
            r#"{"enabled":"true","threshold":0}"#,
            r#"{"enabled":true,"prompt":null}"#,
        ] {
            assert!(Setting::AutoCompact.decode(body).is_none(), "{body}");
        }
        for setting in Setting::ALL {
            let path = setting.registered_path().replace(":id", "session-1");
            assert!(Setting::at(setting.method(), &path) == Some(setting));
            assert!(Setting::at("GET", &path).is_none());
        }
        assert!(Setting::at("PUT", "/api/sessions//name").is_none());
        assert!(Setting::at("PUT", "/api/sessions/s/settings/name").is_none());
    }

    #[test]
    fn frames_public_success_and_errors_and_drops_private_observations() {
        let reply = Setting::Name
            .reply("applied", r#"{"name":"new","owner":"private"}"#, true)
            .unwrap();
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body, r#"{"success":true,"data":{"name":"new"}}"#);
        let reply = Setting::AutoResume
            .reply("applied", r#"{"enabled":true,"resumeAt":42}"#, true)
            .unwrap();
        assert_eq!(
            reply.body,
            r#"{"success":true,"data":{"autoResume":{"enabled":true,"resumeAt":42}}}"#
        );
        let reply = Setting::Color.reply("invalid-color", "null", true).unwrap();
        assert_eq!(reply.status, 400);
        assert_eq!(
            reply.body,
            r#"{"success":false,"error":"Invalid color","errorCode":"INVALID_INPUT"}"#
        );
        let reply = Setting::Pin
            .reply("missing-pin", r#""saved""#, true)
            .unwrap();
        assert_eq!(reply.status, 404);
        assert!(
            Setting::Name
                .reply("missing-pin", r#""saved""#, true)
                .is_none()
        );
    }
}
