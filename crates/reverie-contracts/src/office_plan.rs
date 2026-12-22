//! Existing Office plan decision/capability wire. A checked document is DATA;
//! the console still owns current authorization, binding, expiry and replay.
use reverie_core::ids::ProfileSessionId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
#[cfg(test)]
mod tests;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PlanApprovalError;
pub struct PlanDecision {
    request: String,
    handoff: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    handoff: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rejection {}
pub fn is_plan_decision(path: &str) -> bool {
    decision(path).is_some()
}
fn decision(path: &str) -> Option<(&str, bool)> {
    let (id, action) = path.strip_prefix("/api/plans/requests/")?.split_once('/')?;
    if !valid_id(id) {
        return None;
    }
    match action {
        "approve" => Some((id, true)),
        "reject" => Some((id, false)),
        _ => None,
    }
}

pub(crate) fn valid_id(id: &str) -> bool {
    id.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && crate::plan_move_status::valid_id(id)
}

#[derive(Clone, Copy)]
pub struct CapabilityKey<'a> {
    request: &'a str,
    session: &'a str,
}

impl<'a> CapabilityKey<'a> {
    pub fn new(request: &'a str, session: &'a str) -> Result<Self, PlanApprovalError> {
        if !valid_id(request) || !valid_id(session) {
            return Err(PlanApprovalError);
        }
        Ok(Self { request, session })
    }

    pub fn session(self) -> &'a str {
        self.session
    }

    pub fn filename(self) -> String {
        format!("{}.json", self.request)
    }
}

pub const CAPABILITY_BYTES: usize = 4096;

fn valid_nonce(nonce: &str) -> bool {
    nonce.len() == 64
        && nonce
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn nonce_hash(nonce: &str) -> Result<String, PlanApprovalError> {
    if !valid_nonce(nonce) {
        return Err(PlanApprovalError);
    }
    Ok(format!("{:x}", Sha256::digest(nonce.as_bytes())))
}

pub fn nonce_matches(expected: &str, nonce: &str) -> bool {
    valid_nonce(expected)
        && nonce_hash(nonce)
            .is_ok_and(|hash| bool::from(expected.as_bytes().ct_eq(hash.as_bytes())))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Capability {
    request_id: String,
    session_id: String,
    nonce: String,
}

impl Capability {
    pub fn decode(bytes: &[u8]) -> Result<Self, PlanApprovalError> {
        if bytes.len() > CAPABILITY_BYTES {
            return Err(PlanApprovalError);
        }
        let parsed: Self = decode_object(bytes)?;
        parsed.key()?;
        if !valid_nonce(&parsed.nonce) {
            return Err(PlanApprovalError);
        }
        Ok(parsed)
    }

    pub fn key(&self) -> Result<CapabilityKey<'_>, PlanApprovalError> {
        CapabilityKey::new(&self.request_id, &self.session_id)
    }

    pub fn matches(&self, key: CapabilityKey<'_>) -> bool {
        self.request_id == key.request && self.session_id == key.session
    }
}

fn decode_object<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, PlanApprovalError> {
    if bytes.iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{') {
        return Err(PlanApprovalError);
    }
    serde_json::from_slice(bytes).map_err(|_| PlanApprovalError)
}
impl PlanDecision {
    pub fn decode(
        method: &str,
        path: &str,
        query: bool,
        raw: &[u8],
    ) -> Result<Self, PlanApprovalError> {
        if method != "POST" || query || raw.len() > 64 * 1024 {
            return Err(PlanApprovalError);
        }
        let (request, approve) = decision(path).ok_or(PlanApprovalError)?;
        let handoff = if approve {
            let Approval { handoff } = decode_object(raw)?;
            if !(1..=12_000).contains(&handoff.trim().chars().count())
                || handoff
                    .bytes()
                    .any(|byte| matches!(byte, 0..=8 | 11 | 12 | 14..=31 | 127))
            {
                return Err(PlanApprovalError);
            }
            Some(handoff)
        } else {
            let Rejection {} = decode_object(raw)?;
            None
        };
        Ok(Self {
            request: request.into(),
            handoff,
        })
    }
    pub fn request_id(&self) -> &str {
        &self.request
    }
    /// Only the host's purpose-specific no-follow reader supplies these bytes.
    /// This neither consumes the capability nor decides the API permission.
    pub fn attach_capability(
        &self,
        session: &ProfileSessionId,
        raw: &[u8],
    ) -> Result<Vec<u8>, PlanApprovalError> {
        let capability = Capability::decode(raw)?;
        if !capability.matches(CapabilityKey::new(&self.request, session.as_str())?) {
            return Err(PlanApprovalError);
        }
        let mut output = serde_json::Map::new();
        if let Some(handoff) = &self.handoff {
            output.insert("handoff".into(), handoff.clone().into());
        }
        output.insert("nonce".into(), capability.nonce.into());
        serde_json::to_vec(&output).map_err(|_| PlanApprovalError)
    }
}
