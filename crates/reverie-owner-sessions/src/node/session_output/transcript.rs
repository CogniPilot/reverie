use reverie_core::{chat_message::trim, terminal_composer::strip_ansi_units};

mod projection;
pub(super) use projection::{Effects, Outcome, Usage};
pub(in crate::node) use projection::{Fields, json_text, truthy};

const DEFAULT_LIMIT: f64 = 1000.0;

pub(super) struct PromptTranscript {
    limit: f64,
    entries: Vec<Entry>,
}

struct Entry {
    wire: Vec<u16>,
    result: bool,
}

pub(super) struct PromptLine {
    pub(super) clean: Vec<u16>,
    pub(super) message: bool,
    pub(super) visible: bool,
    pub(super) effects: Effects,
}

impl Default for PromptTranscript {
    fn default() -> Self {
        Self::new(DEFAULT_LIMIT)
    }
}

impl PromptTranscript {
    pub(super) fn new(limit: f64) -> Self {
        Self {
            limit,
            entries: Vec::new(),
        }
    }

    pub(super) fn record(&mut self, raw: &[u16]) -> PromptLine {
        let trimmed = trim(raw);
        let clean = strip_ansi_units(trimmed).into_owned();
        let json = if clean.starts_with(&[u16::from(b'{')]) && clean.ends_with(&[u16::from(b'}')]) {
            json_text(&clean)
        } else {
            None
        };
        let message = json.as_deref().and_then(Fields::read);
        let mut effects = Effects::default();
        if let Some(fields) = &message {
            let result = fields.is_result();
            effects = fields.effects(result);
            self.entries.push(Entry {
                wire: clean.clone(),
                result,
            });
            self.trim();
        }
        PromptLine {
            clean,
            message: message.is_some(),
            visible: !trimmed.is_empty(),
            effects,
        }
    }

    fn trim(&mut self) {
        let len = self.entries.len() as f64;
        if len > self.limit {
            // Match the existing slice(-floor(limit * 0.8)), including a zero start.
            let start = -(self.limit * 0.8).floor();
            let drop = if start < 0.0 { len + start } else { start };
            self.entries.drain(..drop.clamp(0.0, len) as usize);
        }
    }

    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(super) fn messages(&self) -> impl Iterator<Item = &[u16]> {
        self.entries.iter().map(|entry| entry.wire.as_slice())
    }

    pub(super) fn first_result(&self) -> Option<&[u16]> {
        self.entries
            .iter()
            .find(|entry| entry.result)
            .map(|entry| entry.wire.as_slice())
    }

    pub(super) fn outcome(&self, exit_code: i32) -> Outcome {
        if let Some(wire) = self.first_result() {
            return json_text(wire)
                .as_deref()
                .and_then(Fields::read)
                .map_or(Outcome::Failed, |fields| fields.outcome());
        }
        if exit_code != 0 {
            return Outcome::Failed;
        }
        Outcome::Plain
    }

    pub(super) fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{Outcome, PromptTranscript};

    fn units(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    #[test]
    fn retains_original_units_and_uses_the_last_type_member() {
        let mut transcript = PromptTranscript::default();
        let mut raw =
            units("\u{feff}\x1b[32m{\"type\":\"system\",\"type\":\"res\\u0075lt\",\"result\":\"");
        raw.push(0xd800);
        raw.extend(units("\"}\x1b[0m\r"));
        let line = transcript.record(&raw);
        assert!(line.message && line.visible);
        assert!(line.clean.contains(&0xd800));
        assert_eq!(transcript.first_result(), Some(line.clean.as_slice()));
    }

    #[test]
    fn projects_assistant_text_and_counts_with_original_utf16() {
        let mut transcript = PromptTranscript::default();
        let mut raw = units(
            r#"{"type":"assistant","sessionId":null,"session_id":"thread","message":{"content":[{"type":"text","text":""#,
        );
        raw.push(0xd800);
        raw.extend(units(
            r#""},{"type":"tool_use"}],"usage":{"input_tokens":2,"output_tokens":3}}}"#,
        ));
        let line = transcript.record(&raw);
        assert_eq!(line.effects.alias, Some(units("thread")));
        assert_eq!(line.effects.text, [vec![0xd800]]);
        assert_eq!(line.effects.usage.unwrap().output, Some(3.0));
        assert!(!line.effects.raw_fallback);

        let malformed = transcript.record(&units(r#"{"type":"assistant","message":{"content":[{"type":"text","text":"before"},null],"usage":{"output_tokens":3}}}"#));
        assert_eq!(malformed.effects.text, [units("before")]);
        assert!(malformed.effects.raw_fallback);
        assert!(malformed.effects.usage.is_none());
        let no_content = transcript.record(&units(
            r#"{"type":"assistant","message":{"usage":{"output_tokens":3}}}"#,
        ));
        assert!(no_content.effects.usage.is_none());
    }

    #[test]
    fn prefers_the_first_structured_result_and_preserves_exit_fallbacks() {
        let mut transcript = PromptTranscript::default();
        assert!(matches!(transcript.outcome(0), Outcome::Plain));
        assert!(matches!(transcript.outcome(1), Outcome::Failed));
        transcript.record(&units(
            r#"{"type":"result","result":"\ud800","total_cost_usd":0.25}"#,
        ));
        transcript.record(&units(
            r#"{"type":"result","is_error":true,"result":"later"}"#,
        ));
        match transcript.outcome(1) {
            Outcome::Complete { result, cost } => {
                assert_eq!(result.as_deref(), Some(r#""\ud800""#));
                assert_eq!(cost, Some(0.25));
            }
            _ => panic!("first result should determine completion"),
        }
        transcript.clear();
        transcript.record(&units(
            r#"{"type":"result","is_error":[],"result":"failed"}"#,
        ));
        assert!(matches!(transcript.outcome(0), Outcome::Failed));
    }

    #[test]
    fn selects_the_first_retained_result_and_preserves_plain_output() {
        let mut transcript = PromptTranscript::new(3.0);
        let first = units(r#"{"type":"result","result":"first"}"#);
        let second = units(r#"{"type":"result","result":"second"}"#);
        let bad = transcript.record(&units(" {not json} "));
        assert!(bad.visible && !bad.message);
        let blank = transcript.record(&units(" \r"));
        assert!(!blank.visible && !blank.message);
        transcript.record(&first);
        transcript.record(&second);
        transcript.record(&units("{}"));
        assert_eq!(transcript.first_result(), Some(first.as_slice()));
        transcript.record(&units("{}"));
        assert_eq!(transcript.len(), 2);
        assert!(transcript.first_result().is_none());
        transcript.clear();
        assert_eq!(transcript.messages().count(), 0);
    }
}
