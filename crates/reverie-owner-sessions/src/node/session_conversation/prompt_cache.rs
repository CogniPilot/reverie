//! The last statusline report about the current conversation's cached prefix.
use super::OfficeSessionConversation;
use napi::{Error, Result};
use napi_derive::napi;
use reverie_contracts::js_json::{self, Object, Value};

#[derive(Clone, Default)]
pub(super) struct PromptCache(Option<Value>);

impl PromptCache {
    pub(super) fn clear(&mut self) {
        self.0 = None;
    }

    pub(super) fn observe_conversation(&mut self, changed: bool) {
        if changed {
            self.clear();
        }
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

#[napi]
impl OfficeSessionConversation {
    /// Restore the previous wire report and its original compaction timestamp.
    #[napi]
    pub fn restore_prompt_cache(&mut self, json: String) -> Result<()> {
        let restored = decode(&json)?;
        self.prompt_cache.0 = (restored != Value::Null).then_some(restored);
        Ok(())
    }

    #[napi]
    pub fn prompt_cache_json(&self) -> Option<String> {
        self.prompt_cache.0.as_ref().map(|report| {
            let mut output = String::new();
            js_json::stringify(report, &mut output);
            output
        })
    }

    #[napi]
    pub fn report_prompt_cache(&mut self, json: String, now: f64) -> Result<bool> {
        let Value::Object(report) = decode(&json)? else {
            return Err(Error::from_reason("Expected a prompt-cache report"));
        };
        Ok(self.prompt_cache.report(report, now))
    }
}

fn decode(json: &str) -> Result<Value> {
    js_json::parse_unique(json, 128).map_err(|_| Error::from_reason("Invalid prompt-cache JSON"))
}

fn known<'a>(report: &'a Object, key: &str) -> Option<&'a Value> {
    report.get(key).filter(|value| **value != Value::Null)
}
