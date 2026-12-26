//! Fixed installer receipts shared by the worker capsule and the Office.
use crate::{
    docker_worker_selection,
    js_json::{Object, Value},
};
use reverie_core::ids::{ContainerId, ProfileSessionId};
use serde::{Deserialize, Serialize};

pub mod account_login;
pub mod account_status;
pub mod material;
pub mod placement;
pub mod source_context;

const LIMIT: usize = 8192;
pub const PLAN_PROTOCOL: u8 = 2;

pub const RECEIPT_FIELDS: &[&str] = &[
    "version",
    "purpose",
    "operationId",
    "sessionId",
    "containerId",
    "projectionDigest",
    "accountId",
    "provider",
    "contextInputDigest",
    "readMode",
    "installedAuthDigest",
    "observedAuthDigest",
    "tokenDigest",
    "contextDigest",
    "observedContextDigest",
    "homeDev",
    "homeIno",
    "configDev",
    "configIno",
];

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Anthropic,
    Openai,
}

impl Provider {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "anthropic" => Some(Self::Anthropic),
            "openai" => Some(Self::Openai),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Anthropic => "anthropic",
            Self::Openai => "openai",
        }
    }

    pub fn config_variable(self) -> &'static str {
        match self {
            Self::Anthropic => "CLAUDE_CONFIG_DIR",
            Self::Openai => "CODEX_HOME",
        }
    }

    pub fn directory(self) -> &'static str {
        match self {
            Self::Anthropic => "claude",
            Self::Openai => "codex",
        }
    }

    pub fn credential(self) -> &'static str {
        match self {
            Self::Anthropic => ".credentials.json",
            Self::Openai => "auth.json",
        }
    }
}

impl From<crate::subscription_profiles_v1::Provider> for Provider {
    fn from(provider: crate::subscription_profiles_v1::Provider) -> Self {
        match provider {
            crate::subscription_profiles_v1::Provider::Anthropic => Self::Anthropic,
            crate::subscription_profiles_v1::Provider::Openai => Self::Openai,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Initial,
    Live,
}

impl Mode {
    pub fn purpose(self) -> &'static str {
        match self {
            Self::Initial => "reverie-plan-installed-v1",
            Self::Live => "reverie-plan-live-observation-v1",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub version: u8,
    pub purpose: String,
    pub operation_id: String,
    pub session_id: String,
    pub container_id: String,
    pub projection_digest: String,
    pub account_id: String,
    pub provider: Provider,
    pub context_input_digest: String,
    pub read_mode: Mode,
    pub installed_auth_digest: String,
    pub observed_auth_digest: String,
    pub token_digest: String,
    pub context_digest: String,
    pub observed_context_digest: String,
    pub home_dev: String,
    pub home_ino: String,
    pub config_dev: String,
    pub config_ino: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scope {
    operation_id: String,
    session_id: String,
    container_id: String,
    projection_digest: String,
    account_id: String,
    provider: Provider,
    context_input_digest: String,
}

impl Scope {
    pub fn from_work(work: &Object) -> Option<Self> {
        let request = member(work, "request")?;
        let destination = member(work, "destination")?;
        let account = member(member(work, "planReplacement")?, "account")?;
        let provider = text(account, "provider")?;
        Some(Self {
            operation_id: text(request, "operationId")?,
            session_id: text(request, "sessionId")?,
            container_id: text(destination, "containerId")?,
            projection_digest: text(account, "projectionDigest")?,
            account_id: text(account, "id")?,
            provider: Provider::parse(&provider)?,
            context_input_digest: text(account, "contextDigest")?,
        })
    }
}

fn member<'a>(object: &'a Object, field: &str) -> Option<&'a Object> {
    let Value::Object(child) = object.get(field)? else {
        return None;
    };
    Some(child)
}

fn text(object: &Object, field: &str) -> Option<String> {
    let Value::String(units) = object.get(field)? else {
        return None;
    };
    String::from_utf16(units).ok()
}

pub struct RetainedInstallation<'a> {
    pub scope: &'a Scope,
    pub home_dev: &'a str,
    pub home_ino: &'a str,
    pub original_device: &'a str,
    pub result_digest: &'a str,
    pub auth_digest: Option<&'a str>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReattachError {
    Unconfirmed,
    AuthChanged,
}

impl RetainedInstallation<'_> {
    pub fn verify(&self, wire: &str) -> Result<String, ReattachError> {
        let live = Receipt::read(wire, Mode::Live).ok_or(ReattachError::Unconfirmed)?;
        if !live.matches_scope(self.scope) || !live.matches_home(self.home_dev, self.home_ino) {
            return Err(ReattachError::Unconfirmed);
        }
        let initial = live
            .original_receipt(self.original_device)
            .ok_or(ReattachError::Unconfirmed)?;
        if initial.digest().as_deref() != Some(self.result_digest) {
            return Err(ReattachError::Unconfirmed);
        }
        if self
            .auth_digest
            .is_some_and(|digest| !live.matches_auth(digest))
        {
            return Err(ReattachError::AuthChanged);
        }
        Ok(live.token_digest)
    }
}

