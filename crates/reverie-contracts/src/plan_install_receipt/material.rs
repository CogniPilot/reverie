//! Private installer wire bytes and their public correlation digests.
use super::{
    Provider, plan_uuid,
    source_context::{Context, valid_digest, valid_uuid},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const WIRE_LIMIT: usize = 1024 * 1024;
pub const AUTH_LIMIT: usize = 128 * 1024;
const SELECTION_LIMIT: usize = 72 * 1024;
const INSTALL: &str = "reverie-plan-install-v1";
const MATERIAL: &str = "reverie-plan-material-v1";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Error(&'static str);

impl Error {
    pub fn phase(self) -> &'static str {
        self.0
    }
}

type Result<T> = std::result::Result<T, Error>;

fn need(condition: bool, phase: &'static str) -> Result<()> {
    condition.then_some(()).ok_or(Error(phase))
}

pub fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn correlation<T: Serialize>(value: &T, phase: &'static str) -> Result<String> {
    let wire = serde_json::to_string(value).map_err(|_| Error(phase))?;
    crate::docker_worker_selection::digest(&wire).map_err(|_| Error(phase))
}

pub fn context_digest(context: &Context) -> Result<String> {
    correlation(context, "context-json")
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Payload {
    pub version: u8,
    pub purpose: String,
    pub operation_id: String,
    pub session_id: String,
    pub container_id: String,
    pub provider: Provider,
    pub account_id: String,
    pub auth: String,
    pub identity: String,
    pub context: Context,
}

impl Payload {
    pub fn parse(bytes: &[u8], expected: &str) -> Result<Self> {
        need(
            bytes.len() <= WIRE_LIMIT && valid_digest(expected),
            "payload-bound",
        )?;
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let value: Self = serde_json::from_slice(bytes).map_err(|_| Error("payload-json"))?;
        let canonical = value.encode()?;
        need(
            canonical.as_bytes() == bytes && digest(bytes) == expected,
            "payload-digest",
        )?;
        Ok(value)
    }

    pub fn identity_filename(&self) -> String {
        format!("worker-identity-{}", self.container_id)
    }

    pub fn validate(&self) -> Result<()> {
        need(
            self.version == 1 && self.purpose == INSTALL,
            "payload-purpose",
        )?;
        need(
            valid_uuid(&self.operation_id)
                && valid_uuid(&self.session_id)
                && valid_digest(&self.container_id),
            "payload-identity",
        )?;
        need(valid_account(&self.account_id), "payload-account")?;
        need(identity(&self.identity), "payload-token")?;
        need(
            !self.auth.is_empty() && self.auth.len() <= AUTH_LIMIT,
            "payload-auth-bound",
        )?;
        let auth: serde_json::Value =
            serde_json::from_str(&self.auth).map_err(|_| Error("payload-auth-json"))?;
        need(auth.is_object(), "payload-auth-object")?;
        self.context.validate(self.provider).map_err(Error)
    }

    fn encode(&self) -> Result<String> {
        self.validate()?;
        let wire = serde_json::to_string(self).map_err(|_| Error("payload-canonical"))?;
        need(wire.len() <= WIRE_LIMIT, "payload-bound")?;
        Ok(wire)
    }
}

fn valid_account(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 400
        && value.chars().count() <= 100
        && !value.bytes().any(|byte| byte < 32 || byte == 127)
}

fn selection_character(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

fn identity(value: &str) -> bool {
    let Some((body, signature)) = value.split_once('.') else {
        return false;
    };
    value.len() <= 2048
        && !body.is_empty()
        && valid_digest(signature)
        && body.bytes().all(selection_character)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Material {
    pub version: u8,
    pub purpose: String,
    pub operation_id: String,
    pub session_id: String,
    pub provider: Provider,
    pub account_id: String,
    pub auth_digest: String,
    pub context: Context,
}

impl Material {
    pub fn from_payload(value: &Payload) -> Self {
        Self {
            version: 1,
            purpose: MATERIAL.into(),
            operation_id: value.operation_id.clone(),
            session_id: value.session_id.clone(),
            provider: value.provider,
            account_id: value.account_id.clone(),
            auth_digest: digest(value.auth.as_bytes()),
            context: value.context.clone(),
        }
    }

    pub fn validate(&self) -> Result<()> {
        need(
            self.version == 1
                && self.purpose == MATERIAL
                && valid_uuid(&self.operation_id)
                && valid_uuid(&self.session_id)
                && valid_digest(&self.auth_digest),
            "material-scope",
        )?;
        need(valid_account(&self.account_id), "material-account")?;
        self.context.validate(self.provider).map_err(Error)
    }

    pub fn digest(&self) -> Result<String> {
        correlation(self, "material-json")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Selection {
    operation_id: String,
    session_id: String,
    provider: Provider,
    account_id: String,
    context: Context,
}

impl Selection {
    fn read(wire: &str) -> Result<Self> {
        need(wire.len() <= SELECTION_LIMIT, "selection-bound")?;
        let value: Self = serde_json::from_str(wire).map_err(|_| Error("selection-json"))?;
        need(
            plan_uuid(&value.operation_id)
                && plan_uuid(&value.session_id)
                && (1..=100).contains(&value.account_id.len())
                && value.account_id.bytes().all(selection_character),
            "selection-scope",
        )?;
        Ok(value)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Projection {
    pub material: Material,
    pub projection_digest: String,
    pub context_input_digest: String,
}

pub fn project(selection: &str, auth_digest: String) -> Result<Projection> {
    let selection = Selection::read(selection)?;
    let material = Material {
        version: 1,
        purpose: MATERIAL.into(),
        operation_id: selection.operation_id,
        session_id: selection.session_id,
        provider: selection.provider,
        account_id: selection.account_id,
        auth_digest,
        context: selection.context,
    };
    material.validate()?;
    Ok(Projection {
        projection_digest: material.digest()?,
        context_input_digest: context_digest(&material.context)?,
        material,
    })
}

pub fn payload(
    selection: &str,
    container_id: String,
    auth: String,
    identity: String,
) -> Result<String> {
    let selection = Selection::read(selection)?;
    Payload {
        version: 1,
        purpose: INSTALL.into(),
        operation_id: selection.operation_id,
        session_id: selection.session_id,
        container_id,
        provider: selection.provider,
        account_id: selection.account_id,
        auth,
        identity,
        context: selection.context,
    }
    .encode()
}

#[cfg(test)]
mod tests;
