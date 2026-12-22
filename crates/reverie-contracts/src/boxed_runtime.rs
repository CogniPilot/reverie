//! The image-owned boxed Office configuration. It describes the runtime without granting authority.
use crate::{
    docker_worker_credential::hex32,
    js_json::{self, Object, ParseError, UniqueParseError, Value},
};
use reverie_core::{chat_message::trim, device_policy::NvidiaCdiDevice};
use std::{collections::HashSet, fmt};
use url::Url;

pub const CONFIGURATION_PATH: &str = "/etc/reverie/boxed-runtime.json";
pub const MAX_BYTES: usize = 16_384;
const DEPTH: usize = 64;
const PREVIOUS_LEAF_WRITERS: usize = 8;

#[derive(Debug)]
pub enum Invalid {
    Size,
    Document,
    Depth,
    Ambiguous,
    Field(String),
}

impl Invalid {
    fn field(name: &str) -> Self {
        Self::Field(name.to_owned())
    }
}

impl fmt::Display for Invalid {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size => out.write_str("Boxed runtime configuration exceeds the size limit"),
            Self::Document => out.write_str("Invalid boxed runtime JSON document"),
            Self::Depth => out.write_str("Boxed configuration nesting exceeds bound"),
            Self::Ambiguous => out.write_str("Ambiguous policy data"),
            Self::Field(name) => write!(out, "Invalid or missing boxed runtime setting {name}"),
        }
    }
}

impl std::error::Error for Invalid {}

pub struct Configuration {
    value: Object,
    ignored: Vec<String>,
}

impl Configuration {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        if text.len() > MAX_BYTES {
            return Err(Invalid::Size);
        }
        let Value::Object(original) = decode_data(text)? else {
            return Err(Invalid::Document);
        };
        let mut value = Object::default();
        let mut ignored = Vec::new();
        for (key, entry) in original.into_entries() {
            let name = String::from_utf16_lossy(&key);
            let entry = project(&name, entry, &mut ignored)?;
            if let Some(entry) = entry {
                value.insert(key, entry);
            }
        }
        for field in [
            "version",
            "purpose",
            "deployment",
            "workerImageId",
            "clientManifestDigest",
            "sourceImageIds",
            "helperImageId",
            "apiUrl",
        ] {
            value.get(field).ok_or_else(|| Invalid::field(field))?;
        }
        Ok(Self { value, ignored })
    }

    /// Select the process's Office URL after validating the image document.
    pub fn use_office_url(&mut self, selected: Option<&str>) -> Result<(), Invalid> {
        let Some(Value::String(original)) = self.value.get("apiUrl") else {
            return Err(Invalid::field("apiUrl"));
        };
        let (selected, url) = match selected {
            Some(selected) => normalized_url(&selected.encode_utf16().collect::<Vec<_>>())?,
            None => normalized_url(original)?,
        };
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some_and(|part| !part.is_empty())
            || url.query().is_some_and(|part| !part.is_empty())
            || url.fragment().is_some_and(|part| !part.is_empty())
        {
            return Err(Invalid::field("apiUrl"));
        }
        self.value.set("apiUrl", Value::String(selected));
        Ok(())
    }

    pub fn projection(&self) -> String {
        let mut result = Object::default();
        result.set("value", Value::Object(self.value.clone()));
        result.set(
            "ignored",
            Value::Array(
                self.ignored
                    .iter()
                    .map(|name| Value::String(name.encode_utf16().collect()))
                    .collect(),
            ),
        );
        let mut wire = String::new();
        js_json::stringify(&Value::Object(result), &mut wire);
        wire
    }

    pub fn deployment(&self) -> Option<String> {
        self.value.get("deployment").and_then(text)
    }

    pub fn worker_image(&self) -> Option<(String, String)> {
        Some((
            text(self.value.get("workerImageId")?)?,
            text(self.value.get("clientManifestDigest")?)?,
        ))
    }

    pub fn source_images(&self) -> Option<Vec<String>> {
        let Value::Array(images) = self.value.get("sourceImageIds")? else {
            return None;
        };
        images.iter().map(text).collect()
    }

    pub fn office_url(&self) -> Option<Url> {
        Url::parse(&self.value.get("apiUrl").and_then(text)?).ok()
    }
}

