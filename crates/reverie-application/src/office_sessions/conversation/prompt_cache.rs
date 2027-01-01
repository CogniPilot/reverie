//! The last statusline report retains its original compaction timestamp.
use reverie_contracts::js_json::{self, Object, Value};

#[derive(Clone, Default)]
pub(super) struct PromptCache(Option<Value>);

#[derive(Debug, PartialEq, Eq)]
pub enum PromptCacheError {
    InvalidJson,
    ExpectedReport,
}

impl PromptCacheError {
    pub fn message(&self) -> &'static str {
        match self {
            Self::InvalidJson => "Invalid prompt-cache JSON",
            Self::ExpectedReport => "Expected a prompt-cache report",
        }
    }
}

impl PromptCache {
    pub(super) fn clear(&mut self) {
        self.0 = None;
    }

    pub(super) fn observe_conversation(&mut self, changed: bool) {
        if changed {
            self.clear();
        }
    }

    pub(super) fn restore(&mut self, json: &str) -> Result<(), PromptCacheError> {
        let restored = decode(json)?;
        self.0 = (restored != Value::Null).then_some(restored);
        Ok(())
    }

    pub(super) fn json(&self) -> Option<String> {
        self.0.as_ref().map(|report| {
            let mut output = String::new();
            js_json::stringify(report, &mut output);
            output
        })
    }

    pub(super) fn report_json(&mut self, json: &str, now: f64) -> Result<bool, PromptCacheError> {
        let Value::Object(report) = decode(json)? else {
            return Err(PromptCacheError::ExpectedReport);
        };
        Ok(self.report(report, now))
    }

    fn report(&mut self, mut next: Object, now: f64) -> bool {
        if next.get("warm").is_some_and(js_json::truthy)
            && known(&next, "recacheTokensIfCold").is_none()
            && let Some(Value::Object(previous)) = self.0.as_ref()
        {
            let compacted_at = if known(previous, "recacheTokensIfCold").is_some() {
                Some(Value::Number(now))
            } else {
                known(previous, "compactedAt").cloned()
            };
            if let Some(stamp) = compacted_at {
                next.set("compactedAt", stamp);
            }
        }
        let next = Some(Value::Object(next));
        let changed = next != self.0;
        self.0 = next;
        changed
    }
}

fn decode(json: &str) -> Result<Value, PromptCacheError> {
    js_json::parse_unique(json, 128).map_err(|_| PromptCacheError::InvalidJson)
}

fn known<'a>(report: &'a Object, key: &str) -> Option<&'a Value> {
    report.get(key).filter(|value| **value != Value::Null)
}
