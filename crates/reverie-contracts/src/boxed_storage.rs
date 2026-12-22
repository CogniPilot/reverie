//! Wire identity returned by the fixed boxed storage helpers.
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Directory {
    pub dev: String,
    pub ino: String,
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
}

impl Directory {
    fn valid(&self) -> bool {
        decimal(&self.dev) && decimal(&self.ino)
    }

    pub fn same_across_restart(&self, current: &Self) -> bool {
        self.ino != "0"
            && self.ino == current.ino
            && self.uid == current.uid
            && self.gid == current.gid
            && self.mode == current.mode
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum Purpose {
    #[serde(rename = "reverie-boxed-storage-observation-v1")]
    Observation,
    #[serde(rename = "reverie-boxed-storage-reference-v1")]
    Reference,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Storage {
    pub version: u8,
    pub purpose: Purpose,
    #[serde(deserialize_with = "required_nullable")]
    pub holder_start_ticks: Option<String>,
    pub home: Directory,
    pub nix: Directory,
}

fn required_nullable<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Option::deserialize(input)
}

fn decimal(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 20
        && (text == "0" || !text.starts_with('0'))
        && text.bytes().all(|byte| byte.is_ascii_digit())
}

impl Storage {
    pub fn read(wire: &str, purpose: Purpose) -> Option<Self> {
        if wire.len() > 4096 {
            return None;
        }
        let value: Self = serde_json::from_str(wire).ok()?;
        (value.version == 1
            && value.purpose == purpose
            && value.home.valid()
            && value.nix.valid()
            && value.holder_start_ticks.as_deref().is_none_or(decimal)
            && (purpose != Purpose::Reference || value.holder_start_ticks.is_none()))
        .then_some(value)
    }

    pub fn holder_birth(&self) -> Option<&str> {
        self.holder_start_ticks
            .as_deref()
            .filter(|value| *value != "0")
    }

    pub fn same_directories(&self, other: &Self) -> bool {
        self.home == other.home && self.nix == other.nix
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn holds_exact_decimal_identity_and_requires_the_nullable_header() {
        let directory =
            json!({"dev":"18446744073709551615","ino":"867","uid":1000,"gid":100,"mode":16832});
        let mut wire = json!({
            "version": 1, "purpose":"reverie-boxed-storage-observation-v1",
            "holderStartTicks":"123", "home":directory, "nix":directory,
        });
        let first = Storage::read(&wire.to_string(), Purpose::Observation).unwrap();
        assert_eq!(first.holder_birth(), Some("123"));
        assert_eq!(first.home.dev, "18446744073709551615");
        wire["holderStartTicks"] = json!("0");
        assert_eq!(
            Storage::read(&wire.to_string(), Purpose::Observation)
                .unwrap()
                .holder_birth(),
            None
        );
        wire.as_object_mut().unwrap().remove("holderStartTicks");
        assert!(Storage::read(&wire.to_string(), Purpose::Observation).is_none());
        wire["holderStartTicks"] = json!(null);
        wire["home"]["ino"] = json!("0867");
        assert!(Storage::read(&wire.to_string(), Purpose::Observation).is_none());
    }
}