/// Shared reader for boxed configuration and the old worker-policy proposal.
pub fn decode_data(text: &str) -> Result<Value, Invalid> {
    js_json::parse_unique(text, DEPTH).map_err(|error| match error {
        UniqueParseError::Json(ParseError::Syntax) => Invalid::Document,
        UniqueParseError::Json(ParseError::Depth) => Invalid::Depth,
        UniqueParseError::DuplicateKey => Invalid::Ambiguous,
    })
}

fn project(name: &str, entry: Value, ignored: &mut Vec<String>) -> Result<Option<Value>, Invalid> {
    let valid = match name {
        "version" => entry == Value::Number(1.0),
        "purpose" => text(&entry).as_deref() == Some("reverie-boxed-runtime-v1"),
        "deployment" => text(&entry).is_some_and(|id| deployment(&id)),
        "clientManifestDigest" => text(&entry).is_some_and(|value| hex32(&value).is_some()),
        "workerImageId"
        | "helperImageId"
        | "goalMountHelperImageId"
        | "memoryHighHelperImageId"
        | "poolRestoreHelperImageId"
        | "poolCpuHelperImageId"
        | "leafWriterHelperImageId"
        | "recoveryHelperImageId" => text(&entry).is_some_and(|id| image(&id)),
        "sourceImageIds" => list(&entry, 1, 32, false, image),
        "previousLeafWriterHelperImageIds" => list(&entry, 0, PREVIOUS_LEAF_WRITERS, true, image),
        "apiUrl" => {
            let Value::String(units) = entry else {
                return Err(Invalid::field("apiUrl"));
            };
            let (normalized, _) = normalized_url(&units)?;
            return Ok(Some(Value::String(normalized)));
        }
        "workerGpu" => return project_gpu(entry, ignored).map(Some),
        _ => {
            ignored.push(name.to_owned());
            return Ok(None);
        }
    };
    valid
        .then_some(Some(entry))
        .ok_or_else(|| Invalid::field(name))
}

fn project_gpu(entry: Value, ignored: &mut Vec<String>) -> Result<Value, Invalid> {
    let Value::Object(gpu) = entry else {
        return Err(Invalid::field("workerGpu"));
    };
    let mut result = Object::default();
    for (key, entry) in gpu.into_entries() {
        let name = String::from_utf16_lossy(&key);
        match name.as_str() {
            "device" if text(&entry).is_some_and(|id| NvidiaCdiDevice::parse(&id).is_ok()) => {
                result.insert(key, entry)
            }
            "driverStorePaths" if list(&entry, 0, 96, true, driver_store_path) => {
                result.insert(key, entry)
            }
            "device" | "driverStorePaths" => {
                return Err(Invalid::field(&format!("workerGpu.{name}")));
            }
            _ => ignored.push(format!("workerGpu.{name}")),
        }
    }
    result
        .get("device")
        .ok_or_else(|| Invalid::field("workerGpu.device"))?;
    result
        .get("driverStorePaths")
        .ok_or_else(|| Invalid::field("workerGpu.driverStorePaths"))?;
    Ok(Value::Object(result))
}

fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(units) => String::from_utf16(units).ok(),
        _ => None,
    }
}

