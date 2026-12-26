//! Decode Claude's structured task blocks using the prompt transcript's JSON semantics.
use super::{OfficeBackgroundTask, OfficeBackgroundTasks};
use crate::node::session_output::{Fields, json_text, truthy};
use napi::bindgen_prelude::Utf16String;
use napi_derive::napi;
use reverie_contracts::js_json::{self, Value};
use reverie_core::background_tasks::{Finished, Task};

#[napi(object, object_from_js = false)]
#[derive(Default)]
pub struct OfficeTaskTransitions {
    pub tasks: Vec<OfficeBackgroundTask>,
    pub malformed: bool,
}

#[napi]
impl OfficeBackgroundTasks {
    #[napi]
    pub fn observe_message(&mut self, wire: Utf16String, now: f64) -> OfficeTaskTransitions {
        json_text(&wire).as_deref().map_or_else(
            || OfficeTaskTransitions {
                malformed: true,
                ..OfficeTaskTransitions::default()
            },
            |wire| self.record_message(wire, now),
        )
    }
}

impl OfficeBackgroundTasks {
    fn record_message(&mut self, wire: &str, now: f64) -> OfficeTaskTransitions {
        let mut result = OfficeTaskTransitions::default();
        let content = Fields::read(wire)
            .and_then(|root| root.raw("message"))
            .and_then(Fields::read)
            .and_then(|message| message.raw("content"));
        let Some(content) = content.filter(|raw| *raw != "null" && !raw.starts_with('"')) else {
            return result;
        };
        let Ok(items) = js_json::raw_items(content) else {
            result.malformed = true;
            return result;
        };
        for item in items {
            match self.record_block(item, now) {
                Ok(Some(task)) => result
                    .tasks
                    .push(OfficeBackgroundTask::snapshot(&task, true)),
                Ok(None) => {}
                Err(()) => {
                    result.malformed = true;
                    break;
                }
            }
        }
        result
    }

    fn record_block(&mut self, item: &str, now: f64) -> Result<Option<Task>, ()> {
        if item == "null" {
            return Err(());
        }
        let Some(block) = Fields::read(item) else {
            return Ok(None);
        };
        if block.is("type", "tool_use") && block.is("name", "Task") {
            let id = block.string("id").ok_or(())?;
            let input = block.raw("input").and_then(Fields::read);
            let description = optional_string(input.as_ref(), "description")?;
            let prompt = optional_string(input.as_ref(), "prompt")?;
            let agent = optional_string(input.as_ref(), "subagent_type")?;
            return Ok(Some(self.0.start(
                id,
                description,
                prompt.as_deref(),
                agent,
                now,
            )));
        }
        if block.is("type", "tool_result") {
            return self.finish_block(&block, now);
        }
        Ok(None)
    }

    fn finish_block(&mut self, block: &Fields<'_>, now: f64) -> Result<Option<Task>, ()> {
        let Some(id) = block
            .string("tool_use_id")
            .filter(|id| self.0.get(id).is_some())
        else {
            return Ok(None);
        };
        let output = block.raw("content").map(result_text).transpose()?;
        let failed = block.raw("is_error").is_some_and(truthy);
        Ok(self.0.finish(
            &id,
            Finished {
                at: now,
                failed,
                output,
            },
        ))
    }
}

fn optional_string(fields: Option<&Fields<'_>>, key: &str) -> Result<Option<Vec<u16>>, ()> {
    let Some(raw) = fields
        .and_then(|fields| fields.raw(key))
        .filter(|raw| *raw != "null")
    else {
        return Ok(None);
    };
    match js_json::parse(raw, 0) {
        Ok(Value::String(value)) => Ok(Some(value)),
        _ => Err(()),
    }
}

fn result_text(raw: &str) -> Result<Vec<u16>, ()> {
    let value = match js_json::parse(raw, 128) {
        Ok(value) => value,
        // The transcript scanner already validated the raw JSON. Retain a deep result
        // as text without building a recursive value for the stringifier.
        Err(js_json::ParseError::Depth) => return Ok(raw.encode_utf16().collect()),
        Err(js_json::ParseError::Syntax) => return Err(()),
    };
    if let Value::String(text) = value {
        return Ok(text);
    }
    let mut json = String::with_capacity(raw.len());
    js_json::stringify(&value, &mut json);
    Ok(json.encode_utf16().collect())
}

#[cfg(test)]
mod tests {
    use super::OfficeBackgroundTasks;

    #[test]
    fn observes_nested_tasks_and_serializes_the_result_with_js_key_order() {
        let mut tasks = OfficeBackgroundTasks::new();
        let report = tasks.record_message(
            r#"{"message":{"content":[{"type":"tool_use","name":"Task","id":"root"},{"type":"tool_use","name":"Task","id":"child","input":{"prompt":"inspect"}},{"type":"tool_result","tool_use_id":"child","content":{"10":"b","2":"a","label":"\ud800"},"is_error":[]}]}}"#,
            10.0,
        );
        assert!(!report.malformed);
        assert_eq!(report.tasks.len(), 3);
        assert_eq!(
            &*report.tasks[1].description,
            "inspect".encode_utf16().collect::<Vec<_>>()
        );
        let failed = &report.tasks[2];
        assert_eq!(failed.status, "failed");
        assert_eq!(
            failed.output.as_deref(),
            Some(r#"{"2":"a","10":"b","label":"\ud800"}"#.encode_utf16().collect::<Vec<_>>().as_slice())
        );
        assert_eq!(tasks.stats().running, 1);
    }

    #[test]
    fn stops_at_a_malformed_item_after_publishing_the_preceding_tasks() {
        let mut tasks = OfficeBackgroundTasks::new();
        let report = tasks.record_message(
            r#"{"message":{"content":[{"type":"tool_use","name":"Task","id":"first"},null,{"type":"tool_use","name":"Task","id":"late"}]}}"#,
            10.0,
        );
        assert!(report.malformed);
        assert_eq!(report.tasks.len(), 1);
        assert_eq!(tasks.stats().running, 1);
    }
}
