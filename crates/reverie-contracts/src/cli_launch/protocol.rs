use crate::js_json::{Value, parse_unique, stringify_sorted};

/// Section order in a validated registry record is incidental. Argument and
/// environment-option array order still matters to the renderer.
pub struct LaunchProtocolAdmission(Option<String>);

impl LaunchProtocolAdmission {
    pub fn capture(protocol: Option<&str>) -> Self {
        Self(protocol.and_then(canonical_protocol))
    }

    pub fn check(&mut self, observation: Option<&str>) -> bool {
        let Some(expected) = &self.0 else {
            return false;
        };
        if observation.and_then(canonical_protocol).as_ref() == Some(expected) {
            return true;
        }
        self.0 = None;
        false
    }
}

fn canonical_protocol(protocol: &str) -> Option<String> {
    let value = parse_unique(protocol, 128).ok()?;
    let Value::Object(fields) = &value else {
        return None;
    };
    if !matches!(fields.get("launch"), Some(Value::Object(_)))
        || !matches!(fields.get("env"), Some(Value::Object(_)))
    {
        return None;
    }
    let mut canonical = String::new();
    stringify_sorted(&value, &mut canonical);
    Some(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permits_key_reordering_but_latches_array_changes() {
        let first = r#"{"launch":{"args":["a","\uD800"]},"env":{"a":1,"b":2},"kind":"agent"}"#;
        let reordered = r#"{"kind":"agent","env":{"b":2,"a":1},"launch":{"args":["a","\ud800"]}}"#;
        let changed = r#"{"kind":"agent","env":{"b":2,"a":1},"launch":{"args":["\ud800","a"]}}"#;
        let mut admission = LaunchProtocolAdmission::capture(Some(first));
        assert!(admission.check(Some(reordered)));
        assert!(!admission.check(Some(changed)));
        assert!(!admission.check(Some(first)));
    }

    #[test]
    fn refuses_missing_duplicate_and_incomplete_protocols() {
        let valid = r#"{"launch":{},"env":{}}"#;
        for refused in [
            None,
            Some(r#"{"env":{}}"#),
            Some(r#"{"launch":{},"env":{},"env":{}}"#),
        ] {
            assert!(!LaunchProtocolAdmission::capture(refused).check(Some(valid)));
            let mut admission = LaunchProtocolAdmission::capture(Some(valid));
            assert!(!admission.check(refused));
            assert!(!admission.check(Some(valid)));
        }
    }
}
