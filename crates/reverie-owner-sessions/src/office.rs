//! One front generation owns the browser sessions of the primary and invited humans.
use super::{Error, Receipt, Request, Sessions};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::HashMap;
use uuid::Uuid;

pub const MAX_OFFICE_FRAME: usize = super::MAX_FRAME_BYTES + 128;
const MAX_ACCOUNTS: usize = 25;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame<'a> {
    version: u8,
    scope: &'a str,
    #[serde(borrow)]
    request: &'a RawValue,
}

#[derive(Default)]
pub struct OfficeSessions {
    accounts: HashMap<String, Sessions>,
}

impl OfficeSessions {
    /// Dispatch a bounded observation from this generation's private console channel.
    pub fn dispatch(&mut self, wire: &str) -> Result<String, Error> {
        if wire.len() > MAX_OFFICE_FRAME {
            return Err(Error::Input);
        }
        let frame: Frame<'_> = serde_json::from_str(wire).map_err(|_| Error::Input)?;
        if frame.version != 1
            || !valid_scope(frame.scope)
            || frame.request.get().len() > super::MAX_FRAME_BYTES
        {
            return Err(Error::Input);
        }
        let request = serde_json::from_str(frame.request.get()).map_err(|_| Error::Input)?;
        serde_json::to_string(&self.run(frame.scope, request)?).map_err(|_| Error::Encoding)
    }

    fn run(&mut self, scope: &str, request: Request) -> Result<Receipt, Error> {
        if matches!(request, Request::Clear) {
            self.accounts.remove(scope);
            return Ok(Receipt::Cleared);
        }
        if let Some(sessions) = self.accounts.get_mut(scope) {
            return sessions.run(request);
        }
        if let Request::Issue { now_ms, .. } = &request {
            return self.issue(scope, *now_ms, request);
        }
        Sessions::default().run(request)
    }

    fn issue(&mut self, scope: &str, now: u64, request: Request) -> Result<Receipt, Error> {
        if self.accounts.len() == MAX_ACCOUNTS {
            self.accounts.retain(|_, account| {
                account.live.retain(|_, session| session.live_at(now));
                !account.live.is_empty()
            });
        }
        if self.accounts.len() == MAX_ACCOUNTS {
            return Ok(Receipt::Full);
        }
        let mut sessions = Sessions::default();
        let result = sessions.run(request)?;
        if matches!(result, Receipt::Issued { .. }) {
            self.accounts.insert(scope.to_owned(), sessions);
        }
        Ok(result)
    }
}

fn valid_scope(scope: &str) -> bool {
    scope == "owner" || (scope.len() == 36 && Uuid::parse_str(scope).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn issue(sessions: &mut OfficeSessions, scope: &str, now: u64) -> String {
        sessions.dispatch(&json!({
                "version": 1, "scope": scope, "request": {
                "op":"issue", "nowMs":now, "observedEpoch":1,
                "account": {
                    "version":1, "username":"fixture", "epoch":1, "passwordChangedAt":1,
                    "mustChange": false,
                    "password":{"algo":"scrypt","N":32768,"r":8,"p":1,"salt":"00","hash":"11"}
                }
            }
        }).to_string()).unwrap()
    }

    #[test]
    fn account_limit_rejects_new_registries_then_reclaims_expired_scopes() {
        let mut sessions = OfficeSessions::default();
        for id in 1..=MAX_ACCOUNTS {
            let scope = Uuid::from_u128(id as u128).hyphenated().to_string();
            let receipt: Value = serde_json::from_str(&issue(&mut sessions, &scope, 1)).unwrap();
            assert_eq!(receipt["outcome"], "issued");
        }
        assert_eq!(issue(&mut sessions, "owner", 2), r#"{"outcome":"full"}"#);
        let later: Value =
            serde_json::from_str(&issue(&mut sessions, "owner", super::super::IDLE_MS + 2))
                .unwrap();
        assert_eq!(later["outcome"], "issued");
        assert_eq!(sessions.accounts.len(), 1);
    }

    #[test]
    fn malformed_or_unbounded_observations_cannot_allocate_a_registry() {
        let mut sessions = OfficeSessions::default();
        for request in [
            r#"{"version":1,"scope":"another-company/file","request":{"op":"clear"}}"#,
            r#"{"version":1,"scope":"owner","request":{"op":"clear"},"extra":true}"#,
            r#"{"version":1,"scope":"owner","request":{"op":"unknown"}}"#,
            r#"{"version":2,"scope":"owner","request":{"op":"clear"}}"#,
            &" ".repeat(MAX_OFFICE_FRAME + 1),
        ] {
            assert!(sessions.dispatch(request).is_err());
        }
        assert!(sessions.accounts.is_empty());
    }
}