fn deployment(id: &str) -> bool {
    (1..=100).contains(&id.len())
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn image(id: &str) -> bool {
    id.strip_prefix("sha256:")
        .is_some_and(|digest| hex32(digest).is_some())
}

fn list(value: &Value, min: usize, max: usize, unique: bool, valid: impl Fn(&str) -> bool) -> bool {
    let Value::Array(rows) = value else {
        return false;
    };
    let mut seen = HashSet::new();
    (min..=max).contains(&rows.len())
        && rows
            .iter()
            .all(|row| text(row).is_some_and(|row| valid(&row) && (!unique || seen.insert(row))))
}

pub(crate) fn driver_store_path(path: &str) -> bool {
    let Some((hash, name)) = path
        .strip_prefix("/nix/store/")
        .and_then(|path| path.split_once('-'))
    else {
        return false;
    };
    hash.len() == 32
        && hash
            .bytes()
            .all(|byte| b"0123456789abcdfghijklmnpqrsvwxyz".contains(&byte))
        && (1..=178).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+._?=-".contains(&byte))
}

fn normalized_url(units: &[u16]) -> Result<(Vec<u16>, Url), Invalid> {
    let units = trim(units);
    if units.len() > 2048 {
        return Err(Invalid::field("apiUrl"));
    }
    let url = Url::parse(&String::from_utf16_lossy(units)).map_err(|_| Invalid::field("apiUrl"))?;
    Ok((units.to_vec(), url))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn fixture() -> Value {
        let sha = format!("sha256:{}", "a".repeat(64));
        json!({
            "version": 1, "purpose": "reverie-boxed-runtime-v1", "deployment": "office",
            "workerImageId": sha, "clientManifestDigest": "b".repeat(64),
            "sourceImageIds": [sha], "helperImageId": sha, "apiUrl": "http://office:3000"
        })
    }

    #[test]
    fn image_configuration_retains_only_validated_fields_and_allows_a_selected_office_url() {
        let mut original = fixture();
        original["future"] = json!({"flag":true});
        original["workerGpu"] = json!({
            "device": "nvidia.com/gpu=GPU-aBCDef12-3456-7890-ABcd-0123456789EF",
            "driverStorePaths": [format!("/nix/store/{}-driver", "z".repeat(32))],
            "futureDriverSetting": "ignored"
        });
        let mut cfg = Configuration::parse(&original.to_string()).unwrap();
        cfg.use_office_url(Some("\u{00a0}https://office:1234/base?  "))
            .unwrap();
        let projected: Value = serde_json::from_str(&cfg.projection()).unwrap();
        assert_eq!(
            projected["ignored"],
            json!(["future", "workerGpu.futureDriverSetting"])
        );
        assert_eq!(projected["value"]["apiUrl"], "https://office:1234/base?");
        assert_eq!(
            projected["value"]["workerGpu"].as_object().unwrap().len(),
            2
        );
        assert!(
            cfg.use_office_url(Some("https://office/?session=setting"))
                .is_err()
        );
        assert!(cfg.use_office_url(Some("https://example@office/")).is_err());
        assert!(cfg.use_office_url(Some("ftp://office/")).is_err());
    }

    #[test]
    fn configuration_and_legacy_json_reject_decoded_duplicates_even_in_unknown_sections() {
        let original = fixture().to_string();
        let duplicate = format!(
            "{{{},\"future\":{{\"same\":1,\"s\\u0061me\":2}}}}",
            &original[1..original.len() - 1]
        );
        assert!(Configuration::parse(&duplicate).is_err());
        assert!(decode_data(&duplicate).is_err());
        assert!(js_json::parse(&duplicate, 64).is_ok());
        let crossing = format!("{}0{}", "[".repeat(65), "]".repeat(65));
        assert!(decode_data(&crossing).is_err());
    }

    #[test]
    fn validates_optional_pins_without_treating_null_as_absence() {
        let mut cfg = fixture();
        cfg["memoryHighHelperImageId"] = Value::Null;
        assert!(Configuration::parse(&cfg.to_string()).is_err());
        cfg.as_object_mut()
            .unwrap()
            .remove("memoryHighHelperImageId");
        cfg["previousLeafWriterHelperImageIds"] =
            json!([cfg["helperImageId"], cfg["helperImageId"]]);
        assert!(Configuration::parse(&cfg.to_string()).is_err());
    }
}
