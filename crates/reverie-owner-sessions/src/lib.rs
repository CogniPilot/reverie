//! Process-local owner session authority. The HTTP adapter supplies current account observations.
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, hash_map::Entry};
use std::fmt;
use uuid::Uuid;

mod office;
pub mod worker_requests;
pub use office::{
    BrowserAccess, BrowserInputScope, BrowserTicket, MAX_OFFICE_FRAME, OfficeSessions,
};

#[cfg(feature = "node-addon")]
pub mod node;

const IDLE_MS: u64 = 12 * 60 * 60 * 1_000;
pub const MAX_AGE_SECONDS: u64 = 7 * 24 * 60 * 60;
const MAX_AGE_MS: u64 = MAX_AGE_SECONDS * 1_000;
const CAPACITY: usize = 128;
const MAX_FRAME_BYTES: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Observed {
    epoch: u64,
    must_change: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Credential {
    algo: String,
    #[serde(rename = "N")]
    n: u32,
    r: u32,
    p: u32,
    salt: String,
    hash: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Account {
    version: u32,
    username: String,
    epoch: u64,
    password_changed_at: f64,
    password: Credential,
    account_id: Option<String>,
    must_change: bool,
}

impl Account {
    fn fingerprint(&self) -> Result<[u8; 32], Error> {
        let encoded = serde_json::to_vec(&(
            self.version,
            &self.username,
            self.epoch,
            self.password_changed_at,
            &self.password,
        ))
        .map_err(|_| Error::Input)?;
        Ok(Sha256::digest(encoded).into())
    }
}

struct Session {
    identity: String,
    scope_id: String,
    created_at: u64,
    last_seen_at: u64,
    presence_at: Option<u64>,
    epoch: u64,
    account_id: Option<String>,
    fingerprint: [u8; 32],
    restricted: bool,
}

impl Session {
    fn live_at(&self, now: u64) -> bool {
        now.saturating_sub(self.last_seen_at) <= IDLE_MS
            && now.saturating_sub(self.created_at) <= MAX_AGE_MS
    }

    fn current(&self, epoch: u64, now: u64) -> bool {
        self.epoch == epoch && self.live_at(now)
    }

    fn registration_matches(
        &self,
        account: &Account,
        now: u64,
        account_id: Option<&str>,
    ) -> Result<bool, Error> {
        Ok(!self.restricted
            && !account.must_change
            && self.current(account.epoch, now)
            && account.account_id.as_deref() == account_id
            && self.fingerprint == account.fingerprint()?)
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Issue {
        now_ms: u64,
        account: Account,
        observed_epoch: Option<u64>,
    },
    Lookup {
        key: String,
        now_ms: u64,
        observed: Option<Observed>,
        touch: bool,
    },
    Registration {
        key: String,
        now_ms: u64,
        account: Account,
    },
    Adopt {
        key: String,
        now_ms: u64,
        account: Account,
        identity: String,
        account_id: String,
    },
    Revoke {
        key: String,
    },
    Clear,
}

#[derive(Serialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
enum Receipt {
    Issued { token: String },
    Full,
    Current { restricted: bool },
    Registration { identity: String, scope_id: String },
    Missing,
    Cleared,
}

#[derive(Debug, Clone, Copy)]
pub enum Error {
    Input,
    Random,
    Encoding,
}

impl fmt::Display for Error {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::Input => "Invalid owner session input",
            Self::Random => "Owner session randomness unavailable",
            Self::Encoding => "Could not encode owner session receipt",
        })
    }
}

impl std::error::Error for Error {}

/// A session registry owned by one console process, independently of HTTP or Node.
#[derive(Default)]
pub struct Sessions {
    live: HashMap<String, Session>,
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    getrandom::getrandom(&mut bytes).map_err(|_| Error::Random)?;
    Ok(bytes)
}

fn random_identifier() -> Result<String, Error> {
    let mut bytes = random::<16>()?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Ok(Uuid::from_bytes(bytes).to_string())
}

impl Sessions {
    fn issue(
        &mut self,
        now: u64,
        account: Account,
        observed_epoch: Option<u64>,
    ) -> Result<Receipt, Error> {
        self.live
            .retain(|_, session| observed_epoch.is_some_and(|epoch| session.current(epoch, now)));
        if Some(account.epoch) != observed_epoch {
            return Ok(Receipt::Missing);
        }
        if self.live.len() >= CAPACITY {
            return Ok(Receipt::Full);
        }
        let token = BASE64_URL_SAFE_NO_PAD.encode(random::<32>()?);
        let key = format!("{:x}", Sha256::digest(token.as_bytes()));
        let Entry::Vacant(slot) = self.live.entry(key.clone()) else {
            return Err(Error::Random);
        };
        let fingerprint = account.fingerprint()?;
        slot.insert(Session {
            identity: key,
            scope_id: random_identifier()?,
            created_at: now,
            last_seen_at: now,
            presence_at: None,
            epoch: account.epoch,
            account_id: account.account_id,
            fingerprint,
            restricted: account.must_change,
        });
        Ok(Receipt::Issued { token })
    }

    fn lookup(&mut self, key: &str, now: u64, observed: Option<Observed>, touch: bool) -> Receipt {
        let Some(session) = self.live.get_mut(key) else {
            return Receipt::Missing;
        };
        let Some(account) = observed.filter(|account| session.current(account.epoch, now)) else {
            self.live.remove(key);
            return Receipt::Missing;
        };
        if touch {
            session.last_seen_at = now;
        }
        Receipt::Current {
            restricted: session.restricted || account.must_change,
        }
    }

