//! Exact target-plan catalogue data. Private credential custody is separate.
use super::valid_id;
use crate::{
    docker_worker_selection::digest_value,
    js_json::{self, Object, Value},
    subscription_profiles_v1::{PlanAccount, Provider},
};
use serde::Deserialize;
use std::path::PathBuf;

const SELECTED: &[&str] = &[
    "id",
    "provider",
    "configDir",
    "realDir",
    "profileId",
    "isDefault",
    "profile",
];

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fields {
    id: String,
    provider: Provider,
    config_dir: PathBuf,
    real_dir: PathBuf,
}

#[derive(Clone)]
pub struct AccountSelection {
    fields: Fields,
    digest: String,
    selected: Object,
}

impl AccountSelection {
    pub fn from_catalogue(account: &PlanAccount) -> Option<Self> {
        Self::parse(&account.wire())
    }

    pub fn parse(wire: &str) -> Option<Self> {
        if wire.len() > 128 * 1024 {
            return None;
        }
        let Value::Object(account) = js_json::parse_unique(wire, 24).ok()? else {
            return None;
        };
        let fields: Fields = serde_json::from_str(wire).ok()?;
        if !valid_id(&fields.id)
            || !fields.config_dir.is_absolute()
            || !fields.real_dir.is_absolute()
        {
            return None;
        }
        let mut selected = Object::default();
        for &key in SELECTED {
            if let Some(value) = account.get(key) {
                selected.set(key, value.clone());
            }
        }
        let digest = digest_value(&Value::Object(selected.clone()));
        Some(Self {
            fields,
            digest,
            selected,
        })
    }

    pub fn id(&self) -> &str {
        &self.fields.id
    }

    pub fn provider(&self) -> Provider {
        self.fields.provider
    }

    pub fn config_dir(&self) -> &std::path::Path {
        &self.fields.config_dir
    }

    pub fn real_dir(&self) -> &std::path::Path {
        &self.fields.real_dir
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    pub(super) fn recipe_data(&self) -> &Object {
        &self.selected
    }
}
