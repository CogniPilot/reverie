//! Canonical v1 Docker worker credential codec shared by the Office and the installed helper.
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

const PURPOSE: &str = "docker-worker-identity";
const DOMAIN: &[u8] = b"reverie-docker-worker-identity-v1\n";
const MAX_TOKEN_BYTES: usize = 2048;
pub(crate) const MAX_SAFE_GENERATION: u64 = 9_007_199_254_740_991;

/// Preserve the JavaScript string units used by the existing signed v1 tuple.
#[derive(Clone, PartialEq, Eq)]
pub struct WorkerOwner(Vec<u16>);

impl WorkerOwner {
    pub(crate) fn units(&self) -> &[u16] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for WorkerOwner {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        let raw = Box::<RawValue>::deserialize(input)?;
        match crate::js_json::parse(raw.get(), 0) {
            Ok(crate::js_json::Value::String(units)) => Ok(Self(units)),
            _ => Err(serde::de::Error::custom("invalid worker owner")),
        }
    }
}

impl Serialize for WorkerOwner {
    fn serialize<S: Serializer>(&self, output: S) -> Result<S::Ok, S::Error> {
        let mut encoded = String::new();
        crate::js_json::quote(&mut encoded, &self.0);
        RawValue::from_string(encoded)
            .map_err(serde::ser::Error::custom)?
            .serialize(output)
    }
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkerBinding {
    pub employee_id: String,
    pub session_id: String,
    pub session_generation: u64,
    pub owner: Option<WorkerOwner>,
    pub container_id: String,
    pub credential_id: String,
}

impl WorkerBinding {
    pub fn valid(&self) -> bool {
        [&self.employee_id, &self.session_id, &self.credential_id]
            .into_iter()
            .all(|id| uuid(id))
            && (1..=MAX_SAFE_GENERATION).contains(&self.session_generation)
            && self.container_id.len() == 64
            && self.container_id.bytes().all(lower_hex)
            && self.owner.as_ref().is_none_or(|owner| {
                !owner.0.is_empty()
                    && owner.0.len() <= 100
                    && !owner.0.iter().any(|unit| *unit < 32 || *unit == 127)
            })
    }
}

fn lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

pub(crate) fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                lower_hex(byte)
            }
        })
}

pub fn hex32(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 || !value.bytes().all(lower_hex) {
        return None;
    }
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[2 * index..2 * index + 2], 16).ok()?;
    }
    Some(bytes)
}

#[derive(Debug, Clone, Copy)]
pub struct InvalidCredential;

pub fn token_matches_digest(token: &str, observed: &[u8; 32]) -> bool {
    let expected = Sha256::digest(token.as_bytes());
    bool::from(observed.as_slice().ct_eq(expected.as_ref()))
}

pub struct WorkerCredentialIssuer {
    instance_id: String,
    key: Zeroizing<[u8; 32]>,
}

type Claims = (
    u8,
    String,
    String,
    String,
    String,
    u64,
    Option<WorkerOwner>,
    String,
    String,
);

impl WorkerCredentialIssuer {
    pub fn new(instance_id: String, key: &[u8]) -> Result<Self, InvalidCredential> {
        if !uuid(&instance_id) {
            return Err(InvalidCredential);
        }
        let key = key.try_into().map_err(|_| InvalidCredential)?;
        Ok(Self {
            instance_id,
            key: Zeroizing::new(key),
        })
    }

    fn canonical(&self, binding: &WorkerBinding) -> Result<Vec<u8>, InvalidCredential> {
        // This field order and the null owner are part of already installed credentials.
        let tuple = (
            1u8,
            PURPOSE,
            self.instance_id.as_str(),
            binding.employee_id.as_str(),
            binding.session_id.as_str(),
            binding.session_generation,
            binding.owner.as_ref(),
            binding.container_id.as_str(),
            binding.credential_id.as_str(),
        );
        serde_json::to_vec(&tuple).map_err(|_| InvalidCredential)
    }

    fn mac(&self, encoded: &str) -> Result<Hmac<Sha256>, InvalidCredential> {
        let mut mac =
            Hmac::<Sha256>::new_from_slice(self.key.as_ref()).map_err(|_| InvalidCredential)?;
        mac.update(DOMAIN);
        mac.update(encoded.as_bytes());
        Ok(mac)
    }

    fn signed(
        &self,
        binding: &WorkerBinding,
    ) -> Result<(String, Zeroizing<String>), InvalidCredential> {
        if !binding.valid() {
            return Err(InvalidCredential);
        }
        let encoded = BASE64_URL_SAFE_NO_PAD.encode(self.canonical(binding)?);
        let signature =
            Zeroizing::new(format!("{:x}", self.mac(&encoded)?.finalize().into_bytes()));
        Ok((encoded, signature))
    }

    pub fn issue(&self, binding: &WorkerBinding) -> Result<Zeroizing<String>, InvalidCredential> {
        let (encoded, signature) = self.signed(binding)?;
        Ok(Zeroizing::new(format!("{encoded}.{}", signature.as_str())))
    }

    pub fn matches_digest(
        &self,
        binding: &WorkerBinding,
        observed: &[u8; 32],
    ) -> Result<bool, InvalidCredential> {
        let (encoded, signature) = self.signed(binding)?;
        let expected = Sha256::new()
            .chain_update(encoded.as_bytes())
            .chain_update(b".")
            .chain_update(signature.as_bytes())
            .finalize();
        Ok(bool::from(observed.as_slice().ct_eq(expected.as_ref())))
    }

    pub fn decode(&self, token: &str) -> Option<WorkerBinding> {
        if token.len() > MAX_TOKEN_BYTES {
            return None;
        }
        let (encoded, signature) = token.split_once('.')?;
        let signature = hex32(signature)?;
        let bytes = BASE64_URL_SAFE_NO_PAD.decode(encoded).ok()?;
        self.mac(encoded).ok()?.verify_slice(&signature).ok()?;
        let (
            version,
            purpose,
            instance_id,
            employee_id,
            session_id,
            session_generation,
            owner,
            container_id,
            credential_id,
        ): Claims = serde_json::from_slice(&bytes).ok()?;
        if version != 1 || purpose != PURPOSE || instance_id != self.instance_id {
            return None;
        }
        let binding = WorkerBinding {
            employee_id,
            session_id,
            session_generation,
            owner,
            container_id,
            credential_id,
        };
        (binding.valid()
            && self.canonical(&binding).ok()? == bytes
            && BASE64_URL_SAFE_NO_PAD.encode(&bytes) == encoded)
            .then_some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retains_the_issuer_string_bytes_for_lone_utf16_units() {
        let source = r#""\ud800-x\udfff""#;
        let owner: WorkerOwner = serde_json::from_str(source).unwrap();
        assert_eq!(serde_json::to_string(&owner).unwrap(), source);
    }
}