    fn registration(&self, key: &str, now: u64, account: &Account) -> Result<Receipt, Error> {
        let Some(session) = self.live.get(key) else {
            return Ok(Receipt::Missing);
        };
        if !session.registration_matches(account, now, session.account_id.as_deref())? {
            return Ok(Receipt::Missing);
        }
        Ok(Receipt::Registration {
            identity: session.identity.clone(),
            scope_id: session.scope_id.clone(),
        })
    }

    fn adopt(
        &mut self,
        key: &str,
        now: u64,
        account: &Account,
        identity: &str,
        account_id: String,
    ) -> Result<Receipt, Error> {
        let Some(session) = self.live.get_mut(key) else {
            return Ok(Receipt::Missing);
        };
        if session.identity != identity
            || session
                .account_id
                .as_ref()
                .is_some_and(|prior| prior != &account_id)
            || !session.registration_matches(account, now, Some(&account_id))?
        {
            return Ok(Receipt::Missing);
        }
        session.account_id = Some(account_id);
        Ok(Receipt::Registration {
            identity: session.identity.clone(),
            scope_id: session.scope_id.clone(),
        })
    }

    fn run(&mut self, request: Request) -> Result<Receipt, Error> {
        match request {
            Request::Issue {
                now_ms,
                account,
                observed_epoch,
            } => self.issue(now_ms, account, observed_epoch),
            Request::Lookup {
                key,
                now_ms,
                observed,
                touch,
            } => Ok(self.lookup(&key, now_ms, observed, touch)),
            Request::Registration {
                key,
                now_ms,
                account,
            } => self.registration(&key, now_ms, &account),
            Request::Adopt {
                key,
                now_ms,
                account,
                identity,
                account_id,
            } => self.adopt(&key, now_ms, &account, &identity, account_id),
            Request::Revoke { key } => {
                self.live.remove(&key);
                Ok(Receipt::Cleared)
            }
            Request::Clear => {
                self.live.clear();
                Ok(Receipt::Cleared)
            }
        }
    }

    /// Apply the same typed session protocol through any in-process or native transport.
    pub fn dispatch(&mut self, wire: &str) -> Result<String, Error> {
        if wire.len() > MAX_FRAME_BYTES {
            return Err(Error::Input);
        }
        let request = serde_json::from_str(wire).map_err(|_| Error::Input)?;
        serde_json::to_string(&self.run(request)?).map_err(|_| Error::Encoding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn account(id: Option<&str>) -> Value {
        json!({
            "version": 1, "username":"fixture-owner", "epoch":3, "passwordChangedAt":1,
            "accountId":id, "mustChange":false,
            "password":{"algo":"scrypt","N":32768,"r":8,"p":1,"salt":"00","hash":"11"}
        })
    }

    fn dispatch(sessions: &mut Sessions, input: Value) -> Value {
        serde_json::from_str(&sessions.dispatch(&input.to_string()).unwrap()).unwrap()
    }

    fn issue(sessions: &mut Sessions) -> String {
        let result = dispatch(
            sessions,
            json!({
                "op":"issue","nowMs":100,"account":account(None),"observedEpoch":3
            }),
        );
        let token = result["token"].as_str().unwrap();
        assert_eq!(token.len(), 43);
        format!("{:x}", Sha256::digest(token.as_bytes()))
    }

    #[test]
    fn background_observation_does_not_extend_idle_and_epoch_changes_end_the_session() {
        let mut sessions = Sessions::default();
        let key = issue(&mut sessions);
        let lookup = |now, epoch, touch| {
            json!({
                "op":"lookup","key":key,"nowMs":now,"observed":{"epoch":epoch,"mustChange":false},"touch":touch
            })
        };
        assert_eq!(
            dispatch(&mut sessions, lookup(IDLE_MS, 3, false))["outcome"],
            "current"
        );
        assert_eq!(
            dispatch(&mut sessions, lookup(IDLE_MS + 101, 3, true))["outcome"],
            "missing"
        );
        let key = issue(&mut sessions);
        let old = dispatch(
            &mut sessions,
            json!({
                "op":"lookup","key":key,"nowMs":1000,"observed":{"epoch":4,"mustChange":false},"touch":true
            }),
        );
        assert_eq!(old["outcome"], "missing");
        assert!(sessions.live.is_empty());
    }

    #[test]
    fn registration_adopts_only_an_acknowledged_account_for_the_same_session() {
        let mut sessions = Sessions::default();
        let key = issue(&mut sessions);
        let registration = |record: Value| {
            json!({
                "op":"registration","key":key,"nowMs":110,"account":record
            })
        };
        let initial = dispatch(&mut sessions, registration(account(None)));
        assert_eq!(initial["outcome"], "registration");
        let id = "9e934fc4-45dd-11ee-be56-0242ac120002";
        assert_eq!(
            dispatch(&mut sessions, registration(account(Some(id))))["outcome"],
            "missing"
        );
        let adopted = dispatch(
            &mut sessions,
            json!({
                "op":"adopt","key":key,"nowMs":111,"account":account(Some(id)),
                "identity":initial["identity"],"accountId":id
            }),
        );
        assert_eq!(adopted, initial);
        assert_eq!(
            dispatch(&mut sessions, registration(account(Some(id)))),
            initial
        );
        dispatch(&mut sessions, json!({"op":"revoke","key":key}));
        assert_eq!(
            dispatch(&mut sessions, registration(account(Some(id))))["outcome"],
            "missing"
        );
    }
}
