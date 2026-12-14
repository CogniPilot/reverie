//! Decide owner retry admission and settle attempts in the private account store.
use super::{
    Operation,
    fields::{Fields, encode, read_fields, set},
    invalid, read_account, transact,
};
use crate::error::Result;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{cmp::Reverse, path::Path, time::Duration};

const FREE_ATTEMPTS: u64 = 3;
const LOCKOUT_AFTER: u64 = 10;
const SECOND_MS: u64 = 1_000;
const MAX_DELAY_MS: u64 = 5 * 60 * SECOND_MS;
const LOCKOUT_MS: u64 = 15 * 60 * SECOND_MS;
const DAY_MS: u64 = 24 * 60 * 60 * SECOND_MS;
const MAX_BUCKETS: usize = 200;

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Throttle {
    failures: u64,
    last_failure_at: u64,
    locked_until: u64,
    lockouts: Option<u64>,
}

impl Throttle {
    fn current(self, now: u64) -> Option<Self> {
        if self.locked_until == 0 {
            if self.last_failure_at != 0 && now.saturating_sub(self.last_failure_at) >= DAY_MS {
                return None;
            }
        } else if now >= self.locked_until {
            return (now - self.locked_until < DAY_MS).then_some(Self {
                failures: 0,
                locked_until: 0,
                ..self
            });
        }
        Some(self)
    }

    fn next_at(self) -> u64 {
        if self.locked_until != 0 {
            return self.locked_until;
        }
        if self.failures < FREE_ATTEMPTS {
            return 0;
        }
        self.last_failure_at.saturating_add(backoff(
            SECOND_MS,
            self.failures - FREE_ATTEMPTS,
            MAX_DELAY_MS,
        ))
    }

    fn failure(self, now: u64) -> Self {
        let failures = self.failures.saturating_add(1);
        let lockouts = self.lockouts.unwrap_or_default();
        if failures >= LOCKOUT_AFTER {
            return Self {
                failures: 0,
                last_failure_at: now,
                locked_until: now.saturating_add(backoff(LOCKOUT_MS, lockouts, DAY_MS)),
                lockouts: Some(lockouts.saturating_add(1)),
            };
        }
        Self {
            failures,
            last_failure_at: now,
            locked_until: 0,
            lockouts: Some(lockouts),
        }
    }
}

fn backoff(base: u64, power: u64, limit: u64) -> u64 {
    base.saturating_mul(2_u64.saturating_pow(u32::try_from(power).unwrap_or(u32::MAX)))
        .min(limit)
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Admit,
    Failure,
    Success,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    account_id: Option<String>,
    epoch: u64,
    bucket: String,
    now_ms: u64,
    action: Action,
}

impl Request {
    pub fn new(revision: &super::Revision, bucket: String, now_ms: u64, action: Action) -> Self {
        Self {
            account_id: revision.account_id.clone(),
            epoch: revision.epoch,
            bucket,
            now_ms,
            action,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Account<'a> {
    account_id: Option<String>,
    epoch: u64,
    #[serde(borrow)]
    throttles: Option<&'a RawValue>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lockout {
    until: u64,
    count: u64,
}

impl Lockout {
    pub fn audit_event<'a>(
        &self,
        bucket: &'a str,
        ip: Option<std::net::IpAddr>,
    ) -> Result<super::audit::CredentialEvent<'a>> {
        Ok(super::audit::CredentialEvent::LockoutStarted {
            bucket: audit_bucket(bucket),
            until: super::audit::timestamp(self.until)?,
            lockouts: self.count,
            ip,
        })
    }
}

/// Keep the network bucket in audit records without revealing a device or session identifier.
pub fn audit_bucket(bucket: &str) -> &str {
    match bucket.split_once(':') {
        Some(("src", _)) => bucket,
        Some((kind @ ("ses" | "dev"), _)) => kind,
        _ => "src:loopback",
    }
}

#[derive(Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Receipt {
    Admitted,
    Deferred {
        retry_after_seconds: u64,
        locked: bool,
    },
    Failed {
        lockout: Option<Lockout>,
    },
    Cleared,
    Changed,
}

fn current_account<'a>(input: Option<&'a [u8]>, request: &Request) -> Result<Option<Account<'a>>> {
    let Some(input) = input else {
        return Ok(None);
    };
    let account: Account<'a> = serde_json::from_slice(input).map_err(|_| invalid())?;
    Ok(
        (account.account_id == request.account_id && account.epoch == request.epoch)
            .then_some(account),
    )
}

fn buckets(throttles: Option<&RawValue>) -> Result<Fields> {
    throttles.map_or_else(
        || Ok(Fields::new()),
        |raw| read_fields(raw.get().as_bytes()),
    )
}

pub(super) fn clear_bucket(fields: &mut Fields, bucket: &str) -> Result<()> {
    let mut current = buckets(fields.get("throttles").map(Box::as_ref))?;
    if current.shift_remove(bucket).is_some() {
        set(fields, "throttles", &current)?;
    }
    Ok(())
}

fn read_state(raw: &RawValue) -> Result<Throttle> {
    serde_json::from_str(raw.get()).map_err(|_| invalid())
}

fn state(buckets: &Fields, bucket: &str, now: u64) -> Result<Throttle> {
    Ok(buckets
        .get(bucket)
        .map(|raw| read_state(raw))
        .transpose()?
        .and_then(|state| state.current(now))
        .unwrap_or_default())
}

