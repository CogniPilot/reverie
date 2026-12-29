//! Lightweight HTTP session views from the paired console's authorized observations.
use crate::js_json::{self, Object, Value};
mod list;
pub use list::SessionList;

pub struct Tokens {
    pub input: f64,
    pub output: f64,
    pub total: f64,
}

impl Tokens {
    pub fn new(input: f64, output: f64) -> Self {
        Self {
            input,
            output,
            total: input + output,
        }
    }

    fn wire(self) -> Value {
        let mut object = Object::default();
        object.set("input", Value::Number(self.input));
        object.set("output", Value::Number(self.output));
        object.set("total", Value::Number(self.total));
        Value::Object(object)
    }
}

/// The console admits the caller and captures the observations. The front
/// produces the detail projection in the browser's public wire shape.
pub fn project_detail_response(body: &str) -> Option<String> {
    let mut envelope = object(js_json::parse_unique(body, 128).ok()?)?;
    if envelope.get("success") != Some(&Value::Bool(true)) {
        return None;
    }
    let data = project(envelope.remove_named("data")?)?;
    envelope.set("data", data);
    let mut response = String::new();
    js_json::stringify(&Value::Object(envelope), &mut response);
    Some(response)
}

fn project(row: Value) -> Option<Value> {
    let mut row = object(row)?;
    let mut state = object(row.remove_named("state")?)?;
    let mut observation = object(row.remove_named("observation")?)?;
    let buffers = object(row.remove_named("buffers")?)?;
    move_field(&mut observation, &mut state, "claudeSessionId")?;
    state.set("messageCount", buffers.get("messageCount")?.clone());
    for key in ["isWorking", "watching", "paneDialog", "lastPromptTime"] {
        move_field(&mut observation, &mut state, key)?;
    }
    state.set("bufferStats", Value::Object(buffers));
    for key in ["taskStats", "taskTree"] {
        move_field(&mut observation, &mut state, key)?;
    }
    add_summary(&mut state)?;
    for key in ["providerHealth", "viewerHealth", "retired"] {
        if let Some(value) = row.remove_named(key) {
            state.set(key, value);
        }
    }
    Some(Value::Object(state))
}

fn object(value: Value) -> Option<Object> {
    match value {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

fn move_field(from: &mut Object, to: &mut Object, key: &str) -> Option<()> {
    to.set(key, from.remove_named(key)?);
    Some(())
}

fn add_summary(state: &mut Object) -> Option<()> {
    let tokens = Tokens::new(token(state, "inputTokens")?, token(state, "outputTokens")?);
    let mut auto_clear = Object::default();
    auto_clear.set("enabled", state.get("autoClearEnabled")?.clone());
    auto_clear.set("threshold", state.get("autoClearThreshold")?.clone());
    let mut nice = Object::default();
    nice.set("enabled", state.get("niceEnabled")?.clone());
    nice.set("niceValue", state.get("niceValue")?.clone());
    state.set("tokens", tokens.wire());
    state.set("autoClear", Value::Object(auto_clear));
    state.set("nice", Value::Object(nice));
    Some(())
}

fn token(state: &Object, key: &str) -> Option<f64> {
    match state.get(key)? {
        Value::Number(value) => Some(*value),
        // JSON.stringify writes non-finite JS counters as null. Their total
        // serializes as null too.
        Value::Null => Some(f64::NAN),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: &str = r#"{
        "state":{"id":"one","name":"\ud800","claudeSessionId":"old","inputTokens":null,"outputTokens":2,
                 "autoClearEnabled":true,"autoClearThreshold":12000,"niceEnabled":false,"niceValue":3},
        "observation":{"claudeSessionId":"new","isWorking":false,"watching":null,"paneDialog":null,
                       "lastPromptTime":200,"taskStats":{"total":1},"taskTree":[{"id":"task"}],"internal":"discard"},
        "buffers":{"messageCount":3,"terminalBufferSize":12},
        "viewerHealth":"unknown","retired":true,"opaque":"discard"
    }"#;

    #[test]
    fn detail_and_list_project_the_same_public_observation() {
        let detail =
            project_detail_response(&format!(r#"{{"success":true,"data":{ROW}}}"#)).unwrap();
        let mut live = reverie_core::live_sessions::LiveSessions::default();
        list::tests::register(&mut live, "one", None);
        let access = reverie_core::live_sessions::SessionAccess::for_user(false, false, vec![]);
        let list =
            SessionList::from_observations(&format!("[{ROW}]"), live.read_list().unwrap(), &live)
                .unwrap()
                .array(&live, &access)
                .unwrap();
        let prefix = r#"{"success":true,"data":"#;
        assert_eq!(
            list,
            format!("[{}]", &detail[prefix.len()..detail.len() - 1])
        );
        assert!(detail.contains(r#""name":"\ud800","claudeSessionId":"new""#));
        assert!(detail.contains(r#""tokens":{"input":null,"output":2,"total":null}"#));
        assert!(detail.contains(r#""viewerHealth":"unknown","retired":true"#));
        assert!(!detail.contains("discard"));
        assert!(!detail.contains(r#""state":"#));
    }

    #[test]
    fn refuses_partial_or_mismatched_success_observations() {
        assert!(project_detail_response(r#"{"success":true,"data":{"state":{}}}"#).is_none());
        assert!(project_detail_response(r#"{"success":true,"data":[]}"#).is_none());
        assert!(project_detail_response(r#"{"success":false,"data":[]}"#).is_none());
    }
}
