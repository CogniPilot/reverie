//! Docker process incarnation fields, excluding live health-check history.
use super::InvalidObservation;
use crate::js_json::{self, Object, Value};

const FIELDS: &[&str] = &[
    "Running",
    "Paused",
    "Restarting",
    "Dead",
    "Pid",
    "StartedAt",
    "FinishedAt",
    "ExitCode",
    "OOMKilled",
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Incarnation(String);

impl Incarnation {
    pub fn decode(wire: &str) -> Result<Self, InvalidObservation> {
        let Value::Object(state) =
            js_json::parse_unique(wire, 16).map_err(|_| InvalidObservation)?
        else {
            return Err(InvalidObservation);
        };
        Ok(Self::project(&state))
    }

    pub fn project(state: &Object) -> Self {
        let mut result = Object::default();
        for field in FIELDS {
            if let Some(value) = state.get(field) {
                result.set(field, value.clone());
            }
        }
        let mut output = String::new();
        js_json::stringify_sorted(&Value::Object(result), &mut output);
        Self(output)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_health_but_keeps_missing_versus_null_and_process_birth() {
        let initial =
            Incarnation::decode(r#"{"Pid":12,"StartedAt":"old","Health":{"State":"starting"}}"#)
                .unwrap();
        let updated =
            Incarnation::decode(r#"{"StartedAt":"old","Health":{"State":"unhealthy"},"Pid":12}"#)
                .unwrap();
        let changed = Incarnation::decode(r#"{"Pid":12,"StartedAt":"new"}"#).unwrap();
        let missing = Incarnation::decode(r#"{"Pid":12}"#).unwrap();
        let null = Incarnation::decode(r#"{"Pid":12,"StartedAt":null}"#).unwrap();
        assert_eq!(initial, updated);
        assert_ne!(initial, changed);
        assert_ne!(missing, null);
        assert!(Incarnation::decode(r#"{"Pid":12,"Pid":13}"#).is_err());
    }
}
