//! Extract only the fields that drive a direct prompt's application effects.
use reverie_contracts::js_json::{self, Value};
use std::fmt::Write;

pub(in super::super) enum Outcome {
    Complete {
        result: Option<String>,
        cost: Option<f64>,
    },
    Failed,
    Plain,
}

#[derive(Default)]
pub(in super::super) struct Effects {
    pub alias: Option<Vec<u16>>,
    pub text: Vec<Vec<u16>>,
    pub usage: Option<Usage>,
    pub result_cost: Option<f64>,
    pub raw_fallback: bool,
}

#[derive(Default)]
pub(in super::super) struct Usage {
    pub input: Option<f64>,
    pub output: Option<f64>,
}

pub(in crate::node) struct Fields<'a>(Vec<(Vec<u16>, &'a str)>);

impl<'a> Fields<'a> {
    pub(in crate::node) fn read(wire: &'a str) -> Option<Self> {
        js_json::raw_members(wire).ok().map(Self)
    }

    pub(in crate::node) fn raw(&self, key: &str) -> Option<&'a str> {
        self.0
            .iter()
            .rev()
            .find_map(|(name, raw)| name.iter().copied().eq(key.encode_utf16()).then_some(*raw))
    }

    pub(in crate::node) fn string(&self, key: &str) -> Option<Vec<u16>> {
        let Value::String(value) = scalar(self.raw(key)?)? else {
            return None;
        };
        Some(value)
    }

    fn number(&self, key: &str) -> Option<f64> {
        let Value::Number(value) = scalar(self.raw(key)?)? else {
            return None;
        };
        Some(value)
    }

    pub(in crate::node) fn is(&self, key: &str, value: &str) -> bool {
        self.string(key)
            .is_some_and(|units| units.into_iter().eq(value.encode_utf16()))
    }

    pub(super) fn is_result(&self) -> bool {
        self.is("type", "result")
    }

    pub(super) fn effects(&self, is_result: bool) -> Effects {
        let alias_key = match self.raw("sessionId") {
            None | Some("null") => "session_id",
            Some(_) => "sessionId",
        };
        let mut effects = Effects {
            alias: self.string(alias_key).filter(|id| !id.is_empty()),
            ..Effects::default()
        };
        if is_result {
            effects.result_cost = self.number("total_cost_usd");
        } else if self.is("type", "assistant")
            && let Some(message) = self.raw("message").and_then(Self::read)
        {
            message.project_assistant(&mut effects);
        }
        effects
    }

    fn project_assistant(&self, effects: &mut Effects) {
        let Some(content) = self.raw("content").filter(|raw| truthy(raw)) else {
            return;
        };
        effects.raw_fallback = if content.starts_with('"') {
            false
        } else if let Ok(blocks) = js_json::raw_items(content) {
            !blocks
                .into_iter()
                .all(|block| append_text_block(block, &mut effects.text))
        } else {
            true
        };
        if !effects.raw_fallback {
            effects.usage = self.usage();
        }
    }

    fn usage(&self) -> Option<Usage> {
        let raw = self.raw("usage").filter(|raw| truthy(raw))?;
        let Some(fields) = Self::read(raw) else {
            return Some(Usage::default());
        };
        Some(Usage {
            input: fields.number("input_tokens"),
            output: fields.number("output_tokens"),
        })
    }

    pub(super) fn outcome(&self) -> Outcome {
        if self.raw("is_error").is_some_and(truthy) {
            return Outcome::Failed;
        }
        Outcome::Complete {
            result: self
                .raw("result")
                .filter(|raw| truthy(raw))
                .map(str::to_owned),
            cost: self.number("total_cost_usd"),
        }
    }
}

/// Preserve visible text accumulated before a malformed item triggers the raw-line fallback.
fn append_text_block(raw: &str, text: &mut Vec<Vec<u16>>) -> bool {
    let Some(block) = Fields::read(raw).filter(|block| block.is("type", "text")) else {
        return raw != "null";
    };
    let Some(value) = block.raw("text").filter(|raw| truthy(raw)) else {
        return true;
    };
    let Some(Value::String(value)) = scalar(value) else {
        return false;
    };
    text.push(value);
    true
}

fn scalar(raw: &str) -> Option<Value> {
    js_json::parse(raw, 0).ok()
}

pub(in crate::node) fn truthy(raw: &str) -> bool {
    raw.starts_with(['[', '{']) || scalar(raw).as_ref().is_some_and(js_json::truthy)
}

/// Keep undecodable code units as JSON escapes for the Rust reader. The
/// original line is still retained and published to existing subscribers.
pub(in crate::node) fn json_text(wire: &[u16]) -> Option<String> {
    let mut text = String::with_capacity(wire.len());
    let mut escaped = false;
    for next in char::decode_utf16(wire.iter().copied()) {
        match next {
            Ok(character) => {
                text.push(character);
                escaped = character == '\\' && !escaped;
            }
            Err(_) if escaped => return None,
            Err(lone) => {
                write!(text, "\\u{:04x}", lone.unpaired_surrogate())
                    .expect("writing to a String is infallible");
            }
        }
    }
    Some(text)
}