fn admit(path: &Path, request: &Request) -> Result<Receipt> {
    let snapshot = read_account(path)?;
    let Some(account) = current_account(snapshot.existing(), request)? else {
        return Ok(Receipt::Changed);
    };
    Ok(
        match delay(account.throttles, &request.bucket, request.now_ms)? {
            Some((retry_after_seconds, locked)) => Receipt::Deferred {
                retry_after_seconds,
                locked,
            },
            None => Receipt::Admitted,
        },
    )
}

pub(super) fn delay(
    throttles: Option<&RawValue>,
    bucket: &str,
    now: u64,
) -> Result<Option<(u64, bool)>> {
    let buckets = throttles.map_or_else(
        || Ok(Fields::new()),
        |raw| read_fields(raw.get().as_bytes()),
    )?;
    let state = state(&buckets, bucket, now)?;
    let until = state.next_at();
    Ok((until > now).then(|| ((until - now).div_ceil(SECOND_MS), state.locked_until > now)))
}

fn prune(buckets: Fields, now: u64) -> Result<Fields> {
    let mut live = Vec::new();
    for (key, raw) in buckets {
        let state = read_state(&raw)?;
        if state.current(now).is_some() {
            live.push((state.last_failure_at, key, raw));
        }
    }
    live.sort_by_key(|(at, _, _)| Reverse(*at));
    Ok(live
        .into_iter()
        .take(MAX_BUCKETS)
        .map(|(_, key, raw)| (key, raw))
        .collect())
}

fn settle(
    input: &[u8],
    account: &Account<'_>,
    request: &Request,
) -> Result<(Receipt, Option<Vec<u8>>)> {
    let mut buckets = buckets(account.throttles)?;
    let (receipt, next) = match request.action {
        Action::Failure => {
            let now = request.now_ms;
            let before = state(&buckets, &request.bucket, now)?;
            if before.locked_until > now {
                return Ok((Receipt::Failed { lockout: None }, None));
            }
            let next = before.failure(now);
            set(&mut buckets, &request.bucket, &next)?;
            (
                Receipt::Failed {
                    lockout: (next.locked_until > now).then_some(Lockout {
                        until: next.locked_until,
                        count: next.lockouts.unwrap_or_default(),
                    }),
                },
                prune(buckets, now)?,
            )
        }
        Action::Success if buckets.shift_remove(&request.bucket).is_some() => {
            (Receipt::Cleared, buckets)
        }
        Action::Success => return Ok((Receipt::Cleared, None)),
        Action::Admit => return Err(invalid()),
    };
    let mut fields = read_fields(input)?;
    set(&mut fields, "throttles", &next)?;
    Ok((receipt, Some(encode(&fields)?)))
}

/// Check current retry state or atomically settle one attempt for the observed account.
pub fn dispatch(path: &Path, wait: Duration, request: &Request) -> Result<Receipt> {
    if request.bucket.len() > 512
        || !["src:", "dev:", "ses:"]
            .iter()
            .any(|prefix| request.bucket.starts_with(prefix))
    {
        return Err(invalid());
    }
    if matches!(request.action, Action::Admit) {
        return admit(path, request);
    }
    let mut receipt = Receipt::Changed;
    transact(path, Operation::Edit, wait, |input| {
        let Some((input, account)) = input.zip(current_account(input, request)?) else {
            return Ok(None);
        };
        let (observed, updated) = settle(input, &account, request)?;
        receipt = observed;
        Ok(updated)
    })?;
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_escalates_caps_and_decays_at_the_existing_boundaries() {
        let at = 1_000_000;
        let mut state = Throttle::default();
        for _ in 0..FREE_ATTEMPTS {
            state = state.failure(at);
        }
        assert_eq!(state.next_at(), at + SECOND_MS);
        state = state.failure(at);
        assert_eq!(state.next_at(), at + 2 * SECOND_MS);
        for _ in 4..LOCKOUT_AFTER {
            state = state.failure(at);
        }
        assert_eq!(state.locked_until, at + LOCKOUT_MS);
        let retry = state.locked_until + 1;
        state = state.current(retry).unwrap();
        for _ in 0..LOCKOUT_AFTER {
            state = state.failure(retry);
        }
        assert_eq!(state.lockouts, Some(2));
        assert_eq!(state.locked_until, retry + 2 * LOCKOUT_MS);
        assert!(state.current(state.locked_until + DAY_MS).is_none());
        assert!(state.current(state.locked_until + DAY_MS - 1).is_some());
        assert_eq!(backoff(LOCKOUT_MS, u64::MAX, DAY_MS), DAY_MS);
        let ordinary = Throttle {
            failures: 4,
            last_failure_at: at,
            ..Throttle::default()
        };
        assert!(ordinary.current(at + DAY_MS).is_none());
        assert!(ordinary.current(at + DAY_MS - 1).is_some());
    }

    #[test]
    fn pruning_preserves_bucket_values_and_the_stable_order_of_ties() {
        let mut stored = Fields::new();
        let raw = r#"{"failures":1,"lastFailureAt":1,"lockedUntil":0,"future":"\ud800"}"#;
        for index in 0..MAX_BUCKETS + 1 {
            stored.insert(format!("src:{index}"), serde_json::from_str(raw).unwrap());
        }
        let kept = prune(stored, 1).unwrap();
        assert_eq!(kept.len(), MAX_BUCKETS);
        assert_eq!(kept.first().unwrap().0, "src:0");
        assert_eq!(kept["src:0"].get(), raw);
        assert!(!kept.contains_key(&format!("src:{MAX_BUCKETS}")));
    }
}
