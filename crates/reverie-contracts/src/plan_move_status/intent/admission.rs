//! Check a fresh move against the source before reserving the replacement.
use super::{INPUT_LIMIT, MoveIntent, Object, Value, decode, text};
use crate::docker_worker_credential::hex32;
use reverie_core::chat_message::trim;

const CHANGED: &str = "The employee or account changed; refresh before moving";
const GENERATION: &str = "The employee generation changed; refresh before moving";
const REFRESH: &str =
    "A runtime refresh requires the unchanged current plan, runtime and a safe handoff";
const SAME_PLAN: &str = "The employee is already on that plan";

impl MoveIntent {
    pub fn scope(&self) -> Option<(String, String)> {
        let read = |field| match self.input.get(field) {
            Some(Value::String(units)) => String::from_utf16(units).ok(),
            _ => None,
        };
        Some((read("id")?, read("employeeId")?))
    }

    pub fn prepare_source(
        &self,
        wire: &str,
        stock_replacement: bool,
    ) -> Result<PreparedSource, &'static str> {
        let source = decode(wire, INPUT_LIMIT).ok_or(CHANGED)?;
        if let Some(refusal) = self
            .purpose_refusal()
            .or_else(|| self.check_source(&source, stock_replacement))
        {
            return Err(refusal);
        }
        let Some(Value::String(name)) = source.get("name") else {
            return Err(CHANGED);
        };
        Ok(PreparedSource {
            name: name.clone(),
            boxed: source.get("backend") == Some(&text("docker")),
        })
    }

    pub fn boxed_reservation_refusal(&self) -> Option<&'static str> {
        (self.input.get("resourceIntent").is_some() || self.input.get("purpose").is_some())
            .then_some("Docker plan moves cannot inherit a resource transaction")
    }

    pub fn purpose_refusal(&self) -> Option<&'static str> {
        match self.input.get("purpose") {
            Some(value) if *value == text("runtime-refresh") => None,
            None if self.input.get("runtimeDigest").is_none() => None,
            _ => Some("Unknown plan move purpose"),
        }
    }

    fn check_source(&self, source: &Object, stock_replacement: bool) -> Option<&'static str> {
        let input = &self.input;
        if source.get("sessionId") != input.get("sessionId")
            || source.get("account") != input.get("fromAccount")
        {
            return Some(CHANGED);
        }
        let boxed = source.get("backend") == Some(&text("docker"));
        if boxed && !same_when_supplied(input, "sessionGeneration", source, "sessionGeneration") {
            return Some(GENERATION);
        }
        let same_plan = input.get("fromAccount") == input.get("toAccount");
        let force = input.get("forceBusy") == Some(&Value::Bool(true));
        if input.get("purpose") == Some(&text("runtime-refresh")) {
            let allowed = same_plan && !force && stock_replacement && self.same_runtime(source);
            return (!allowed).then_some(REFRESH);
        }
        let stopped_recovery = force && boxed && source.get("working") == Some(&Value::Bool(false));
        (same_plan && !stopped_recovery).then_some(SAME_PLAN)
    }

    fn same_runtime(&self, source: &Object) -> bool {
        let input = &self.input;
        let valid_digest = matches!(input.get("runtimeDigest"), Some(Value::String(units))
            if String::from_utf16(units).is_ok_and(|digest| hex32(&digest).is_some()));
        let has_handoff =
            matches!(input.get("handoff"), Some(Value::String(units)) if !trim(units).is_empty());
        valid_digest
            && has_handoff
            && source.get("runtimeDigest") == input.get("runtimeDigest")
            && same_when_supplied(input, "model", source, "model")
            && same_when_supplied(input, "targetMode", source, "mode")
    }

    /// Recheck the source after waiting and before the first fallback effect.
    pub fn source_matches_before_launch(&self, snapshot: &str) -> bool {
        decode(snapshot, INPUT_LIMIT).is_some_and(|source| {
            let input = &self.input;
            source.get("sessionId") == input.get("sessionId")
                && source.get("account") == input.get("fromAccount")
                && (source.get("working") == Some(&Value::Bool(false))
                    || input.get("forceBusy") == Some(&Value::Bool(true)))
                && (input.get("purpose") != Some(&text("runtime-refresh"))
                    || source.get("runtimeDigest") == input.get("runtimeDigest"))
        })
    }
}

pub struct PreparedSource {
    pub name: Vec<u16>,
    pub boxed: bool,
}

fn same_when_supplied(input: &Object, field: &str, source: &Object, observed: &str) -> bool {
    input
        .get(field)
        .is_none_or(|value| source.get(observed) == Some(value))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value as Json, json};

    fn intent(to: &str, force: bool) -> Json {
        json!({
            "id":"move", "employeeId":"employee", "sessionId":"source",
            "fromAccount":"a", "toAccount":to, "forceBusy":force,
            "handoff":"Carry on", "sessionGeneration":7,
        })
    }

    fn source() -> Json {
        json!({
            "backend":"docker", "sessionId":"source", "sessionGeneration":7,
            "account":"a", "mode":"codex", "working":false,"name":"Agent",
        })
    }

    #[test]
    fn checks_source_and_same_plan_recovery_before_reserving() {
        let mut source = source();
        let normal = MoveIntent::parse(&intent("a", false).to_string()).unwrap();
        let forced = MoveIntent::parse(&intent("a", true).to_string()).unwrap();
        assert_eq!(
            normal.prepare_source(&source.to_string(), true).err(),
            Some(SAME_PLAN)
        );
        assert!(forced.prepare_source(&source.to_string(), true).is_ok());
        source["working"] = json!(true);
        assert_eq!(
            forced.prepare_source(&source.to_string(), true).err(),
            Some(SAME_PLAN)
        );
        source["sessionGeneration"] = json!(8);
        assert_eq!(
            forced.prepare_source(&source.to_string(), true).err(),
            Some(GENERATION)
        );
        source["account"] = json!("different");
        assert_eq!(
            forced.prepare_source(&source.to_string(), true).err(),
            Some(CHANGED)
        );
    }

    #[test]
    fn refresh_requires_stock_provenance_and_rechecks_the_runtime_before_launch() {
        let mut input = intent("a", false);
        let mut source = source();
        input["purpose"] = json!("runtime-refresh");
        input["runtimeDigest"] = json!("a".repeat(64));
        input["targetMode"] = json!("codex");
        source["runtimeDigest"] = input["runtimeDigest"].clone();
        let refresh = MoveIntent::parse(&input.to_string()).unwrap();
        assert_eq!(refresh.purpose_refusal(), None);
        assert_eq!(
            refresh.prepare_source(&source.to_string(), false).err(),
            Some(REFRESH)
        );
        assert!(refresh.prepare_source(&source.to_string(), true).is_ok());
        assert!(refresh.source_matches_before_launch(&source.to_string()));
        source["runtimeDigest"] = json!("b".repeat(64));
        assert!(!refresh.source_matches_before_launch(&source.to_string()));
        input["purpose"] = json!("unknown");
        assert!(
            MoveIntent::parse(&input.to_string())
                .unwrap()
                .purpose_refusal()
                .is_some()
        );
    }
}