impl Receipt {
    pub fn read(wire: &str, mode: Mode) -> Option<Self> {
        if wire.len() > LIMIT {
            return None;
        }
        let receipt: Self = serde_json::from_str(wire).ok()?;
        (receipt.read_mode == mode && receipt.valid()).then_some(receipt)
    }

    fn valid(&self) -> bool {
        self.version == 1
            && self.purpose == self.read_mode.purpose()
            && plan_uuid(&self.operation_id)
            && plan_uuid(&self.session_id)
            && (1..=100).contains(&self.account_id.encode_utf16().count())
            && self.valid_digests()
            && [
                &self.home_dev,
                &self.home_ino,
                &self.config_dev,
                &self.config_ino,
            ]
            .into_iter()
            .all(|id| decimal(id))
            && (self.read_mode == Mode::Live
                || self.matches_auth(&self.installed_auth_digest)
                    && self.context_digest == self.observed_context_digest)
    }

    fn valid_digests(&self) -> bool {
        [
            &self.container_id,
            &self.projection_digest,
            &self.context_input_digest,
            &self.installed_auth_digest,
            &self.observed_auth_digest,
            &self.token_digest,
            &self.context_digest,
            &self.observed_context_digest,
        ]
        .into_iter()
        .all(|id| ContainerId::parse(id).is_ok())
    }

    pub fn matches_scope(&self, scope: &Scope) -> bool {
        self.operation_id == scope.operation_id
            && self.session_id == scope.session_id
            && self.container_id == scope.container_id
            && self.projection_digest == scope.projection_digest
            && self.account_id == scope.account_id
            && self.provider == scope.provider
            && self.context_input_digest == scope.context_input_digest
    }

    pub fn matches_home(&self, device: &str, inode: &str) -> bool {
        self.home_dev == device && self.home_ino == inode
    }

    pub fn matches_installation(&self, initial: &Self) -> bool {
        self.installed_auth_digest == initial.installed_auth_digest
            && self.token_digest == initial.token_digest
            && self.context_digest == initial.context_digest
            && self.config_dev == initial.config_dev
            && self.config_ino == initial.config_ino
    }

    pub fn matches_auth(&self, digest: &str) -> bool {
        self.installed_auth_digest == digest && self.observed_auth_digest == digest
    }

    /// Recover the original installation's immutable receipt after host device numbering changes.
    pub fn original_receipt(&self, original_device: &str) -> Option<Self> {
        if self.read_mode != Mode::Live
            || self.config_dev != self.home_dev
            || !decimal(original_device)
        {
            return None;
        }
        Some(Self {
            purpose: Mode::Initial.purpose().into(),
            read_mode: Mode::Initial,
            home_dev: original_device.into(),
            config_dev: original_device.into(),
            observed_auth_digest: self.installed_auth_digest.clone(),
            observed_context_digest: self.context_digest.clone(),
            ..self.clone()
        })
    }

    pub fn digest(&self) -> Option<String> {
        docker_worker_selection::digest(&serde_json::to_string(self).ok()?).ok()
    }
}

pub(crate) fn decimal(value: &str) -> bool {
    value == "0"
        || (1..=20).contains(&value.len())
            && !value.starts_with('0')
            && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn plan_uuid(value: &str) -> bool {
    if ProfileSessionId::parse(value).is_err() {
        return false;
    }
    matches!(
        value,
        "00000000-0000-0000-0000-000000000000" | "ffffffff-ffff-ffff-ffff-ffffffffffff"
    ) || matches!(value.as_bytes()[14], b'1'..=b'8')
        && matches!(value.as_bytes()[19], b'8' | b'9' | b'a' | b'b')
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Protocol {
    version: u8,
    purpose: String,
    protocol: u8,
    receipt_fields: Vec<String>,
}

pub fn verify_protocol(wire: &str) -> bool {
    if wire.len() > LIMIT {
        return false;
    }
    let Ok(value) = serde_json::from_str::<Protocol>(wire) else {
        return false;
    };
    value.version == 1
        && value.protocol == PLAN_PROTOCOL
        && value.purpose == "reverie-plan-protocol-v1"
        && value.receipt_fields.len() == RECEIPT_FIELDS.len()
        && RECEIPT_FIELDS
            .iter()
            .all(|field| value.receipt_fields.iter().any(|seen| seen == field))
}

#[cfg(test)]
mod tests;
