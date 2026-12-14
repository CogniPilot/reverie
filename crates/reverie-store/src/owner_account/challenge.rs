//! The private owner sign-in challenges for one native handler generation.
use super::{Revision, factor, invalid, read_account};
use crate::error::Result;
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};
use zeroize::Zeroizing;

const TTL_MS: u64 = 5 * 60 * 1_000;
const MAX_CHALLENGES: usize = 256;
const TOKEN_LENGTH: usize = 43;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot<'a> {
    account_id: Option<String>,
    epoch: u64,
    #[serde(borrow)]
    totp: Option<factor::Authenticator<'a>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    subject: String,
    account: PathBuf,
    expected: Revision,
    now_ms: u64,
    lock_wait_ms: u64,
    action: Action,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case", tag = "kind")]
pub enum Action {
    Issue {
        bucket: String,
    },
    Inspect {
        challenge: String,
    },
    Verify {
        challenge: String,
        factor: factor::Factor,
        code: String,
    },
}

impl Request {
    pub fn new(
        subject: String,
        account: PathBuf,
        expected: Revision,
        now_ms: u64,
        lock_wait_ms: u64,
        action: Action,
    ) -> Self {
        Self {
            subject,
            account,
            expected,
            now_ms,
            lock_wait_ms,
            action,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum Receipt {
    Issued { challenge: String },
    Active { bucket: String },
    Route { subject: String },
    Verified { result: factor::Outcome },
    Expired,
    Changed,
    Full,
}

struct Live {
    subject: String,
    path: PathBuf,
    owner: Revision,
    bucket: String,
    expires_at: u64,
    secret: Zeroizing<String>,
    enabled_at: f64,
}

impl Live {
    fn belongs_to(&self, path: &Path, owner: &Revision, subject: &str) -> bool {
        self.path == path && &self.owner == owner && self.subject == subject
    }
}

/// Challenge state is lost when its native channel ends.
#[derive(Default)]
pub struct Challenges {
    live: HashMap<[u8; 32], Live>,
}

impl Challenges {
    fn issue(&mut self, request: Request, bucket: String) -> Result<Receipt> {
        let account = read_account(&request.account)?;
        let Some(bytes) = account.existing() else {
            return Ok(Receipt::Changed);
        };
        let snapshot: Snapshot<'_> = serde_json::from_slice(bytes).map_err(|_| invalid())?;
        let Some(factor) = snapshot.totp else {
            return Ok(Receipt::Changed);
        };
        if snapshot.account_id != request.expected.account_id
            || snapshot.epoch != request.expected.epoch
        {
            return Ok(Receipt::Changed);
        }
        self.live.retain(|_, entry| {
            entry.expires_at > request.now_ms
                && (entry.path != request.account || entry.owner == request.expected)
        });
        let primary = request.subject == "owner";
        if self
            .live
            .values()
            .filter(|entry| (entry.subject == "owner") == primary)
            .count()
            >= MAX_CHALLENGES
        {
            return Ok(Receipt::Full);
        }
        let mut bytes = Zeroizing::new([0_u8; 32]);
        getrandom::getrandom(bytes.as_mut()).map_err(|_| invalid())?;
        let challenge = BASE64_URL_SAFE_NO_PAD.encode(bytes.as_ref());
        let key = Sha256::digest(challenge.as_bytes()).into();
        let std::collections::hash_map::Entry::Vacant(slot) = self.live.entry(key) else {
            return Err(invalid());
        };
        slot.insert(Live {
            subject: request.subject,
            path: request.account,
            owner: request.expected,
            bucket,
            expires_at: request.now_ms.saturating_add(TTL_MS),
            secret: Zeroizing::new(factor.secret.into_owned()),
            enabled_at: factor.enabled_at,
        });
        Ok(Receipt::Issued { challenge })
    }

    fn active(&self, request: &Request, challenge: &str) -> Option<([u8; 32], &Live)> {
        if challenge.len() != TOKEN_LENGTH {
            return None;
        }
        let key = Sha256::digest(challenge.as_bytes()).into();
        let entry = self.live.get(&key)?;
        (entry.expires_at >= request.now_ms
            && entry.belongs_to(&request.account, &request.expected, &request.subject))
        .then_some((key, entry))
    }

    fn verify(
        &mut self,
        request: &Request,
        challenge: &str,
        factor: &factor::Factor,
        code: &str,
        guard: impl FnOnce() -> bool,
    ) -> Result<Receipt> {
        let Some((key, entry)) = self.active(request, challenge) else {
            return Ok(Receipt::Expired);
        };
        let attempt = factor::Attempt {
            account_id: entry.owner.account_id.clone(),
            epoch: entry.owner.epoch,
            enabled_at: entry.enabled_at,
            secret: entry.secret.to_string(),
            code: code.to_owned(),
            now_ms: request.now_ms,
        };
        let result = factor::consume_if(
            &entry.path,
            Duration::from_millis(request.lock_wait_ms),
            *factor,
            &attempt,
            guard,
        )?;
        if matches!(result, factor::Outcome::Accepted | factor::Outcome::Changed) {
            self.live.remove(&key);
        }
        Ok(Receipt::Verified { result })
    }

    pub fn resolve(&self, challenge: &str, now_ms: u64) -> Receipt {
        if challenge.len() != TOKEN_LENGTH {
            return Receipt::Expired;
        }
        let key: [u8; 32] = Sha256::digest(challenge.as_bytes()).into();
        self.live
            .get(&key)
            .filter(|entry| entry.expires_at >= now_ms)
            .map_or(Receipt::Expired, |entry| Receipt::Route {
                subject: entry.subject.clone(),
            })
    }

    pub fn dispatch(&mut self, request: Request) -> Result<Receipt> {
        self.dispatch_if(request, || true)
    }

    pub fn dispatch_if(
        &mut self,
        request: Request,
        guard: impl FnOnce() -> bool,
    ) -> Result<Receipt> {
        match &request.action {
            Action::Inspect { challenge } => {
                Ok(self
                    .active(&request, challenge)
                    .map_or(Receipt::Expired, |(_, entry)| Receipt::Active {
                        bucket: entry.bucket.clone(),
                    }))
            }
            Action::Verify {
                challenge,
                factor,
                code,
            } => self.verify(&request, challenge, factor, code, guard),
            Action::Issue { bucket } => {
                if bucket.len() > 512 || !bucket.starts_with("src:") {
                    return Err(invalid());
                }
                let bucket = bucket.clone();
                self.issue(request, bucket)
            }
        }
    }
}
